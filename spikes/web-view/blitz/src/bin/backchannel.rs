//! What crosses the boundary besides the draw commands, when the page lives
//! in another process: the cursor, IME, the clipboard, navigation, the
//! title, and what the host sends in (pointer, keys, IME, paste).
//!
//! The same two roles as `stream`: run plainly it is the host, which starts
//! itself again with `--serve` and talks over the child's stdin and stdout.
//! The engine gives the document a `ShellProvider` and a
//! `NavigationProvider` that turn each call into a message to the host.
//! The host runs a fixed script of steps against a page of its own (a
//! link, a paragraph to select, a text field, a textarea, a `<select>`,
//! an element with `cursor: pointer`), and writes what came back for each
//! step, with how long it took, into `steps.json`, and a picture after the
//! steps that change what is shown.
//!
//! ```text
//! backchannel [--out DIR]
//! ```

use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use anyrender::recording::{GlyphRunCommand, RenderCommand, Scene};
use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{Document, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::events::{
    BlitzImeEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, KeyState, MouseEventButton,
    MouseEventButtons, PointerCoords, PointerDetails, UiEvent, UiEventData,
};
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::shell::{ClipboardError, ColorScheme, ShellProvider, Viewport};
use blitz_traits::time::Timestamp;
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};
use peniko::{Blob, Fill, FontData, color::palette::css::WHITE, kurbo::Rect};
use serde::{Deserialize, Serialize};

const PAGE: &str = r#"<!doctype html>
<html><head><title>Back-channel page</title>
<style>
  body { font: 16px sans-serif; margin: 20px; }
  #point { cursor: pointer; background: #def; padding: 8px; width: 200px; }
  #para { width: 600px; }
  input, textarea, select { font: 16px sans-serif; }
  #field { width: 300px; }
  #area { width: 300px; height: 80px; }
</style></head>
<body>
  <p><a id="link" href="https://example.com/next">A link to another page</a></p>
  <div id="point">An element with cursor: pointer</div>
  <p id="para">Selectable text: the quick brown fox jumps over the lazy dog.</p>
  <p><input id="field" type="text" value=""></p>
  <p><textarea id="area"></textarea></p>
  <p><select id="choice"><option>first</option><option>second</option></select></p>
</body></html>"#;

const SIZE: (u32, u32) = (800, 600);

// ------------------------------------------------------------------ wire

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct FontRef {
    blob: u64,
    index: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct NoImage;

type WireCommand = RenderCommand<FontRef, anyrender::Paint, NoImage>;

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
enum PointerKind {
    Move,
    Down,
    Up,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
enum ToEngine {
    /// Client (viewport) coordinates, CSS pixels.
    Pointer { kind: PointerKind, x: f32, y: f32, ctrl: bool, held: bool },
    /// A character, or a named key ("Enter", "Backspace", ...).
    Key { key: String, down: bool, ctrl: bool },
    Ime(ImeMessage),
    Paste(String),
    Quit,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
enum ImeMessage {
    Enabled,
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Disabled,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
enum ToHost {
    Ready,
    Font { id: FontRef, bytes: Vec<u8> },
    Frame { commands: Vec<WireCommand> },
    // What the document asks of its shell.
    Redraw,
    Cursor(Option<String>),
    Title(String),
    ImeEnabled(bool),
    /// Viewport coordinates, as the document gives them.
    ImeArea { x: f32, y: f32, width: f32, height: f32 },
    ClipboardSet(String),
    ClipboardRequest,
    FileDialog { multiple: bool },
    Navigate { url: String, method: String },
}

fn send<T: Serialize>(to: &mut impl Write, message: &T) {
    let bytes = rmp_serde::to_vec_named(message).expect("encoded");
    to.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
    to.write_all(&bytes).unwrap();
    to.flush().unwrap();
}

fn receive<T: for<'a> Deserialize<'a>>(from: &mut impl Read) -> Option<T> {
    let mut length = [0; 4];
    from.read_exact(&mut length).ok()?;
    let mut bytes = vec![0; u32::from_le_bytes(length) as usize];
    from.read_exact(&mut bytes).ok()?;
    Some(rmp_serde::from_slice(&bytes).expect("decoded"))
}

fn map_font<F, G, B: Clone, I, J>(
    command: &RenderCommand<F, B, I>,
    font: impl FnOnce(&F) -> G,
) -> RenderCommand<G, B, J> {
    match command {
        RenderCommand::PushLayer(c) => RenderCommand::PushLayer(anyrender::recording::LayerCommand {
            fill: c.fill,
            blend: c.blend,
            alpha: c.alpha,
            transform: c.transform,
            clip: c.clip.clone(),
            filter: None,
            backdrop_filter: None,
        }),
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

/// The document's shell, as messages. Calls arrive while the document is
/// handling an event; they are queued and written before the frame.
struct RemoteShell(Arc<Mutex<Vec<ToHost>>>);

impl ShellProvider for RemoteShell {
    fn request_redraw(&self) {
        self.0.lock().unwrap().push(ToHost::Redraw);
    }
    fn set_cursor(&self, icon: Option<cursor_icon::CursorIcon>) {
        self.0
            .lock()
            .unwrap()
            .push(ToHost::Cursor(icon.map(|icon| icon.name().to_string())));
    }
    fn set_window_title(&self, title: String) {
        self.0.lock().unwrap().push(ToHost::Title(title));
    }
    fn set_ime_enabled(&self, is_enabled: bool) {
        self.0.lock().unwrap().push(ToHost::ImeEnabled(is_enabled));
    }
    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.0
            .lock()
            .unwrap()
            .push(ToHost::ImeArea { x, y, width, height });
    }
    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        self.0.lock().unwrap().push(ToHost::ClipboardRequest);
        Ok(())
    }
    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.0.lock().unwrap().push(ToHost::ClipboardSet(text));
        Ok(())
    }
    fn open_file_dialog(
        &self,
        multiple: bool,
        _filter: Option<blitz_traits::shell::FileDialogFilter>,
    ) -> Vec<std::path::PathBuf> {
        // Synchronous in Blitz: the document waits for the answer. Over a
        // pipe that would block the engine, so the spike answers nothing.
        self.0.lock().unwrap().push(ToHost::FileDialog { multiple });
        Vec::new()
    }
}

struct RemoteNavigation(Arc<Mutex<Vec<ToHost>>>);

impl NavigationProvider for RemoteNavigation {
    fn navigate_to(&self, options: NavigationOptions) {
        self.0.lock().unwrap().push(ToHost::Navigate {
            url: options.url.to_string(),
            method: options.method.to_string(),
        });
    }
}

fn pointer(kind: PointerKind, x: f32, y: f32, ctrl: bool, held: bool, scroll: (f64, f64)) -> UiEventData {
    let (page_x, page_y) = (x + scroll.0 as f32, y + scroll.1 as f32);
    let pressed = matches!(kind, PointerKind::Down) || held;
    let event = BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x,
            page_y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        button: MouseEventButton::Main,
        buttons: if pressed {
            MouseEventButtons::from(MouseEventButton::Main)
        } else {
            MouseEventButtons::None
        },
        mods: if ctrl { Modifiers::CONTROL } else { Modifiers::empty() },
        details: PointerDetails::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    };
    match kind {
        PointerKind::Move => UiEventData::PointerMove(event),
        PointerKind::Down => UiEventData::PointerDown(event),
        PointerKind::Up => UiEventData::PointerUp(event),
    }
}

fn key(name: &str, down: bool, ctrl: bool) -> UiEventData {
    let key = match name {
        "Enter" => Key::Named(NamedKey::Enter),
        "Backspace" => Key::Named(NamedKey::Backspace),
        "Tab" => Key::Named(NamedKey::Tab),
        "ArrowLeft" => Key::Named(NamedKey::ArrowLeft),
        other => Key::Character(other.to_string()),
    };
    let text = match (&key, down, ctrl) {
        (Key::Character(text), true, false) => Some(smol_str::SmolStr::new(text)),
        _ => None,
    };
    let event = BlitzKeyEvent {
        key,
        code: Code::Unidentified,
        modifiers: if ctrl { Modifiers::CONTROL } else { Modifiers::empty() },
        location: Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: if down { KeyState::Pressed } else { KeyState::Released },
        text,
    };
    if down {
        UiEventData::KeyDown(event)
    } else {
        UiEventData::KeyUp(event)
    }
}

fn serve() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let config = DocumentConfig {
        viewport: Some(Viewport::new(SIZE.0, SIZE.1, 1.0, ColorScheme::Light)),
        shell_provider: Some(Arc::new(RemoteShell(Arc::clone(&said)))),
        navigation_provider: Some(Arc::new(RemoteNavigation(Arc::clone(&said)))),
        ..Default::default()
    };
    let origin = Instant::now();
    let mut document: Box<dyn Document> = Box::new(HtmlDocument::from_markup(PAGE, config));
    document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);

    let mut out = BufWriter::new(std::io::stdout().lock());
    send(&mut out, &ToHost::Ready);

    let (tell, heard) = mpsc::channel::<ToEngine>();
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin().lock());
        while let Some(message) = receive::<ToEngine>(&mut input) {
            if tell.send(message).is_err() {
                break;
            }
        }
    });

    let mut fonts = std::collections::HashSet::new();
    let mut frame = |document: &mut Box<dyn Document>, out: &mut BufWriter<_>| {
        document.poll(None);
        document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);
        // What the document said while handling the event goes first.
        for message in said.lock().unwrap().drain(..) {
            send(out, &message);
        }
        let mut scene = Scene::new();
        blitz_paint::paint_scene(&mut scene, &mut document.inner_mut(), 1.0, SIZE.0, SIZE.1, 0, 0);
        let mut new_fonts = Vec::new();
        let commands: Vec<WireCommand> = scene
            .commands
            .iter()
            .map(|command| {
                map_font::<_, _, _, anyrender::filters::FilterImage, NoImage>(
                    command,
                    |font: &FontData| {
                        let id = FontRef { blob: font.data.id(), index: font.index };
                        if fonts.insert(id) {
                            new_fonts.push((id, font.data.data().to_vec()));
                        }
                        id
                    },
                )
            })
            .collect();
        for (id, bytes) in new_fonts {
            send(out, &ToHost::Font { id, bytes });
        }
        // Anything said while settling or painting.
        for message in said.lock().unwrap().drain(..) {
            send(out, &message);
        }
        send(out, &ToHost::Frame { commands });
    };
    frame(&mut document, &mut out);

    while let Ok(message) = heard.recv() {
        let scroll = {
            let inner = document.inner();
            let scroll = inner.viewport_scroll();
            (scroll.x, scroll.y)
        };
        let now = Timestamp::from_duration(origin.elapsed());
        let data = match message {
            ToEngine::Quit => return,
            ToEngine::Pointer { kind, x, y, ctrl, held } => pointer(kind, x, y, ctrl, held, scroll),
            ToEngine::Key { key: name, down, ctrl } => key(&name, down, ctrl),
            ToEngine::Ime(ime) => UiEventData::Ime(match ime {
                ImeMessage::Enabled => BlitzImeEvent::Enabled,
                ImeMessage::Preedit(text, cursor) => BlitzImeEvent::Preedit(text, cursor),
                ImeMessage::Commit(text) => BlitzImeEvent::Commit(text),
                ImeMessage::Disabled => BlitzImeEvent::Disabled,
            }),
            ToEngine::Paste(text) => UiEventData::Paste(text),
        };
        document.handle_ui_event(UiEvent::new(data, now));
        frame(&mut document, &mut out);
    }
}

// ------------------------------------------------------------------ host

fn replay(commands: &[WireCommand], fonts: &std::collections::HashMap<FontRef, FontData>) -> Vec<u8> {
    let scene = Scene {
        tolerance: Scene::new().tolerance,
        commands: commands
            .iter()
            .map(|command| {
                map_font::<_, _, _, NoImage, anyrender::filters::FilterImage>(command, |id| {
                    fonts[id].clone()
                })
            })
            .collect(),
    };
    render_to_buffer::<VelloCpuImageRenderer, _>(
        |painter| {
            painter.fill(
                Fill::NonZero,
                Default::default(),
                WHITE,
                Default::default(),
                &Rect::new(0., 0., SIZE.0 as f64, SIZE.1 as f64),
                AntiAliasing::Enabled,
            );
            scene.replay(painter, Default::default())
        },
        SIZE.0,
        SIZE.1,
    )
}

/// What came back for one step: every message until its frame, with when
/// it arrived after the step's first input was written.
struct Answer {
    messages: Vec<(f64, ToHost)>,
    frame_ms: f64,
    commands: Vec<WireCommand>,
}

struct Host {
    to: BufWriter<std::process::ChildStdin>,
    from: BufReader<std::process::ChildStdout>,
    fonts: std::collections::HashMap<FontRef, FontData>,
}

impl Host {
    /// Sends `inputs` one at a time, each followed by its frame, and
    /// gathers what came back for all of them.
    fn step(&mut self, inputs: &[ToEngine]) -> Answer {
        let sent = Instant::now();
        let mut messages = Vec::new();
        let mut frame_ms = 0.;
        let mut commands = Vec::new();
        for input in inputs {
            send(&mut self.to, input);
            loop {
                let message: ToHost = receive(&mut self.from).expect("the engine answers");
                let at = sent.elapsed().as_secs_f64() * 1000.;
                match message {
                    ToHost::Font { id, bytes } => {
                        self.fonts
                            .insert(id, FontData::new(Blob::new(Arc::new(bytes)), id.index));
                    }
                    ToHost::Frame { commands: these } => {
                        frame_ms = at;
                        commands = these;
                        break;
                    }
                    other => messages.push((at, other)),
                }
            }
        }
        Answer { messages, frame_ms, commands }
    }
}

fn host(out: PathBuf) {
    std::fs::create_dir_all(&out).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the engine");
    let mut host = Host {
        to: BufWriter::new(child.stdin.take().unwrap()),
        from: BufReader::new(child.stdout.take().unwrap()),
        fonts: Default::default(),
    };
    assert!(matches!(receive::<ToHost>(&mut host.from), Some(ToHost::Ready)));
    // The first frame, and whatever the document said while loading.
    let mut first = Vec::new();
    let first_commands = loop {
        match receive::<ToHost>(&mut host.from).unwrap() {
            ToHost::Font { id, bytes } => {
                host.fonts
                    .insert(id, FontData::new(Blob::new(Arc::new(bytes)), id.index));
            }
            ToHost::Frame { commands } => break commands,
            other => first.push(other),
        }
    };
    let save = |host: &Host, commands: &[WireCommand], name: &str| {
        image::RgbaImage::from_raw(SIZE.0, SIZE.1, replay(commands, &host.fonts))
            .unwrap()
            .save(out.join(name))
            .unwrap();
    };
    save(&host, &first_commands, "0-loaded.png");

    use PointerKind::*;
    let p = |kind, x, y| ToEngine::Pointer { kind, x, y, ctrl: false, held: false };
    let drag = |x, y| ToEngine::Pointer { kind: Move, x, y, ctrl: false, held: true };
    let k = |key: &str, ctrl| {
        [
            ToEngine::Key { key: key.into(), down: true, ctrl },
            ToEngine::Key { key: key.into(), down: false, ctrl },
        ]
    };
    // Positions on the page above, in CSS pixels (found from loaded.png).
    let link = (60., 36.);
    let point = (80., 80.);
    let para = (30., 138.);
    let para_end = (300., 138.);
    let field = (60., 170.);
    let area = (60., 230.);
    let choice = (40., 330.);
    let empty = (700., 500.);

    let mut steps: Vec<(&str, Vec<ToEngine>, Option<&str>)> = vec![
        ("pointer over the link", vec![p(Move, link.0, link.1)], None),
        ("pointer over cursor: pointer", vec![p(Move, point.0, point.1)], None),
        ("pointer over the paragraph", vec![p(Move, para.0, para.1)], None),
        ("pointer over the text field", vec![p(Move, field.0, field.1)], None),
        ("pointer over nothing", vec![p(Move, empty.0, empty.1)], None),
        (
            "select text in the paragraph by dragging",
            vec![
                p(Move, para.0, para.1),
                p(Down, para.0, para.1),
                drag(150., para_end.1),
                drag(para_end.0, para_end.1),
                p(Up, para_end.0, para_end.1),
            ],
            Some("1-selected.png"),
        ),
    ];
    steps.push(("ctrl+c", k("c", true).to_vec(), None));
    steps.push((
        "click the text field (focus)",
        vec![p(Down, field.0, field.1), p(Up, field.0, field.1)],
        None,
    ));
    let mut typing = Vec::new();
    for ch in "hello".chars() {
        typing.extend(k(&ch.to_string(), false));
    }
    steps.push(("type 'hello'", typing, Some("2-typed.png")));
    steps.push((
        "IME: enable, preedit 'にほん'",
        vec![
            ToEngine::Ime(ImeMessage::Enabled),
            ToEngine::Ime(ImeMessage::Preedit("にほん".into(), Some((9, 9)))),
        ],
        Some("3-preedit.png"),
    ));
    steps.push((
        "IME: preedit again 'にほんご'",
        vec![ToEngine::Ime(ImeMessage::Preedit("にほんご".into(), Some((12, 12))))],
        None,
    ));
    steps.push((
        "IME: commit '日本'",
        vec![
            ToEngine::Ime(ImeMessage::Preedit(String::new(), None)),
            ToEngine::Ime(ImeMessage::Commit("日本".into())),
        ],
        Some("4-committed.png"),
    ));
    steps.push(("ctrl+v", k("v", true).to_vec(), None));
    steps.push(("the host answers the paste", vec![ToEngine::Paste(" pasted".into())], Some("5-pasted.png")));
    steps.push((
        "click the textarea (focus moves)",
        vec![p(Down, area.0, area.1), p(Up, area.0, area.1)],
        None,
    ));
    let mut lines = Vec::new();
    for ch in "ab".chars() {
        lines.extend(k(&ch.to_string(), false));
    }
    lines.extend(k("Enter", false));
    for ch in "cd".chars() {
        lines.extend(k(&ch.to_string(), false));
    }
    steps.push(("type two lines in the textarea", lines, Some("6-textarea.png")));
    steps.push((
        "click the select",
        vec![p(Down, choice.0, choice.1), p(Up, choice.0, choice.1)],
        Some("7-select.png"),
    ));
    steps.push((
        "click the link",
        vec![p(Move, link.0, link.1), p(Down, link.0, link.1), p(Up, link.0, link.1)],
        None,
    ));

    let mut report = vec![serde_json::json!({
        "step": "load",
        "messages": first.iter().map(|m| format!("{m:?}")).collect::<Vec<_>>(),
    })];
    for (name, inputs, picture) in steps {
        let answer = host.step(&inputs);
        if let Some(picture) = picture {
            save(&host, &answer.commands, picture);
        }
        let messages: Vec<_> = answer
            .messages
            .iter()
            .filter(|(_, m)| !matches!(m, ToHost::Redraw))
            .map(|(at, m)| serde_json::json!({ "ms": (at * 100.).round() / 100., "message": format!("{m:?}") }))
            .collect();
        let redraws = answer
            .messages
            .iter()
            .filter(|(_, m)| matches!(m, ToHost::Redraw))
            .count();
        report.push(serde_json::json!({
            "step": name,
            "inputs": inputs.len(),
            "messages": messages,
            "redraw_requests": redraws,
            "last_frame_ms": (answer.frame_ms * 100.).round() / 100.,
            "per_input_ms": (answer.frame_ms / inputs.len() as f64 * 100.).round() / 100.,
        }));
    }
    send(&mut host.to, &ToEngine::Quit);
    let _ = child.wait();
    let text = serde_json::to_string_pretty(&report).unwrap();
    std::fs::write(out.join("steps.json"), &text).unwrap();
    println!("{text}");
}

fn main() {
    let mut out = PathBuf::from("out-backchannel");
    let mut serve_role = false;
    let mut given = std::env::args().skip(1);
    while let Some(name) = given.next() {
        match name.as_str() {
            "--serve" => serve_role = true,
            "--out" => out = PathBuf::from(given.next().expect("a directory")),
            other => panic!("unknown argument {other}"),
        }
    }
    if serve_role {
        serve();
    } else {
        host(out);
    }
}
