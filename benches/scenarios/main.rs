//! Scenarios that time the shell's views a frame at a time, with no
//! window: what a key, a wheel step, a chunk of output or of an answer
//! costs before the page can be drawn, and how that cost moves as what is
//! shown grows.
//!
//! A frame here is the three things a window does between an input and a
//! picture, each timed on its own:
//!
//! - `act`: the input handed to the document, its handlers, and the
//!   signals' effects (the writes to the document);
//! - `layout`: `App::resolve` (style, layout, text, and the work that
//!   follows a layout);
//! - `scene`: `blitz_paint::paint_scene` into a recording scene (what is
//!   drawn, as commands).
//!
//! Turning the commands into pixels is the GPU's in a window and is not
//! timed here. With `--window` the frames are drawn into a window on the
//! desktop instead (`window.rs`), and the third part is `render`: the
//! scene, the GPU's work on it and its presentation, which waits for the
//! display. With `--gpu` they are drawn by Vello on the GPU with no window
//! and read back, and `render` is that: what a view that keeps pixels on
//! the renderer's device (the terminal's rows) does in a window, and what
//! the recording scene does not see.
//!
//! ```sh
//! cargo bench --bench scenarios                # every scenario
//! cargo bench --bench scenarios -- --json out.json
//! cargo bench --bench scenarios -- --window    # drawn into a window
//! cargo bench --bench scenarios -- --gpu       # drawn on the GPU, no window
//! cargo bench --bench scenarios -- --release-extensions
//! ```
//!
//! The extensions are read as `scripts/extensions.sh build` leaves them,
//! and with `--release-extensions` as it does with `--release`.

use std::time::{Duration, Instant};

use anyrender::PaintScene;
use horizon_ui::blitz_traits::events::{
    BlitzImeEvent, BlitzKeyEvent, BlitzWheelDelta, BlitzWheelEvent, KeyState, PointerCoords,
    UiEvent,
};
use horizon_ui::{App, El};
use keyboard_types::{Key, Modifiers, NamedKey};

mod agent;
mod agent_program;
mod board;
mod markdown;
mod report;
mod shell;
#[path = "../../tests/support/mod.rs"]
mod support;
mod terminal;
mod window;

/// What one frame took.
#[derive(Clone, Copy, Default)]
pub struct Frame {
    pub act: Duration,
    pub layout: Duration,
    /// The scene's commands; drawn into a window, those and the GPU's work
    /// and the presentation.
    pub scene: Duration,
}

impl Frame {
    pub fn total(&self) -> Duration {
        self.act + self.layout + self.scene
    }
}

/// A view in a document of its own, and the frames timed on it.
pub struct Stage {
    pub app: App,
    /// When the stage began: the clock CSS animations run on in
    /// [`Stage::frame_animated`].
    clock: Instant,
    size: (u32, u32),
    scene: anyrender::Scene,
    /// With `--gpu`, the renderer the page is drawn with: Vello on the GPU,
    /// with no window, read back after each frame.
    gpu: Option<anyrender_vello::VelloImageRenderer>,
    pub frames: Vec<Frame>,
}

/// Whether the frames are drawn on the GPU with no window: `--gpu`.
static ON_GPU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn on_gpu() -> bool {
    ON_GPU.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the extensions are read as built for a release Horizon:
/// `--release-extensions`.
static RELEASE_EXTENSIONS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The profile the extensions are read as built in.
pub fn extensions_profile() -> &'static str {
    match RELEASE_EXTENSIONS.load(std::sync::atomic::Ordering::Relaxed) {
        true => "release",
        false => "debug",
    }
}

/// Where the extensions are built in that profile, under the workspace
/// `root`.
pub fn extensions_built(root: &std::path::Path) -> std::path::PathBuf {
    root.join("target/wasm32-wasip2").join(extensions_profile())
}

fn gpu_renderer(width: u32, height: u32) -> Option<anyrender_vello::VelloImageRenderer> {
    use anyrender::ImageRenderer as _;
    on_gpu().then(|| anyrender_vello::VelloImageRenderer::new(width, height))
}

impl Stage {
    /// A view in a document of `width` by `height`; drawn into a window,
    /// of the size the window can be given.
    pub fn new(width: u32, height: u32, css: &str, view: impl FnOnce() -> El) -> Self {
        let (width, height) = match window::is_open() {
            true => window::fit(width, height),
            false => (width, height),
        };
        let app = App::new(width, height, "Horizon", css, view);
        let mut stage = Self {
            app,
            clock: Instant::now(),
            size: (width, height),
            scene: anyrender::Scene::new(),
            gpu: gpu_renderer(width, height),
            frames: Vec::new(),
        };
        stage.settle();
        stage
    }

    /// Draws the page, and how long that took.
    fn paint(&mut self) -> Duration {
        let document = self.app.document();
        let (width, height) = self.size;
        if window::is_open() {
            return window::render(&document, width, height);
        }
        if let Some(renderer) = &mut self.gpu {
            use anyrender::ImageRenderer as _;
            let mut pixels = Vec::new();
            let started = Instant::now();
            renderer.render_to_vec(
                |scene| {
                    let mut document = document.borrow_mut();
                    blitz_paint::paint_scene(scene, &mut document, 1.0, width, height, 0, 0)
                },
                &mut pixels,
            );
            return started.elapsed();
        }
        let started = Instant::now();
        self.scene.reset();
        blitz_paint::paint_scene(
            &mut self.scene,
            &mut document.borrow_mut(),
            1.0,
            width,
            height,
            0,
            0,
        );
        started.elapsed()
    }

    /// One frame around `act`, timed.
    pub fn frame(&mut self, act: impl FnOnce(&App)) {
        let started = Instant::now();
        act(&self.app);
        self.app.run_effects();
        let act = started.elapsed();
        let started = Instant::now();
        self.app.resolve();
        let layout = started.elapsed();
        let scene = self.paint();
        self.frames.push(Frame { act, layout, scene });
    }

    /// As [`Stage::frame`], with the page laid out at the time since the
    /// stage began, as a window lays it out: CSS animations move.
    pub fn frame_animated(&mut self, act: impl FnOnce(&App)) {
        let started = Instant::now();
        act(&self.app);
        self.app.run_effects();
        let act = started.elapsed();
        let started = Instant::now();
        self.app.resolve_at(self.clock.elapsed().as_secs_f64());
        let layout = started.elapsed();
        let scene = self.paint();
        self.frames.push(Frame { act, layout, scene });
    }

    /// A frame that is not timed: what a scenario does to get to where it
    /// measures from.
    pub fn settle(&mut self) {
        self.app.run_effects();
        self.app.resolve();
        self.paint();
    }

    /// Untimed frames until `met` holds.
    pub fn until(&mut self, what: &str, met: impl Fn() -> bool) {
        let started = Instant::now();
        loop {
            self.settle();
            if met() {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(30), "no {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Untimed frames until the page's text has `text` in it.
    pub fn until_text(&mut self, what: &str, text: &str) {
        let document = self.app.document();
        self.until(what, || {
            let document = document.borrow();
            document.root_element().text_content().contains(text)
        });
    }

    /// The window at another size.
    pub fn resize(&mut self, width: u32, height: u32) {
        use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};
        let (width, height) = match window::is_open() {
            true => window::fit(width, height),
            false => (width, height),
        };
        self.size = (width, height);
        if self.gpu.is_some() {
            self.gpu = gpu_renderer(width, height);
        }
        let document = self.app.document();
        (document.borrow_mut()).set_viewport(Viewport::new(width, height, 1.0, ColorScheme::Light));
    }
}

pub fn key(app: &App, key: Key, modifiers: Modifiers) {
    let text = match &key {
        Key::Character(text) if (modifiers - Modifiers::SHIFT).is_empty() => {
            Some(text.as_str().into())
        }
        _ => None,
    };
    app.dispatch(UiEvent::KeyDown(BlitzKeyEvent {
        text,
        key,
        code: keyboard_types::Code::Unidentified,
        modifiers,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
}

pub fn character(app: &App, character: char) {
    key(
        app,
        Key::Character(character.to_string()),
        Modifiers::default(),
    );
}

pub fn named(app: &App, named: NamedKey) {
    key(app, Key::Named(named), Modifiers::default());
}

/// Text as an input method commits it into the focused field.
pub fn commit(app: &App, text: &str) {
    app.dispatch(UiEvent::Ime(BlitzImeEvent::Commit(text.to_string())));
}

/// The wheel turned at a point of the page, `up` pixels towards the top.
pub fn wheel(app: &App, at: (f32, f32), up: f64) {
    horizon_ui::testing::move_to(app, at.0, at.1);
    app.dispatch(UiEvent::Wheel(BlitzWheelEvent {
        delta: BlitzWheelDelta::Pixels(0., up),
        phase: Default::default(),
        source: Default::default(),
        coords: PointerCoords {
            page_x: at.0,
            page_y: at.1,
            screen_x: at.0,
            screen_y: at.1,
            client_x: at.0,
            client_y: at.1,
        },
        buttons: Default::default(),
        mods: Default::default(),
        element: Default::default(),
    }));
}

/// A scenario: frames timed with the content at each of `sizes`.
pub struct Scenario {
    pub name: &'static str,
    /// What a size counts.
    pub unit: &'static str,
    pub sizes: &'static [usize],
    pub run: fn(usize) -> Vec<Frame>,
}

fn scenarios() -> Vec<Scenario> {
    let mut all = Vec::new();
    all.extend(terminal::scenarios());
    all.extend(board::scenarios());
    all.extend(markdown::scenarios());
    all.extend(shell::scenarios());
    all.extend(agent::scenarios());
    all.extend(agent_program::scenarios());
    all
}

fn main() {
    let mut filter = None;
    let mut json = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--json" => json = arguments.next(),
            "--window" => window::open(),
            "--gpu" => ON_GPU.store(true, std::sync::atomic::Ordering::Relaxed),
            "--release-extensions" => {
                RELEASE_EXTENSIONS.store(true, std::sync::atomic::Ordering::Relaxed)
            }
            // What `cargo bench` passes to every bench target.
            "--bench" => {}
            "--list" => {
                for scenario in scenarios() {
                    println!("{} ({})", scenario.name, scenario.unit);
                }
                return;
            }
            _ => filter = Some(argument),
        }
    }
    // Drawn into a window, a frame is on time when it is done within the
    // display's refresh after the one before it.
    let shown = window::is_open().then(window::refresh_interval);
    let mut measured = Vec::new();
    for scenario in scenarios() {
        if filter
            .as_ref()
            .is_some_and(|filter| !scenario.name.contains(filter.as_str()))
        {
            continue;
        }
        for &size in scenario.sizes {
            eprintln!("{} at {size} {}", scenario.name, scenario.unit);
            let frames = (scenario.run)(size);
            measured.push(report::Measured::of(&scenario, size, &frames, shown));
        }
    }
    print!("{}", report::table(&measured, on_gpu()));
    if let Some(path) = json {
        std::fs::write(&path, report::json(&measured)).expect("the JSON file written");
    }
}
