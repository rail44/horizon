//! A spike: Servo, embedded, drawing a page off screen on the CPU.
//!
//! It loads a URL, saves what is drawn, asks the page what it supports
//! (`../probe.js`), scrolls by the wheel and types, and writes what it
//! measured. Nothing here is Horizon's: the question is whether the
//! engine shows the page and what holding it costs.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    EmbedderControl, EventLoopWaker, InputEvent, JSValue, LoadStatus, Modifiers, Opts, PrefValue,
    Preferences, RenderingContext, Servo, ServoBuilder, SoftwareRenderingContext, WebView,
    WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

/// The prefs servoshell turns on with
/// `--enable-experimental-web-platform-features`.
const EXPERIMENTAL: &[&str] = &[
    "dom_async_clipboard_enabled",
    "dom_entries_api_enabled",
    "dom_exec_command_enabled",
    "dom_fontface_enabled",
    "dom_indexeddb_enabled",
    "dom_intersection_observer_enabled",
    "dom_navigator_protocol_handlers_enabled",
    "dom_notification_enabled",
    "dom_offscreen_canvas_enabled",
    "dom_permissions_enabled",
    "dom_sanitizer_enabled",
    "dom_storage_manager_api_enabled",
    "layout_css_aspect_ratio_enabled",
    "layout_css_backdrop_filter_enabled",
    "layout_css_columns_enabled",
    "layout_css_container_queries_enabled",
    "layout_css_ellipse_corners_enabled",
    "layout_css_font_variations_enabled",
    "layout_css_writing_mode_enabled",
];

struct Arguments {
    url: Url,
    size: (u32, u32),
    out: PathBuf,
    profile: Option<PathBuf>,
    experimental: bool,
    wheels: usize,
    probe: String,
    kinds: Vec<String>,
}

fn arguments() -> Arguments {
    let mut given = std::env::args().skip(1);
    let mut arguments = Arguments {
        url: Url::parse("about:blank").unwrap(),
        size: (1280, 900),
        out: PathBuf::from("out"),
        profile: None,
        experimental: false,
        wheels: 30,
        probe: String::new(),
        kinds: Vec::new(),
    };
    while let Some(name) = given.next() {
        let mut value = || {
            given
                .next()
                .unwrap_or_else(|| panic!("{name} takes a value"))
        };
        match name.as_str() {
            "--url" => arguments.url = Url::parse(&value()).expect("a URL"),
            "--size" => {
                let value = value();
                let (width, height) = value.split_once('x').expect("WIDTHxHEIGHT");
                arguments.size = (width.parse().unwrap(), height.parse().unwrap());
            }
            "--out" => arguments.out = PathBuf::from(value()),
            "--profile" => arguments.profile = Some(PathBuf::from(value())),
            "--experimental" => arguments.experimental = true,
            "--wheels" => arguments.wheels = value().parse().unwrap(),
            "--probe" => arguments.probe = std::fs::read_to_string(value()).expect("the probe"),
            "--type" => arguments.kinds.push(value()),
            other => panic!("unknown argument {other}"),
        }
    }
    arguments
}

#[derive(Clone)]
struct Waker;

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {}
}

#[derive(Default)]
struct Seen {
    status: Cell<Option<LoadStatus>>,
    frames: Cell<usize>,
    crashed: RefCell<Option<String>>,
    console: RefCell<Vec<String>>,
    controls: RefCell<Vec<String>>,
}

impl WebViewDelegate for Seen {
    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        self.status.set(Some(status));
    }

    fn notify_new_frame_ready(&self, _: WebView) {
        self.frames.set(self.frames.get() + 1);
    }

    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        *self.crashed.borrow_mut() = Some(reason);
    }

    fn show_console_message(&self, _: WebView, level: servo::ConsoleLogLevel, message: String) {
        let mut console = self.console.borrow_mut();
        if console.len() < 200 {
            console.push(format!("{level:?}: {message}"));
        }
    }

    fn show_embedder_control(&self, _: WebView, control: EmbedderControl) {
        let name = match &control {
            EmbedderControl::SelectElement(..) => "select",
            EmbedderControl::ColorPicker(..) => "color",
            EmbedderControl::FilePicker(..) => "file",
            EmbedderControl::InputMethod(..) => "input-method",
            EmbedderControl::SimpleDialog(..) => "dialog",
            EmbedderControl::ContextMenu(..) => "context-menu",
            _ => "other",
        };
        self.controls.borrow_mut().push(name.to_owned());
    }
}

struct Spike {
    servo: Servo,
    context: Rc<SoftwareRenderingContext>,
    webview: WebView,
    seen: Rc<Seen>,
    out: PathBuf,
}

impl Spike {
    /// Runs Servo's loop until `done` or `limit` has passed, painting each
    /// frame that is ready. Says whether `done` was reached.
    fn spin(&self, limit: Duration, done: impl Fn() -> bool) -> bool {
        let started = Instant::now();
        let mut painted = self.seen.frames.get();
        while started.elapsed() < limit {
            self.servo.spin_event_loop();
            if self.seen.frames.get() != painted {
                painted = self.seen.frames.get();
                self.webview.paint();
                self.context.present();
            }
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }

    /// Spins until no frame has come for `quiet`, at most `limit`.
    fn settle(&self, quiet: Duration, limit: Duration) {
        let last = Cell::new((self.seen.frames.get(), Instant::now()));
        self.spin(limit, || {
            let (frames, at) = last.get();
            if self.seen.frames.get() != frames {
                last.set((self.seen.frames.get(), Instant::now()));
                return false;
            }
            at.elapsed() > quiet
        });
    }

    fn save(&self, name: &str) -> Duration {
        self.webview.paint();
        let started = Instant::now();
        let size = self.context.size();
        let rect = servo::DeviceIntRect::from_origin_and_size(
            Default::default(),
            servo::DeviceIntSize::new(size.width as i32, size.height as i32),
        );
        let image = self.context.read_to_image(rect);
        let read = started.elapsed();
        match image {
            Some(image) => image.save(self.out.join(name)).expect("the image written"),
            None => eprintln!("no image for {name}"),
        }
        read
    }

    fn evaluate(&self, script: &str) -> String {
        let answer = Rc::new(RefCell::new(None));
        let kept = answer.clone();
        self.webview.evaluate_javascript(script, move |result| {
            *kept.borrow_mut() = Some(match result {
                Ok(JSValue::String(text)) => text,
                Ok(other) => format!("{other:?}"),
                Err(error) => format!("error: {error:?}"),
            });
        });
        self.spin(Duration::from_secs(20), || answer.borrow().is_some());
        answer
            .borrow_mut()
            .take()
            .unwrap_or_else(|| "no answer".to_owned())
    }
}

/// The resident set of this process, in MiB.
fn resident() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|line| line.starts_with("VmRSS:"));
    let kib = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<f64>().ok());
    kib.unwrap_or(0.) / 1024.
}

fn main() {
    let arguments = arguments();
    std::fs::create_dir_all(&arguments.out).expect("the directory for what is written");
    let started = Instant::now();

    let size = PhysicalSize::new(arguments.size.0, arguments.size.1);
    let context = Rc::new(SoftwareRenderingContext::new(size).expect("a rendering context"));
    context.make_current().expect("the context made current");

    let opts = Opts {
        config_dir: arguments.profile.clone(),
        certificate_path: std::env::var("SPIKE_CA").ok(),
        ..Default::default()
    };
    let servo = ServoBuilder::default()
        .opts(opts)
        .preferences(Preferences::default())
        .event_loop_waker(Box::new(Waker))
        .build();
    if arguments.experimental {
        for name in EXPERIMENTAL {
            servo.set_preference(name, PrefValue::Bool(true));
        }
    }

    let seen = Rc::new(Seen::default());
    let webview = WebViewBuilder::new(&servo, context.clone())
        .url(arguments.url.clone())
        .delegate(seen.clone())
        .build();
    let spike = Spike {
        servo,
        context,
        webview,
        seen,
        out: arguments.out.clone(),
    };
    let built = started.elapsed();

    let loaded = spike.spin(Duration::from_secs(90), || {
        spike.seen.status.get() == Some(LoadStatus::Complete)
    });
    let complete = started.elapsed();
    spike.settle(Duration::from_millis(1500), Duration::from_secs(20));
    let settled = started.elapsed();
    let read = spike.save("loaded.png");
    let after_load = resident();
    let probe = match arguments.probe.is_empty() {
        true => String::new(),
        false => spike.evaluate(&arguments.probe),
    };

    // The wheel, one notch at a time, each waited for until its frame
    // has come.
    let mut waits = Vec::new();
    for _ in 0..arguments.wheels {
        let before = spike.seen.frames.get();
        let sent = Instant::now();
        let delta = WheelDelta {
            x: 0.,
            y: -120.,
            z: 0.,
            mode: WheelMode::DeltaPixel,
        };
        let point = servo::DevicePoint::new(size.width as f32 / 2., size.height as f32 / 2.);
        let event = WheelEvent::new(delta, point.into(), Modifiers::default());
        spike.webview.notify_input_event(InputEvent::Wheel(event));
        let came = spike.spin(Duration::from_secs(2), || spike.seen.frames.get() != before);
        waits.push(match came {
            true => sent.elapsed().as_secs_f64() * 1000.,
            false => f64::NAN,
        });
    }
    spike.settle(Duration::from_millis(800), Duration::from_secs(10));
    spike.save("scrolled.png");
    let scrolled_to = spike.evaluate("String(window.scrollY)");

    let mut typed = Vec::new();
    for (index, script) in arguments.kinds.iter().enumerate() {
        typed.push(spike.evaluate(script));
        spike.settle(Duration::from_millis(500), Duration::from_secs(5));
        spike.save(&format!("typed-{index}.png"));
    }

    let came: Vec<f64> = waits
        .iter()
        .copied()
        .filter(|wait| !wait.is_nan())
        .collect();
    let mut sorted = came.clone();
    sorted.sort_by(f64::total_cmp);
    let at = |part: f64| {
        sorted
            .get(((sorted.len() as f64 - 1.) * part) as usize)
            .copied()
    };
    let metrics = serde_json::json!({
        "engine": "servo 0.9.0, SoftwareRenderingContext",
        "url": arguments.url.as_str(),
        "size": [size.width, size.height],
        "experimental": arguments.experimental,
        "loaded": loaded,
        "crashed": *spike.seen.crashed.borrow(),
        "ms": {
            "built": built.as_millis(),
            "load_complete": complete.as_millis(),
            "settled": settled.as_millis(),
            "read_frame": read.as_secs_f64() * 1000.,
        },
        "frames": spike.seen.frames.get(),
        "resident_mib": { "after_load": after_load, "at_end": resident() },
        "wheel": {
            "sent": waits.len(),
            "answered": came.len(),
            "ms_median": at(0.5),
            "ms_p90": at(0.9),
            "ms_max": sorted.last(),
            "scroll_y": scrolled_to,
        },
        "probe": serde_json::from_str::<serde_json::Value>(&probe)
            .unwrap_or(serde_json::Value::String(probe)),
        "typed": typed,
        "controls": *spike.seen.controls.borrow(),
        "console": *spike.seen.console.borrow(),
    });
    let written = serde_json::to_string_pretty(&metrics).unwrap();
    std::fs::write(Path::new(&arguments.out).join("metrics.json"), &written).unwrap();
    println!("{written}");
}
