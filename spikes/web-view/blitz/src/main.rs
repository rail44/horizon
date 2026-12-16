//! Loads a page into Blitz (its main branch), with or without its script
//! engine, paints it on the CPU, scrolls it with wheel events, and writes
//! what it saw: the same measures as the CEF, Servo and WPE spikes beside
//! this one.
//!
//! ```text
//! web-view-spike-blitz --url URL [--size WxH] [--out DIR] [--js]
//!     [--probe FILE] [--wheels N] [--settle MS] [--limit MS]
//! ```

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{BaseDocument, Document, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_net::Provider;
use blitz_traits::events::{
    BlitzWheelDelta, BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource, PointerCoords, UiEvent,
    UiEventData,
};
use blitz_traits::net::Request;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::{FetchError, ScriptDocument, ScriptFetcher};
use peniko::{Fill, color::palette::css::WHITE, kurbo::Rect};
use url::Url;

struct Arguments {
    url: String,
    size: (u32, u32),
    out: PathBuf,
    js: bool,
    probe: String,
    wheels: usize,
    settle: Duration,
    limit: Duration,
    /// Stand-ins for what the script engine lacks (an import map, a
    /// `performance`), to see what the page meets after them.
    shims: bool,
}

fn arguments() -> Arguments {
    let mut arguments = Arguments {
        url: "https://github.com/rail44/horizon/pull/64/files".into(),
        size: (1280, 900),
        out: PathBuf::from("out"),
        js: false,
        probe: String::new(),
        wheels: 30,
        settle: Duration::from_millis(1500),
        limit: Duration::from_secs(60),
        shims: false,
    };
    let mut given = std::env::args().skip(1);
    while let Some(name) = given.next() {
        let mut value = || given.next().unwrap_or_else(|| panic!("{name} takes a value"));
        match name.as_str() {
            "--url" => arguments.url = value(),
            "--size" => {
                let size = value();
                let (w, h) = size.split_once('x').expect("WxH");
                arguments.size = (w.parse().unwrap(), h.parse().unwrap());
            }
            "--out" => arguments.out = PathBuf::from(value()),
            "--js" => arguments.js = true,
            "--shims" => arguments.shims = true,
            "--probe" => arguments.probe = std::fs::read_to_string(value()).expect("the probe"),
            "--wheels" => arguments.wheels = value().parse().unwrap(),
            "--settle" => arguments.settle = Duration::from_millis(value().parse().unwrap()),
            "--limit" => arguments.limit = Duration::from_millis(value().parse().unwrap()),
            other => panic!("unknown argument {other}"),
        }
    }
    arguments
}

/// Serves a script by fetching it through the page's own network provider,
/// blocking: the engine asks for scripts and module imports synchronously.
struct Fetcher {
    net: Arc<Provider>,
    runtime: tokio::runtime::Handle,
    fetched: Arc<std::sync::Mutex<Vec<(String, f64, usize)>>>,
    /// The page's import map, as `(bare specifier, URL)`: the engine
    /// resolves a bare specifier against the importing module, so its
    /// request is matched here by the path's end.
    imports: Vec<(String, Url)>,
}

impl ScriptFetcher for Fetcher {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        if url.scheme() == "data" || url.scheme() == "file" {
            return blitz_vibey_script::DefaultScriptFetcher.fetch(url);
        }
        let mapped = self
            .imports
            .iter()
            .find(|(bare, _)| url.path().ends_with(&format!("/{bare}")))
            .map(|(_, to)| to.clone());
        let url = &mapped.unwrap_or_else(|| url.clone());
        let started = Instant::now();
        let answer = self
            .runtime
            .block_on(self.net.fetch_async(Request::get(url.clone())));
        let ms = started.elapsed().as_secs_f64() * 1000.;
        match answer {
            Ok((_, bytes)) => {
                self.fetched
                    .lock()
                    .unwrap()
                    .push((url.to_string(), ms, bytes.len()));
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            }
            Err(error) => Err(FetchError::InvalidData(format!("{error:?}"))),
        }
    }
}

fn resident_mib() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
        .map(|kib| kib / 1024.)
        .unwrap_or(f64::NAN)
}

/// Polls and resolves until the network has gone quiet and nothing changed
/// for `quiet`, or `limit` has passed. Says how many rounds it took.
fn settle(
    document: &mut dyn Document,
    net: &Provider,
    origin: Instant,
    quiet: Duration,
    limit: Duration,
) -> usize {
    let started = Instant::now();
    let mut calm = Instant::now();
    let mut rounds = 0;
    while started.elapsed() < limit {
        rounds += 1;
        let now = Timestamp::from_duration(origin.elapsed());
        let changed = document.poll(None);
        document.resolve_and_settle(now, None);
        if changed || !net.is_empty() {
            calm = Instant::now();
        }
        if calm.elapsed() >= quiet {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    rounds
}

/// Paints the viewport into RGBA bytes.
fn paint(document: &mut BaseDocument, (width, height): (u32, u32)) -> Vec<u8> {
    render_to_buffer::<VelloCpuImageRenderer, _>(
        |scene| {
            scene.fill(
                Fill::NonZero,
                Default::default(),
                WHITE,
                Default::default(),
                &Rect::new(0., 0., width as f64, height as f64),
                AntiAliasing::Enabled,
            );
            blitz_paint::paint_scene(scene, document, 1.0, width, height, 0, 0);
        },
        width,
        height,
    )
}

/// What one frame costs as a stream of draw commands: recorded from the
/// document, turned into its portable form (resources by ID), replayed
/// into a renderer.
#[derive(Default)]
struct Recorded {
    record_ms: f64,
    commands: usize,
    json_bytes: usize,
    deflated_bytes: usize,
    fonts: usize,
    font_bytes: usize,
    images: usize,
    image_bytes: usize,
    replay_ms: f64,
}

fn record(document: &mut BaseDocument, (width, height): (u32, u32)) -> Recorded {
    use anyrender_serialize::{SceneArchive, SerializeConfig};
    use std::io::Write as _;

    let started = Instant::now();
    let mut scene = anyrender::recording::Scene::new();
    blitz_paint::paint_scene(&mut scene, document, 1.0, width, height, 0, 0);
    let record_ms = started.elapsed().as_secs_f64() * 1000.;

    let archive = SceneArchive::from_scene(&scene, &SerializeConfig::new()).expect("an archive");
    let json = serde_json::to_vec(&archive.commands).expect("commands as JSON");
    let mut deflater =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    deflater.write_all(&json).unwrap();
    let deflated = deflater.finish().unwrap();

    let replaying = Instant::now();
    let _ = render_to_buffer::<VelloCpuImageRenderer, _>(
        |painter| scene.replay(painter, Default::default()),
        width,
        height,
    );
    Recorded {
        record_ms,
        commands: scene.commands.len(),
        json_bytes: json.len(),
        deflated_bytes: deflated.len(),
        fonts: archive.fonts.len(),
        font_bytes: archive.fonts.iter().map(|font| font.data().len()).sum(),
        images: archive.images.len(),
        image_bytes: archive.images.iter().map(|image| image.data.data().len()).sum(),
        replay_ms: replaying.elapsed().as_secs_f64() * 1000.,
    }
}

fn save(bytes: Vec<u8>, (width, height): (u32, u32), path: PathBuf) {
    image::RgbaImage::from_raw(width, height, bytes)
        .expect("a whole frame")
        .save(path)
        .expect("the image written");
}

/// The page's `<script type="importmap">`, if it has one.
fn import_map(html: &str, base: &Url) -> Vec<(String, Url)> {
    let Some(start) = html.find(r#"<script type="importmap">"#) else {
        return Vec::new();
    };
    let rest = &html[start + r#"<script type="importmap">"#.len()..];
    let Some(end) = rest.find("</script>") else {
        return Vec::new();
    };
    let Ok(map) = serde_json::from_str::<serde_json::Value>(&rest[..end]) else {
        return Vec::new();
    };
    let mut imports: Vec<(String, Url)> = map["imports"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(bare, to)| Some((bare.clone(), base.join(to.as_str()?).ok()?)))
        .collect();
    // The longest first, so that `react-dom/client` is not taken for `client`.
    imports.sort_by_key(|(bare, _)| std::cmp::Reverse(bare.len()));
    imports
}

/// What the probe asks, answered from the document itself for a page
/// without its scripts.
fn native_probe(document: &BaseDocument) -> serde_json::Value {
    let count = |selector: &str| {
        document
            .query_selector_all(selector)
            .map(|found| found.len())
            .unwrap_or(0)
    };
    serde_json::json!({
        "title": document.find_title_node().map(|node| node.text_content()),
        "elements": count("*"),
        "tables": count("table"),
        "diffCells": count("td.blob-code, td.diff-text-cell, [class*='diff-text'], code.diff-text"),
        "scrollHeight": document.root_element().final_layout().size.height,
    })
}

fn recorded_json(recorded: &Recorded) -> serde_json::Value {
    serde_json::json!({
        "commands": recorded.commands,
        "json_bytes": recorded.json_bytes,
        "deflated_bytes": recorded.deflated_bytes,
        "fonts": recorded.fonts,
        "font_bytes": recorded.font_bytes,
        "images": recorded.images,
        "image_bytes": recorded.image_bytes,
        "record_ms": recorded.record_ms,
        "replay_ms": recorded.replay_ms,
    })
}

fn main() {
    let arguments = arguments();
    std::fs::create_dir_all(&arguments.out).expect("the output directory");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    // The network provider spawns its requests on the ambient runtime.
    let _entered = runtime.enter();
    let net = Arc::new(Provider::new(None));
    let origin = Instant::now();
    let url = Url::parse(&arguments.url).expect("a URL");

    let (final_url, html) = runtime
        .block_on(net.fetch_async(Request::get(url.clone())))
        .expect("the page");
    let html = String::from_utf8_lossy(&html).into_owned();
    let fetched_html = origin.elapsed();

    let config = DocumentConfig {
        base_url: Some(final_url.clone()),
        net_provider: Some(Arc::clone(&net) as _),
        viewport: Some(Viewport::new(
            arguments.size.0,
            arguments.size.1,
            1.0,
            ColorScheme::Light,
        )),
        ..Default::default()
    };

    let fetched = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut errors = Vec::new();
    let mut scripts = serde_json::Value::Null;
    let parsing = Instant::now();
    let mut document: Box<dyn Document> = if arguments.js {
        let mut document = ScriptDocument::from_markup(&html, config).with_fetcher(Fetcher {
            net: Arc::clone(&net),
            runtime: runtime.handle().clone(),
            fetched: Arc::clone(&fetched),
            imports: match arguments.shims {
                true => import_map(&html, &Url::parse(&final_url).expect("a URL")),
                false => Vec::new(),
            },
        });
        if arguments.shims {
            document.eval(
                "if (typeof performance === 'undefined') { globalThis.performance = { \
                 now: () => Date.now(), timeOrigin: Date.now(), mark() {}, measure() {}, \
                 getEntriesByName() { return []; }, getEntriesByType() { return []; } }; }",
            );
        }
        let parsed = parsing.elapsed();
        let running = Instant::now();
        document.execute_scripts();
        let ran = running.elapsed();
        errors.extend(document.take_js_errors());
        let fetched = fetched.lock().unwrap();
        scripts = serde_json::json!({
            "parse_ms": parsed.as_millis(),
            "execute_ms": ran.as_millis(),
            "fetched": fetched.len(),
            "fetch_ms_total": fetched.iter().map(|(_, ms, _)| ms).sum::<f64>(),
            "bytes": fetched.iter().map(|(_, _, bytes)| bytes).sum::<usize>(),
        });
        Box::new(document)
    } else {
        Box::new(HtmlDocument::from_markup(&html, config))
    };
    let parsed = origin.elapsed();

    let rounds = settle(
        &mut *document,
        &net,
        origin,
        arguments.settle,
        arguments.limit,
    );
    let settled = origin.elapsed();
    if let Some(script) = (document.as_mut() as &mut dyn std::any::Any).downcast_mut::<ScriptDocument>() {
        errors.extend(script.take_js_errors());
    }

    let painting = Instant::now();
    let frame = paint(&mut document.inner_mut(), arguments.size);
    let first_paint = painting.elapsed();
    let loaded_recorded = record(&mut document.inner_mut(), arguments.size);
    save(frame, arguments.size, arguments.out.join("loaded.png"));
    let after_load = resident_mib();

    // The probe: run in the page when it has scripts, else read natively.
    let mut probe = native_probe(&document.inner());
    if arguments.js && !arguments.probe.is_empty() {
        let any = document.as_mut() as &mut dyn std::any::Any;
        let script = any.downcast_mut::<ScriptDocument>().expect("a script document");
        script.eval(&format!(
            "try {{ __blitz_send_message(String({})); }} catch (e) {{ __blitz_send_message('probe failed: ' + e); }}",
            arguments.probe.trim().trim_end_matches(';')
        ));
        let said = script.take_messages();
        errors.extend(script.take_js_errors());
        probe = serde_json::json!({
            "native": probe,
            "page": said.first().map(|said| serde_json::from_str::<serde_json::Value>(said)
                .unwrap_or_else(|_| serde_json::Value::String(said.clone()))),
        });
    }

    // Wheel events at the viewport's centre, each followed by a frame:
    // event, resolve, paint.
    let (x, y) = (arguments.size.0 as f32 / 2., arguments.size.1 as f32 / 2.);
    let mut waits = Vec::new();
    let mut resolves = Vec::new();
    let mut recorded = Vec::new();
    for _ in 0..arguments.wheels {
        let sent = Instant::now();
        let now = Timestamp::from_duration(origin.elapsed());
        document.handle_ui_event(UiEvent::new(
            UiEventData::Wheel(BlitzWheelEvent {
                delta: BlitzWheelDelta::Pixels(0., -120.),
                phase: BlitzWheelPhase::Moved,
                source: BlitzWheelSource::Wheel,
                coords: PointerCoords {
                    page_x: x,
                    page_y: y,
                    screen_x: x,
                    screen_y: y,
                    client_x: x,
                    client_y: y,
                },
                buttons: Default::default(),
                mods: Default::default(),
                element: Default::default(),
            }),
            now,
        ));
        document.poll(None);
        document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);
        resolves.push(sent.elapsed().as_secs_f64() * 1000.);
        let _ = paint(&mut document.inner_mut(), arguments.size);
        recorded.push(record(&mut document.inner_mut(), arguments.size));
        waits.push(sent.elapsed().as_secs_f64() * 1000.);
    }
    let scrolled_to = document.inner().viewport_scroll().y;
    let frame = paint(&mut document.inner_mut(), arguments.size);
    save(frame, arguments.size, arguments.out.join("scrolled.png"));

    let part = |values: &[f64], part: f64| {
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted
            .get(((sorted.len() as f64 - 1.) * part) as usize)
            .copied()
    };
    let metrics = serde_json::json!({
        "engine": format!(
            "Blitz main 65464e98{}{}",
            if arguments.js { " + blitz-vibey-script (Boa)" } else { "" },
            if arguments.shims { ", with the spike's import map and performance shims" } else { "" },
        ),
        "url": arguments.url,
        "size": [arguments.size.0, arguments.size.1],
        "ms": {
            "fetched_html": fetched_html.as_millis(),
            "parsed": parsed.as_millis(),
            "settled": settled.as_millis(),
            "first_paint": first_paint.as_millis(),
        },
        "settle_rounds": rounds,
        "scripts": scripts,
        "js_errors": errors.len(),
        "js_errors_first": errors.iter().take(40).collect::<Vec<_>>(),
        "probe": probe,
        "recorded": {
            "loaded": recorded_json(&loaded_recorded),
            "per_scroll_frame": {
                "commands_median": part(&recorded.iter().map(|r| r.commands as f64).collect::<Vec<_>>(), 0.5),
                "json_bytes_median": part(&recorded.iter().map(|r| r.json_bytes as f64).collect::<Vec<_>>(), 0.5),
                "deflated_bytes_median": part(&recorded.iter().map(|r| r.deflated_bytes as f64).collect::<Vec<_>>(), 0.5),
                "record_ms_median": part(&recorded.iter().map(|r| r.record_ms).collect::<Vec<_>>(), 0.5),
                "replay_ms_median": part(&recorded.iter().map(|r| r.replay_ms).collect::<Vec<_>>(), 0.5),
                "fonts_max": recorded.iter().map(|r| r.fonts).max(),
                "images_max": recorded.iter().map(|r| r.images).max(),
            },
        },
        "wheel": {
            "sent": arguments.wheels,
            "ms_median": part(&waits, 0.5),
            "ms_p90": part(&waits, 0.9),
            "ms_max": part(&waits, 1.0),
            "resolve_ms_median": part(&resolves, 0.5),
            "scroll_y": scrolled_to,
        },
        "resident_mib": { "after_load": after_load, "at_end": resident_mib() },
    });
    let text = serde_json::to_string_pretty(&metrics).unwrap();
    std::fs::write(arguments.out.join("metrics.json"), &text).unwrap();
    println!("{text}");
}
