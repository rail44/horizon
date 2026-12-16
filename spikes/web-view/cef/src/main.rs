//! A spike: CEF drawing a page off screen, its frames taken on the CPU
//! (`OnPaint`).
//!
//! The same steps as the Servo spike beside it: load, save what is drawn,
//! ask the page what it supports (`../probe.js`), scroll by the wheel,
//! and write what was measured.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cef::{args::Args, rc::Rc as _, *};

struct Arguments {
    url: String,
    size: (i32, i32),
    out: PathBuf,
    profile: Option<PathBuf>,
    wheels: usize,
    probe: String,
}

fn arguments() -> Arguments {
    let mut arguments = Arguments {
        url: "about:blank".to_owned(),
        size: (1280, 900),
        out: PathBuf::from("out"),
        profile: None,
        wheels: 30,
        probe: String::new(),
    };
    // Chromium's own switches (`--type=...`) are on the same command
    // line: what is not this spike's is left to it.
    let given: Vec<String> = std::env::args().skip(1).collect();
    let mut given = given.iter();
    while let Some(name) = given.next() {
        let Some(name) = name.strip_prefix("--spike-") else {
            continue;
        };
        let value = given
            .next()
            .unwrap_or_else(|| panic!("--spike-{name} takes a value"));
        match name {
            "url" => arguments.url = value.clone(),
            "size" => {
                let (width, height) = value.split_once('x').expect("WIDTHxHEIGHT");
                arguments.size = (width.parse().unwrap(), height.parse().unwrap());
            }
            "out" => arguments.out = PathBuf::from(value),
            "profile" => arguments.profile = Some(PathBuf::from(value)),
            "wheels" => arguments.wheels = value.parse().unwrap(),
            "probe" => arguments.probe = std::fs::read_to_string(value).expect("the probe"),
            other => panic!("unknown argument --spike-{other}"),
        }
    }
    arguments
}

/// What the handlers have seen, on CEF's UI thread, which is this
/// program's main thread.
#[derive(Default)]
struct Seen {
    size: Cell<(i32, i32)>,
    frames: Cell<usize>,
    frame: RefCell<(Vec<u8>, i32, i32)>,
    dirty: Cell<u64>,
    loading: Cell<Option<bool>>,
    status: Cell<i32>,
    failed: RefCell<Option<String>>,
    console: RefCell<Vec<String>>,
    answers: RefCell<Vec<String>>,
}

thread_local! {
    static SEEN: Seen = Seen::default();
}

/// What a script's answer is logged behind, so it is told from the page's
/// own messages.
const ANSWER: &str = "\u{1}spike:";

#[derive(Clone)]
struct Nothing;

wrap_app! {
    struct SpikeApp {
        nothing: Nothing,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(command_line) = command_line else { return };
            // No display and no GPU here: frames are composited in
            // software, which `OnPaint` is given either way.
            for switch in ["no-sandbox", "disable-gpu", "no-zygote", "use-mock-keychain"] {
                command_line.append_switch(Some(&switch.into()));
            }
            command_line
                .append_switch_with_value(Some(&"ozone-platform".into()), Some(&"headless".into()));
        }
    }
}

wrap_render_handler! {
    struct SpikeRender {
        nothing: Nothing,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (width, height) = SEEN.with(|seen| seen.size.get());
                rect.width = width;
                rect.height = height;
            }
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            if buffer.is_null() || width <= 0 || height <= 0 || type_ != PaintElementType::default() {
                return;
            }
            let bytes = unsafe { std::slice::from_raw_parts(buffer, (width * height * 4) as usize) };
            SEEN.with(|seen| {
                let mut frame = seen.frame.borrow_mut();
                frame.0.clear();
                frame.0.extend_from_slice(bytes);
                (frame.1, frame.2) = (width, height);
                seen.frames.set(seen.frames.get() + 1);
                let dirty: i64 = dirty_rects
                    .unwrap_or_default()
                    .iter()
                    .map(|rect| rect.width as i64 * rect.height as i64)
                    .sum();
                seen.dirty.set(seen.dirty.get() + dirty as u64);
            });
        }
    }
}

wrap_load_handler! {
    struct SpikeLoad {
        nothing: Nothing,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            _can_go_back: ::std::os::raw::c_int,
            _can_go_forward: ::std::os::raw::c_int,
        ) {
            SEEN.with(|seen| seen.loading.set(Some(is_loading != 0)));
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: ::std::os::raw::c_int,
        ) {
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                SEEN.with(|seen| seen.status.set(http_status_code));
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let said = format!(
                "{} {}",
                error_text.map(|text| text.to_string()).unwrap_or_default(),
                failed_url.map(|text| text.to_string()).unwrap_or_default()
            );
            SEEN.with(|seen| {
                seen.failed.borrow_mut().get_or_insert(said);
            });
        }
    }
}

wrap_display_handler! {
    struct SpikeDisplay {
        nothing: Nothing,
    }

    impl DisplayHandler {
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let message = message.map(|text| text.to_string()).unwrap_or_default();
            SEEN.with(|seen| match message.strip_prefix(ANSWER) {
                Some(answer) => seen.answers.borrow_mut().push(answer.to_owned()),
                None => {
                    let mut console = seen.console.borrow_mut();
                    if console.len() < 200 {
                        console.push(message);
                    }
                }
            });
            true as _
        }
    }
}

wrap_client! {
    struct SpikeClient {
        render: RenderHandler,
        load: LoadHandler,
        display: DisplayHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render.clone())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(self.load.clone())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(self.display.clone())
        }
    }
}

/// Runs CEF's loop until `done` or `limit` has passed. Says whether `done`
/// was reached.
fn spin(limit: Duration, done: impl Fn(&Seen) -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < limit {
        do_message_loop_work();
        if SEEN.with(|seen| done(seen)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

/// Spins until no frame has come for `quiet`, at most `limit`.
fn settle(quiet: Duration, limit: Duration) {
    let last = Cell::new((usize::MAX, Instant::now()));
    spin(limit, |seen| {
        let (frames, at) = last.get();
        if seen.frames.get() != frames {
            last.set((seen.frames.get(), Instant::now()));
            return false;
        }
        at.elapsed() > quiet
    });
}

fn save(path: PathBuf) {
    SEEN.with(|seen| {
        let frame = seen.frame.borrow();
        let (bgra, width, height) = (&frame.0, frame.1 as u32, frame.2 as u32);
        if bgra.is_empty() {
            eprintln!("no frame for {}", path.display());
            return;
        }
        let rgba: Vec<u8> = bgra
            .chunks_exact(4)
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect();
        image::RgbaImage::from_raw(width, height, rgba)
            .expect("a frame of its size")
            .save(path)
            .expect("the image written");
    });
}

fn evaluate(browser: &Browser, expression: &str) -> String {
    let before = SEEN.with(|seen| seen.answers.borrow().len());
    let code = format!("console.log({ANSWER:?} + String({expression}))");
    let frame = browser.main_frame().expect("the main frame");
    frame.execute_java_script(Some(&code.as_str().into()), None, 0);
    spin(Duration::from_secs(20), |seen| {
        seen.answers.borrow().len() > before
    });
    SEEN.with(|seen| seen.answers.borrow().get(before).cloned())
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

fn main() -> std::process::ExitCode {
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let command_line = args.as_cmd_line().unwrap();
    let is_browser = command_line.has_switch(Some(&CefString::from("type"))) != 1;
    let mut app = SpikeApp::new(Nothing);
    let ran = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if !is_browser {
        return (ran.max(0) as u8).into();
    }

    let arguments = arguments();
    std::fs::create_dir_all(&arguments.out).expect("the directory for what is written");
    SEEN.with(|seen| seen.size.set(arguments.size));
    let started = Instant::now();

    let profile = arguments
        .profile
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned());
    let profile = profile.as_deref().unwrap_or_default();
    let settings = Settings {
        no_sandbox: true as _,
        windowless_rendering_enabled: true as _,
        external_message_pump: true as _,
        root_cache_path: profile.into(),
        cache_path: profile.into(),
        persist_session_cookies: true as _,
        ..Default::default()
    };
    let initialized = initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    assert_eq!(initialized, 1, "CEF initialized");

    let window_info = WindowInfo {
        windowless_rendering_enabled: true as _,
        ..Default::default()
    };
    let browser_settings = BrowserSettings {
        windowless_frame_rate: 60,
        ..Default::default()
    };
    let mut client = SpikeClient::new(
        SpikeRender::new(Nothing),
        SpikeLoad::new(Nothing),
        SpikeDisplay::new(Nothing),
    );
    let browser = browser_host_create_browser_sync(
        Some(&window_info),
        Some(&mut client),
        Some(&arguments.url.as_str().into()),
        Some(&browser_settings),
        None,
        None,
    )
    .expect("a browser");
    let host = browser.host().expect("the browser's host");
    host.set_focus(true as _);
    let built = started.elapsed();

    let loaded = spin(Duration::from_secs(90), |seen| {
        seen.loading.get() == Some(false)
    });
    let complete = started.elapsed();
    settle(Duration::from_millis(1500), Duration::from_secs(20));
    let settled = started.elapsed();
    save(arguments.out.join("loaded.png"));
    let after_load = resident();
    let probe = match arguments.probe.is_empty() {
        true => String::new(),
        false => evaluate(&browser, &arguments.probe),
    };

    let mut waits = Vec::new();
    let at = MouseEvent {
        x: arguments.size.0 / 2,
        y: arguments.size.1 / 2,
        modifiers: 0,
    };
    for _ in 0..arguments.wheels {
        let before = SEEN.with(|seen| seen.frames.get());
        let sent = Instant::now();
        host.send_mouse_wheel_event(Some(&at), 0, -120);
        let came = spin(Duration::from_secs(2), |seen| seen.frames.get() != before);
        waits.push(match came {
            true => sent.elapsed().as_secs_f64() * 1000.,
            false => f64::NAN,
        });
    }
    settle(Duration::from_millis(800), Duration::from_secs(10));
    save(arguments.out.join("scrolled.png"));
    let scrolled_to = evaluate(&browser, "window.scrollY");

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
    let metrics = SEEN.with(|seen| {
        serde_json::json!({
            "engine": "CEF 158.0.7 (Chromium 158.0.8127.108), OnPaint, software compositing",
            "url": arguments.url,
            "size": [arguments.size.0, arguments.size.1],
            "loaded": loaded,
            "http_status": seen.status.get(),
            "failed": *seen.failed.borrow(),
            "ms": {
                "built": built.as_millis(),
                "load_complete": complete.as_millis(),
                "settled": settled.as_millis(),
            },
            "frames": seen.frames.get(),
            "dirty_megapixels": seen.dirty.get() as f64 / 1e6,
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
            "console": *seen.console.borrow(),
        })
    });
    let written = serde_json::to_string_pretty(&metrics).unwrap();
    std::fs::write(arguments.out.join("metrics.json"), &written).unwrap();
    println!("{written}");

    host.close_browser(true as _);
    spin(Duration::from_millis(500), |_| false);
    shutdown();
    0.into()
}
