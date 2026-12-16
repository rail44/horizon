//! A wheel event's round trip when the page lives in another process.
//!
//! One binary, two roles. Run plainly, it is the *host*: it starts itself
//! again with `--serve` as the *engine*, the way an extension's `process`
//! would, and talks to it over the child's stdin and stdout.
//!
//! - The engine loads the page into Blitz, and for each batch of wheel
//!   events it receives scrolls the document, records the paint into
//!   anyrender commands and writes them out. A font goes out once, before
//!   the first frame that uses it, and frames name it by an id.
//! - The host sends wheel events, reads frames, decodes them, puts the
//!   fonts back and replays the commands into a CPU renderer.
//!
//! Two runs of wheels: one at a time (send, wait for its frame), and a
//! stream at 60 Hz where the engine takes every wheel that has arrived
//! before it paints.
//!
//! ```text
//! stream --url URL [--size WxH] [--scale S] [--js] [--wheels N]
//!     [--stream-ms MS] [--out DIR]
//! ```

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyrender::recording::{GlyphRunCommand, RenderCommand, Scene};
use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{Document, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_net::Provider;
use blitz_traits::events::{
    BlitzWheelDelta, BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource, PointerCoords, UiEvent,
    UiEventData,
};
use blitz_traits::net::Request;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::ScriptDocument;
use peniko::{Blob, FontData, Fill, color::palette::css::WHITE, kurbo::Rect};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone)]
struct Arguments {
    url: String,
    size: (u32, u32),
    scale: f32,
    js: bool,
    wheels: usize,
    stream_ms: u64,
    out: PathBuf,
}

fn arguments() -> (bool, Arguments) {
    let mut serve = false;
    let mut arguments = Arguments {
        url: "https://github.com/rail44/horizon/pull/64/files".into(),
        size: (1280, 900),
        scale: 1.0,
        js: false,
        wheels: 40,
        stream_ms: 2000,
        out: PathBuf::from("out-stream"),
    };
    let mut given = std::env::args().skip(1);
    while let Some(name) = given.next() {
        let mut value = || given.next().unwrap_or_else(|| panic!("{name} takes a value"));
        match name.as_str() {
            "--serve" => serve = true,
            "--url" => arguments.url = value(),
            "--size" => {
                let size = value();
                let (w, h) = size.split_once('x').expect("WxH");
                arguments.size = (w.parse().unwrap(), h.parse().unwrap());
            }
            "--scale" => arguments.scale = value().parse().unwrap(),
            "--js" => arguments.js = true,
            "--wheels" => arguments.wheels = value().parse().unwrap(),
            "--stream-ms" => arguments.stream_ms = value().parse().unwrap(),
            "--out" => arguments.out = PathBuf::from(value()),
            other => panic!("unknown argument {other}"),
        }
    }
    (serve, arguments)
}

/// A font as a frame names it.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct FontRef {
    blob: u64,
    index: u32,
}

/// Filters carry images that have no serde form; this spike sends layers
/// without them and counts what it left out.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct NoImage;

type WireCommand = RenderCommand<FontRef, anyrender::Paint, NoImage>;

static FILTERS_DROPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(Serialize, Deserialize)]
enum ToEngine {
    Wheel { seq: u64, dy: f64, x: f32, y: f32 },
    Quit,
}

#[derive(Serialize, Deserialize)]
enum ToHost {
    Ready { load_ms: f64 },
    Font { id: FontRef, bytes: Vec<u8> },
    Frame {
        /// The wheels this frame has taken in.
        wheels: Vec<u64>,
        /// Engine side, ms: from the first of them arriving to the frame
        /// being written; and its parts.
        queued_ms: f64,
        apply_ms: f64,
        record_ms: f64,
        encode_ms: f64,
        scroll_y: f64,
        commands: Vec<WireCommand>,
    },
}

fn send<T: Serialize>(to: &mut impl Write, message: &T) -> usize {
    let bytes = rmp_serde::to_vec_named(message).expect("encoded");
    to.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
    to.write_all(&bytes).unwrap();
    to.flush().unwrap();
    bytes.len()
}

fn receive<T: for<'a> Deserialize<'a>>(from: &mut impl Read) -> Option<(T, usize, f64)> {
    let mut length = [0; 4];
    from.read_exact(&mut length).ok()?;
    let mut bytes = vec![0; u32::from_le_bytes(length) as usize];
    from.read_exact(&mut bytes).ok()?;
    let decoding = Instant::now();
    let message = rmp_serde::from_slice(&bytes).expect("decoded");
    Some((message, bytes.len(), decoding.elapsed().as_secs_f64() * 1000.))
}

fn map_font<F, G, B: Clone, I, J>(
    command: &RenderCommand<F, B, I>,
    font: impl FnOnce(&F) -> G,
) -> RenderCommand<G, B, J> {
    match command {
        RenderCommand::PushLayer(c) => {
            if c.filter.is_some() || c.backdrop_filter.is_some() {
                FILTERS_DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            RenderCommand::PushLayer(anyrender::recording::LayerCommand {
                fill: c.fill,
                blend: c.blend,
                alpha: c.alpha,
                transform: c.transform,
                clip: c.clip.clone(),
                filter: None,
                backdrop_filter: None,
            })
        }
        RenderCommand::PushClipLayer(c) => RenderCommand::PushClipLayer(c.clone()),
        RenderCommand::PushMaskLayer(c) => RenderCommand::PushMaskLayer(c.clone()),
        RenderCommand::PopLayer => RenderCommand::PopLayer,
        RenderCommand::Stroke(c) => RenderCommand::Stroke(c.clone()),
        RenderCommand::Fill(c) => RenderCommand::Fill(c.clone()),
        RenderCommand::BoxShadow(c) => RenderCommand::BoxShadow(c.clone()),
        RenderCommand::GlyphRun(c) => RenderCommand::GlyphRun(GlyphRunCommand {
            font_data: font(&c.font_data),
            font_size: c.font_size,
            pixel_snap: c.pixel_snap,
            normalized_coords: c.normalized_coords.clone(),
            embolden: c.embolden,
            style: c.style.clone(),
            brush: c.brush.clone(),
            brush_alpha: c.brush_alpha,
            transform: c.transform,
            glyph_transform: c.glyph_transform,
            glyphs: c.glyphs.clone(),
            anti_aliasing: c.anti_aliasing,
        }),
    }
}

// ---------------------------------------------------------------- engine

fn serve(arguments: Arguments) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let _entered = runtime.enter();
    let net = Arc::new(Provider::new(None));
    let origin = Instant::now();
    let url = Url::parse(&arguments.url).expect("a URL");
    let (final_url, html) = runtime
        .block_on(net.fetch_async(Request::get(url)))
        .expect("the page");
    let html = String::from_utf8_lossy(&html).into_owned();
    let config = DocumentConfig {
        base_url: Some(final_url),
        net_provider: Some(Arc::clone(&net) as _),
        viewport: Some(Viewport::new(
            (arguments.size.0 as f32 * arguments.scale) as u32,
            (arguments.size.1 as f32 * arguments.scale) as u32,
            arguments.scale,
            ColorScheme::Light,
        )),
        ..Default::default()
    };
    let mut document: Box<dyn Document> = if arguments.js {
        let mut document = ScriptDocument::from_markup(&html, config);
        document.execute_scripts();
        Box::new(document)
    } else {
        Box::new(HtmlDocument::from_markup(&html, config))
    };
    // Settle: until the network is quiet and nothing changed for 1.5 s.
    let mut calm = Instant::now();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        let changed = document.poll(None);
        document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);
        if changed || !net.is_empty() {
            calm = Instant::now();
        }
        if calm.elapsed() >= Duration::from_millis(1500) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let mut out = BufWriter::new(std::io::stdout().lock());
    send(&mut out, &ToHost::Ready { load_ms: origin.elapsed().as_secs_f64() * 1000. });

    // Messages arrive on their own thread, stamped when they arrived.
    let (tell, heard) = mpsc::channel::<(ToEngine, Instant)>();
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin().lock());
        while let Some((message, _, _)) = receive::<ToEngine>(&mut input) {
            if tell.send((message, Instant::now())).is_err() {
                break;
            }
        }
    });

    // Device pixels: the size is in CSS pixels.
    let (width, height) = ((arguments.size.0 as f32 * arguments.scale) as u32, (arguments.size.1 as f32 * arguments.scale) as u32);
    let mut sent_fonts: HashSet<FontRef> = HashSet::new();
    // A frame first, as a host attaching would ask for.
    let mut pending: Vec<(u64, f64, f32, f32, Instant)> = Vec::new();
    let mut first = true;
    loop {
        if !first {
            let Ok((message, at)) = heard.recv() else { return };
            match message {
                ToEngine::Quit => return,
                ToEngine::Wheel { seq, dy, x, y } => pending.push((seq, dy, x, y, at)),
            }
            // Everything that has arrived meanwhile goes into this frame.
            while let Ok((message, at)) = heard.try_recv() {
                match message {
                    ToEngine::Quit => return,
                    ToEngine::Wheel { seq, dy, x, y } => pending.push((seq, dy, x, y, at)),
                }
            }
        }
        let arrived = pending.first().map(|p| p.4).unwrap_or_else(Instant::now);
        let applying = Instant::now();
        for (_, dy, x, y, _) in &pending {
            let now = Timestamp::from_duration(origin.elapsed());
            document.handle_ui_event(UiEvent::new(
                UiEventData::Wheel(BlitzWheelEvent {
                    delta: BlitzWheelDelta::Pixels(0., *dy),
                    phase: BlitzWheelPhase::Moved,
                    source: BlitzWheelSource::Wheel,
                    coords: PointerCoords {
                        page_x: *x,
                        page_y: *y,
                        screen_x: *x,
                        screen_y: *y,
                        client_x: *x,
                        client_y: *y,
                    },
                    buttons: Default::default(),
                    mods: Default::default(),
                    element: Default::default(),
                }),
                now,
            ));
        }
        document.poll(None);
        document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);
        let apply_ms = applying.elapsed().as_secs_f64() * 1000.;

        let recording = Instant::now();
        let mut scene = Scene::new();
        blitz_paint::paint_scene(
            &mut scene,
            &mut document.inner_mut(),
            // The layout scale is the viewport's; this is a zoom on top.
            1.0,
            width,
            height,
            0,
            0,
        );
        let record_ms = recording.elapsed().as_secs_f64() * 1000.;

        let encoding = Instant::now();
        let mut new_fonts = Vec::new();
        let commands: Vec<WireCommand> = scene
            .commands
            .iter()
            .map(|command| {
                map_font::<_, _, _, anyrender::filters::FilterImage, NoImage>(command, |font: &FontData| {
                    let id = FontRef { blob: font.data.id(), index: font.index };
                    if sent_fonts.insert(id) {
                        new_fonts.push((id, font.data.data().to_vec()));
                    }
                    id
                })
            })
            .collect();
        for (id, bytes) in new_fonts {
            send(&mut out, &ToHost::Font { id, bytes });
        }
        let encode_ms = encoding.elapsed().as_secs_f64() * 1000.;
        let filters_dropped = FILTERS_DROPPED.load(std::sync::atomic::Ordering::Relaxed);
        if filters_dropped > 0 {
            eprintln!("engine: {filters_dropped} layer filters left out so far");
        }
        send(
            &mut out,
            &ToHost::Frame {
                wheels: pending.iter().map(|p| p.0).collect(),
                queued_ms: applying.duration_since(arrived).as_secs_f64() * 1000.,
                apply_ms,
                record_ms,
                encode_ms,
                scroll_y: document.inner().viewport_scroll().y,
                commands,
            },
        );
        pending.clear();
        first = false;
    }
}

// ------------------------------------------------------------------ host

struct Received {
    arrived: Instant,
    wheels: Vec<u64>,
    bytes: usize,
    decode_ms: f64,
    queued_ms: f64,
    apply_ms: f64,
    record_ms: f64,
    encode_ms: f64,
    scroll_y: f64,
    commands: Vec<WireCommand>,
}

/// Reads the engine's output on its own thread: fonts into the shared
/// table, frames onto the channel.
fn reader(
    mut from: impl Read + Send + 'static,
    fonts: Arc<std::sync::Mutex<HashMap<FontRef, FontData>>>,
    font_bytes: Arc<std::sync::atomic::AtomicUsize>,
) -> (mpsc::Receiver<Received>, f64) {
    let ready = match receive::<ToHost>(&mut from) {
        Some((ToHost::Ready { load_ms }, _, _)) => load_ms,
        _ => panic!("the engine did not start"),
    };
    let (tell, heard) = mpsc::channel();
    std::thread::spawn(move || {
        while let Some((message, bytes, decode_ms)) = receive::<ToHost>(&mut from) {
            match message {
                ToHost::Ready { .. } => {}
                ToHost::Font { id, bytes } => {
                    font_bytes.fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
                    fonts
                        .lock()
                        .unwrap()
                        .insert(id, FontData::new(Blob::new(Arc::new(bytes)), id.index));
                }
                ToHost::Frame {
                    wheels,
                    queued_ms,
                    apply_ms,
                    record_ms,
                    encode_ms,
                    scroll_y,
                    commands,
                } => {
                    let received = Received {
                        arrived: Instant::now(),
                        wheels,
                        bytes,
                        decode_ms,
                        queued_ms,
                        apply_ms,
                        record_ms,
                        encode_ms,
                        scroll_y,
                        commands,
                    };
                    if tell.send(received).is_err() {
                        break;
                    }
                }
            }
        }
    });
    (heard, ready)
}

fn replay(
    commands: &[WireCommand],
    fonts: &HashMap<FontRef, FontData>,
    (width, height): (u32, u32),
) -> (Vec<u8>, f64, f64) {
    let rebuilding = Instant::now();
    let scene = Scene {
        tolerance: Scene::new().tolerance,
        commands: commands
            .iter()
            .map(|command| map_font::<_, _, _, NoImage, anyrender::filters::FilterImage>(command, |id| fonts[id].clone()))
            .collect(),
    };
    let rebuild_ms = rebuilding.elapsed().as_secs_f64() * 1000.;
    let rasterising = Instant::now();
    let pixels = render_to_buffer::<VelloCpuImageRenderer, _>(
        |painter| {
            painter.fill(
                Fill::NonZero,
                Default::default(),
                WHITE,
                Default::default(),
                &Rect::new(0., 0., width as f64, height as f64),
                AntiAliasing::Enabled,
            );
            scene.replay(painter, Default::default())
        },
        width,
        height,
    );
    (pixels, rebuild_ms, rasterising.elapsed().as_secs_f64() * 1000.)
}

fn part(values: &[f64], part: f64) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(((sorted.len() as f64 - 1.) * part) as usize).copied()
}

fn summary(values: &[f64]) -> serde_json::Value {
    serde_json::json!({
        "median": part(values, 0.5),
        "p90": part(values, 0.9),
        "max": part(values, 1.0),
    })
}

fn host(arguments: Arguments) {
    std::fs::create_dir_all(&arguments.out).expect("the output directory");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(std::env::args().skip(1))
        .arg("--serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the engine");
    let mut to = BufWriter::new(child.stdin.take().unwrap());
    let fonts = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let font_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (frames, load_ms) = reader(
        BufReader::new(child.stdout.take().unwrap()),
        Arc::clone(&fonts),
        Arc::clone(&font_bytes),
    );
    let pixel_size = (
        (arguments.size.0 as f32 * arguments.scale) as u32,
        (arguments.size.1 as f32 * arguments.scale) as u32,
    );

    let first = frames.recv().expect("the first frame");
    let first_bytes = first.bytes;
    let first_commands = first.commands.len();
    let (pixels, _, first_raster) = replay(&first.commands, &fonts.lock().unwrap(), pixel_size);
    image::RgbaImage::from_raw(pixel_size.0, pixel_size.1, pixels)
        .unwrap()
        .save(arguments.out.join("first.png"))
        .unwrap();
    let fonts_after_first = font_bytes.load(std::sync::atomic::Ordering::Relaxed);

    let (x, y) = (arguments.size.0 as f32 / 2., arguments.size.1 as f32 / 2.);
    let mut seq = 0;

    // One at a time.
    let mut round = Vec::new();
    let mut on_wire = Vec::new();
    let mut engine = Vec::new();
    let mut parts: [Vec<f64>; 7] = Default::default();
    let mut bytes = Vec::new();
    let mut last = Vec::new();
    for _ in 0..arguments.wheels {
        seq += 1;
        let sent = Instant::now();
        send(&mut to, &ToEngine::Wheel { seq, dy: -120., x, y });
        let frame = frames.recv().expect("a frame");
        let (pixels, rebuild_ms, raster_ms) =
            replay(&frame.commands, &fonts.lock().unwrap(), pixel_size);
        let total = sent.elapsed().as_secs_f64() * 1000.;
        let until_arrival = frame.arrived.duration_since(sent).as_secs_f64() * 1000.;
        let engine_ms = frame.queued_ms + frame.apply_ms + frame.record_ms + frame.encode_ms;
        round.push(total);
        engine.push(engine_ms);
        // What is neither the engine's work nor the host's: the pipes,
        // the threads' hand-offs, the writing and the reading.
        on_wire.push(until_arrival - engine_ms);
        parts[0].push(frame.apply_ms);
        parts[1].push(frame.record_ms);
        parts[2].push(frame.encode_ms);
        parts[3].push(frame.decode_ms);
        parts[4].push(rebuild_ms);
        parts[5].push(raster_ms);
        parts[6].push(frame.commands.len() as f64);
        bytes.push(frame.bytes as f64);
        last = pixels;
        let _ = frame.scroll_y;
    }
    image::RgbaImage::from_raw(pixel_size.0, pixel_size.1, last)
        .unwrap()
        .save(arguments.out.join("after-one-at-a-time.png"))
        .unwrap();

    // A stream at 60 Hz: the host sends on time whatever the engine does,
    // and replays the newest frame it has whenever it is free.
    let interval = Duration::from_micros(16_667);
    let count = (arguments.stream_ms as f64 / 16.667) as u64;
    let mut sent_at: HashMap<u64, Instant> = HashMap::new();
    let mut latencies = Vec::new();
    let mut frames_seen = 0;
    let mut batch_sizes = Vec::new();
    let stream_started = Instant::now();
    let mut next_send = Instant::now();
    let mut sent_count = 0;
    let first_stream_seq = seq + 1;
    let last_seq = seq + count;
    let mut answered_to = seq;
    while answered_to < last_seq && stream_started.elapsed() < Duration::from_secs(60) {
        if sent_count < count && Instant::now() >= next_send {
            seq += 1;
            sent_count += 1;
            sent_at.insert(seq, Instant::now());
            send(&mut to, &ToEngine::Wheel { seq, dy: -40., x, y });
            next_send += interval;
            continue;
        }
        let wait = next_send.saturating_duration_since(Instant::now());
        let wait = if sent_count < count { wait } else { Duration::from_secs(5) };
        if let Ok(frame) = frames.recv_timeout(wait) {
            let _ = replay(&frame.commands, &fonts.lock().unwrap(), pixel_size);
            let shown = Instant::now();
            frames_seen += 1;
            batch_sizes.push(frame.wheels.len() as f64);
            for wheel in &frame.wheels {
                if let Some(at) = sent_at.get(wheel) {
                    latencies.push(shown.duration_since(*at).as_secs_f64() * 1000.);
                }
                answered_to = answered_to.max(*wheel);
            }
        }
    }
    let stream_seconds = stream_started.elapsed().as_secs_f64();
    let _ = first_stream_seq;

    send(&mut to, &ToEngine::Quit);
    drop(to);
    let _ = child.wait();

    let metrics = serde_json::json!({
        "url": arguments.url,
        "js": arguments.js,
        "size": [arguments.size.0, arguments.size.1],
        "scale": arguments.scale,
        "engine_load_ms": load_ms,
        "encoding": "MessagePack (named fields), length-prefixed, over the child's stdin and stdout",
        "first_frame": {
            "bytes": first_bytes,
            "commands": first_commands,
            "font_bytes_sent_before_it": fonts_after_first,
            "cpu_raster_ms": first_raster,
        },
        "font_bytes_total": font_bytes.load(std::sync::atomic::Ordering::Relaxed),
        "one_at_a_time": {
            "wheels": arguments.wheels,
            "wheel_to_replayed_ms": summary(&round),
            "engine_ms": summary(&engine),
            "pipes_and_handoffs_ms": summary(&on_wire),
            "engine_apply_ms": summary(&parts[0]),
            "engine_record_ms": summary(&parts[1]),
            "engine_encode_ms": summary(&parts[2]),
            "host_decode_ms": summary(&parts[3]),
            "host_rebuild_ms": summary(&parts[4]),
            "host_cpu_raster_ms": summary(&parts[5]),
            "commands": summary(&parts[6]),
            "frame_bytes": summary(&bytes),
        },
        "stream_60hz": {
            "wheels": count,
            "seconds": stream_seconds,
            "frames": frames_seen,
            "frames_per_second": frames_seen as f64 / stream_seconds,
            "wheels_per_frame": summary(&batch_sizes),
            "wheel_to_shown_ms": summary(&latencies),
        },
    });
    let text = serde_json::to_string_pretty(&metrics).unwrap();
    std::fs::write(arguments.out.join("metrics.json"), &text).unwrap();
    println!("{text}");
}

fn main() {
    let (serve_role, arguments) = arguments();
    if serve_role {
        serve(arguments);
    } else {
        host(arguments);
    }
}
