//! A spike: WPE WebKit on its headless display, its frames taken from
//! `WPEView::buffer-rendered` and read on the CPU.
//!
//! The same steps as the Servo and CEF spikes beside it: load, save what
//! is drawn, ask the page what it supports (`../probe.js`), scroll by the
//! wheel, and write what was measured.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use glib::prelude::*;
use glib::translate::from_glib_full;
use wpe_platform::{
    Buffer, BufferDMABuf, BufferExt, BufferSHM, Event, InputSource, Modifiers, ViewExt,
};
use wpe_webkit::{LoadEvent, NetworkSession, WebView, WebViewExt};

unsafe extern "C" {
    /// A display with no compositor surface; the generated bindings lack it.
    fn wpe_display_headless_new() -> *mut wpe_platform::ffi::WPEDisplay;
}

struct Arguments {
    url: String,
    size: (i32, i32),
    out: PathBuf,
    profile: Option<PathBuf>,
    wheels: usize,
    linger: Duration,
    probe: String,
}

fn arguments() -> Arguments {
    let mut given = std::env::args().skip(1);
    let mut arguments = Arguments {
        url: "about:blank".to_owned(),
        size: (1280, 900),
        out: PathBuf::from("out"),
        profile: None,
        wheels: 30,
        linger: Duration::ZERO,
        probe: String::new(),
    };
    while let Some(name) = given.next() {
        let mut value = || {
            given
                .next()
                .unwrap_or_else(|| panic!("{name} takes a value"))
        };
        match name.as_str() {
            "--url" => arguments.url = value(),
            "--size" => {
                let value = value();
                let (width, height) = value.split_once('x').expect("WIDTHxHEIGHT");
                arguments.size = (width.parse().unwrap(), height.parse().unwrap());
            }
            "--out" => arguments.out = PathBuf::from(value()),
            "--profile" => arguments.profile = Some(PathBuf::from(value())),
            "--wheels" => arguments.wheels = value().parse().unwrap(),
            "--linger" => arguments.linger = Duration::from_millis(value().parse().unwrap()),
            "--probe" => arguments.probe = std::fs::read_to_string(value()).expect("the probe"),
            other => panic!("unknown argument {other}"),
        }
    }
    arguments
}

#[derive(Default)]
struct Seen {
    frames: Cell<usize>,
    buffer: RefCell<Option<Buffer>>,
    kinds: RefCell<Vec<String>>,
    finished: Cell<bool>,
    failed: RefCell<Option<String>>,
}

/// Runs the main context until `done` or `limit` has passed. Says whether
/// `done` was reached.
fn spin(limit: Duration, done: impl Fn() -> bool) -> bool {
    let context = glib::MainContext::default();
    let started = Instant::now();
    while started.elapsed() < limit {
        while context.iteration(false) {}
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

/// Spins until no frame has come for `quiet`, at most `limit`.
fn settle(seen: &Seen, quiet: Duration, limit: Duration) {
    let last = Cell::new((usize::MAX, Instant::now()));
    spin(limit, || {
        let (frames, at) = last.get();
        if seen.frames.get() != frames {
            last.set((seen.frames.get(), Instant::now()));
            return false;
        }
        at.elapsed() > quiet
    });
}

/// Writes the frame last rendered. Says how long reading its pixels took,
/// in milliseconds.
fn save(seen: &Seen, path: PathBuf) -> Option<f64> {
    let buffer = seen.buffer.borrow().clone()?;
    let started = Instant::now();
    let bytes = match buffer.import_to_pixels() {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("no pixels for {}: {error}", path.display());
            return None;
        }
    };
    let read = started.elapsed().as_secs_f64() * 1000.;
    let (width, height) = (buffer.width() as u32, buffer.height() as u32);
    // ARGB8888, little-endian: B, G, R, A.
    let rgba: Vec<u8> = bytes
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
    match image::RgbaImage::from_raw(width, height, rgba) {
        Some(image) => image.save(path).expect("the image written"),
        None => eprintln!("{} bytes for {width}x{height}", bytes.len()),
    }
    Some(read)
}

fn evaluate(webview: &WebView, expression: &str) -> String {
    let answer = Rc::new(RefCell::new(None));
    let kept = answer.clone();
    let script = format!("String({expression})");
    webview.evaluate_javascript(
        &script,
        None,
        None,
        None::<&gio::Cancellable>,
        move |result| {
            *kept.borrow_mut() = Some(match result {
                Ok(value) => value.to_str().to_string(),
                Err(error) => format!("error: {error}"),
            });
        },
    );
    spin(Duration::from_secs(20), || answer.borrow().is_some());
    answer
        .borrow_mut()
        .take()
        .unwrap_or_else(|| "no answer".to_owned())
}

/// The resident sets of this process and of every one it started, in MiB.
fn resident() -> f64 {
    let own = std::process::id();
    let mut parents = std::collections::HashMap::new();
    let mut sizes = std::collections::HashMap::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(id) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let status = std::fs::read_to_string(entry.path().join("status")).unwrap_or_default();
        let field = |name: &str| {
            let line = status.lines().find(|line| line.starts_with(name))?;
            line.split_whitespace().nth(1)?.parse::<f64>().ok()
        };
        parents.insert(id, field("PPid:").unwrap_or(0.) as u32);
        sizes.insert(id, field("VmRSS:").unwrap_or(0.));
    }
    let under = |mut id: u32| {
        while id != 0 {
            if id == own {
                return true;
            }
            id = parents.get(&id).copied().unwrap_or(0);
        }
        false
    };
    sizes
        .iter()
        .filter(|(id, _)| under(**id))
        .map(|(_, kib)| kib)
        .sum::<f64>()
        / 1024.
}

fn main() {
    let arguments = arguments();
    std::fs::create_dir_all(&arguments.out).expect("the directory for what is written");
    let started = Instant::now();

    let display = unsafe { wpe_display_headless_new() };
    assert!(!display.is_null(), "a headless display");
    let display: wpe_platform::Display = unsafe { from_glib_full(display) };
    let session = match &arguments.profile {
        Some(profile) => {
            let data = profile.join("data");
            let cache = profile.join("cache");
            NetworkSession::new(data.to_str(), cache.to_str())
        }
        None => NetworkSession::new_ephemeral(),
    };
    let webview = WebView::builder()
        .display(&display)
        .network_session(&session)
        .build();
    let view = webview.wpe_view().expect("the web view's view");
    if let Some(toplevel) = view.toplevel() {
        use wpe_platform::ToplevelExt;
        toplevel.resize(arguments.size.0, arguments.size.1);
    }
    view.focus_in();

    let seen = Rc::new(Seen::default());
    let rendered = seen.clone();
    view.connect_buffer_rendered(move |_, buffer| {
        rendered.frames.set(rendered.frames.get() + 1);
        let kind = match () {
            () if buffer.is::<BufferDMABuf>() => "dmabuf",
            () if buffer.is::<BufferSHM>() => "shm",
            () => "other",
        };
        let mut kinds = rendered.kinds.borrow_mut();
        if !kinds.iter().any(|known| known == kind) {
            kinds.push(kind.to_owned());
        }
        *rendered.buffer.borrow_mut() = Some(buffer.clone());
    });
    let loading = seen.clone();
    webview.connect_load_changed(move |_, event| {
        if event == LoadEvent::Finished {
            loading.finished.set(true);
        }
    });
    let failing = seen.clone();
    webview.connect_load_failed(move |_, _, uri, error| {
        failing
            .failed
            .borrow_mut()
            .get_or_insert(format!("{uri}: {error}"));
        false
    });

    webview.load_uri(&arguments.url);
    let built = started.elapsed();
    let loaded = spin(Duration::from_secs(90), || seen.finished.get());
    let complete = started.elapsed();
    settle(&seen, Duration::from_millis(1500), Duration::from_secs(20));
    let settled = started.elapsed();
    // The page fetches the rest of its diff after it has gone quiet once.
    let lingered = Instant::now();
    spin(arguments.linger, || lingered.elapsed() >= arguments.linger);
    let read = save(&seen, arguments.out.join("loaded.png"));
    let after_load = resident();
    let probe = match arguments.probe.is_empty() {
        true => String::new(),
        false => evaluate(&webview, &arguments.probe),
    };

    let mut waits = Vec::new();
    let (x, y) = (arguments.size.0 as f64 / 2., arguments.size.1 as f64 / 2.);
    for _ in 0..arguments.wheels {
        let before = seen.frames.get();
        let sent = Instant::now();
        let event = Event::scroll_new(
            &view,
            InputSource::Mouse,
            0,
            Modifiers::empty(),
            0.,
            -120.,
            true,
            false,
            x,
            y,
        );
        view.event(&event);
        let came = spin(Duration::from_secs(2), || seen.frames.get() != before);
        waits.push(match came {
            true => sent.elapsed().as_secs_f64() * 1000.,
            false => f64::NAN,
        });
    }
    settle(&seen, Duration::from_millis(800), Duration::from_secs(10));
    let lingered = Instant::now();
    spin(arguments.linger, || lingered.elapsed() >= arguments.linger);
    save(&seen, arguments.out.join("scrolled.png"));
    let scrolled_to = evaluate(&webview, "window.scrollY");

    let came: Vec<f64> = waits
        .iter()
        .copied()
        .filter(|wait| !wait.is_nan())
        .collect();
    let mut sorted = came.clone();
    sorted.sort_by(f64::total_cmp);
    let part = |part: f64| {
        sorted
            .get(((sorted.len() as f64 - 1.) * part) as usize)
            .copied()
    };
    let frame = seen
        .buffer
        .borrow()
        .as_ref()
        .map(|buffer| [buffer.width(), buffer.height()]);
    let metrics = serde_json::json!({
        "engine": "WPE WebKit 2.54.5, WPEDisplayHeadless, buffer-rendered",
        "url": arguments.url,
        "asked_size": [arguments.size.0, arguments.size.1],
        "frame_size": frame,
        "buffer_kinds": *seen.kinds.borrow(),
        "loaded": loaded,
        "failed": *seen.failed.borrow(),
        "ms": {
            "built": built.as_millis(),
            "load_complete": complete.as_millis(),
            "settled": settled.as_millis(),
            "read_frame": read,
        },
        "frames": seen.frames.get(),
        "resident_mib_all_processes": { "after_load": after_load, "at_end": resident() },
        "wheel": {
            "sent": waits.len(),
            "answered": came.len(),
            "ms_median": part(0.5),
            "ms_p90": part(0.9),
            "ms_max": sorted.last(),
            "scroll_y": scrolled_to,
        },
        "probe": serde_json::from_str::<serde_json::Value>(&probe)
            .unwrap_or(serde_json::Value::String(probe.clone())),
    });
    let written = serde_json::to_string_pretty(&metrics).unwrap();
    std::fs::write(arguments.out.join("metrics.json"), &written).unwrap();
    println!("{written}");
}
