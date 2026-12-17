//! An element of an extension's view that a program draws
//! (`horizon:ui/drawing`, `src/drawing.rs`), with the one extension that
//! has such an element, the web page's (`plugins/web`), and the program
//! that draws it, Blitz in a process of its own (`plugins/web/engine`):
//! what is on the page is the picture the program sent, and what its
//! person does to it reaches the program and comes back from it.
//!
//! Both are built before these run: `scripts/extensions.sh build` and
//! `scripts/web-engine.sh build`.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use horizon::workspace::{Opening, Shell};
use horizon_control::contract::EnvelopeBody;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{BlitzImeEvent, BlitzWheelDelta, UiEventData};
use horizon_ui::blitz_traits::shell::{ClipboardError, ShellProvider};
use horizon_ui::testing::{Driven, click_at, find_one, move_to, paint, wheel};
use horizon_workspace::Workspace;
use horizon_workspace::commands::CommandId;
use keyboard_types::{Key, Modifiers, NamedKey};

mod support;
use support::OnTheShell;

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// A red band with nothing in it, a form, a link, and a blue band further
/// down than the pane is high.
const PAGE: &str = r#"<!doctype html><html><head><title>First</title><style>
    body { margin: 0; }
    .band { height: 100px; }
    form, p { margin: 0; height: 40px; }
    input { width: 400px; height: 20px; padding: 0; border: 0; font-size: 16px; }
</style></head><body>
    <div class="band" style="background: #f00"></div>
    <form action="second.html"><input name="q"></form>
    <p><a href="second.html">a link to the second page</a></p>
    <div style="height: 1000px"></div>
    <div class="band" style="background: #00f"></div>
    <div style="height: 2000px"></div>
</body></html>"#;

/// A page a script of its own makes: what it says is the script's.
const SCRIPTED: &str = r#"<!doctype html><title>Not run</title><style>
    body { margin: 0; }
    div { height: 100px; }
</style><body><div></div><script src="script.js"></script>"#;

/// Paints the band, and says as the page's title, after a timer, what it
/// reads of its own server and of `OTHER`, and later that it was pressed.
/// (`document.title` is only read in the engine's scripts.)
const SCRIPT: &str = r#"
    const say = (what) => { document.querySelector("title").textContent = what; };
    const band = document.querySelector("div");
    band.style.background = "red";
    band.addEventListener("click", () => say("Pressed"));
    const read = (url) => fetch(url).then((read) => read.text(), () => "refused");
    setTimeout(async () => {
        say(`${await read("word")}, ${await read("OTHER/word")}`);
    }, 10);
"#;

/// A page that is another color, and says so as its title, every 10 ms.
const TICKING: &str = r#"<!doctype html><title>0</title><style>
    body { margin: 0; }
    div { height: 100px; }
</style><body><div></div><script>
    let ticks = 0;
    setInterval(() => {
        ticks += 1;
        document.querySelector("title").textContent = `${ticks}`;
        document.querySelector("div").style.background = ticks % 2 ? "red" : "blue";
    }, 10);
</script>"#;

/// Asks for a script that comes once the page's link has been followed to
/// where there is no page.
const SLOW: &str = r#"<!doctype html><title>Waiting</title><style>
    body, p { margin: 0; }
</style><p><a href="missing.html">a link to no page</a></p>
<script src="slow.js"></script>"#;

/// Leads to a page that comes once one that is not there has been asked for.
const LEAVING: &str = r#"<!doctype html><title>Leaving</title><style>
    body, p { margin: 0; }
</style><p><a href="late.html">a link to a page that comes late</a></p>"#;

/// Names a script that never comes, before one of its own.
const WITHOUT_A_SCRIPT: &str = r#"<!doctype html><title>Waiting</title>
<script async src="never"></script>
<script>document.querySelector("title").textContent = "Run";</script>"#;

/// Reads what never comes.
const WITHOUT_A_READING: &str = r#"<!doctype html><title>Waiting</title><script>
    const say = (what) => { document.querySelector("title").textContent = what; };
    fetch("never").then(() => say("read"), () => say("refused"));
</script>"#;

/// "日本" as its title, and "語" from its script, in Shift_JIS.
const SHIFT_JIS: &[u8] = b"<!doctype html><!-- <meta charset=euc-jp> -->\
    <meta http-equiv='Content-Type' content='text/html; charset=Shift_JIS'>\
    <title>\x93\xfa\x96\x7b</title><script src='shift_jis.js'></script>";
const SHIFT_JIS_SCRIPT: &[u8] = b"document.querySelector('title').textContent += '\x8c\xea';";

/// A picture, and a link to the page itself.
const PICTURED: &str = r#"<!doctype html><title>Pictured</title><style>
    body, p { margin: 0; }
    img { display: block; width: 100px; height: 100px; }
</style><p><a href="pictured.html?again">again</a></p>
<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==">"#;

/// What the document asks of the window, in place of one.
#[derive(Default)]
struct Asked {
    /// Whether the input method is on, where anything was said of it.
    composes: Mutex<Option<bool>>,
    areas: Mutex<Vec<(f32, f32, f32, f32)>>,
    cursor: Mutex<Option<String>>,
    copied: Mutex<Vec<String>>,
    pastes: Mutex<usize>,
}

impl ShellProvider for Asked {
    fn set_ime_enabled(&self, is_enabled: bool) {
        *self.composes.lock().unwrap() = Some(is_enabled);
    }
    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.areas.lock().unwrap().push((x, y, width, height));
    }
    fn set_cursor(&self, icon: Option<cursor_icon::CursorIcon>) {
        *self.cursor.lock().unwrap() = icon.map(|icon| icon.name().to_string());
    }
    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.copied.lock().unwrap().push(text);
        Ok(())
    }
    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        *self.pastes.lock().unwrap() += 1;
        Ok(())
    }
}

struct Opened {
    app: App,
    shell: Shell,
    asked: Arc<Asked>,
}

impl Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }
}

impl OnTheShell for Opened {
    fn shell(&self) -> &Shell {
        &self.shell
    }
}

fn engine() -> String {
    let engine = support::package_dir().join("plugins/web/engine/target/debug/horizon-web-engine");
    assert!(
        engine.is_file(),
        "no {}: run `scripts/web-engine.sh build` first",
        engine.display()
    );
    engine.to_string_lossy().into_owned()
}

/// A server of the pages for as long as the test's process lives: its
/// address. `other` is the one the script asks besides its own.
fn served(other: &str) -> String {
    let script = SCRIPT.replace("OTHER", other);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let missed = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (script, missed) = (script.clone(), missed.clone());
            std::thread::spawn(move || answer(&stream.unwrap(), &script, &missed));
        }
    });
    format!("http://{address}")
}

/// Answers what `stream` asks for. `missed` is whether a page that is not
/// there has been asked for.
fn answer(mut stream: &TcpStream, script: &str, missed: &AtomicBool) {
    let mut asked = String::new();
    let mut lines = BufReader::new(stream);
    let _ = lines.read_line(&mut asked);
    // (The rest of the request, to its empty line.)
    let mut line = String::new();
    while lines.read_line(&mut line).is_ok_and(|read| read > 2) {
        line.clear();
    }
    let path = asked.split([' ', '?']).nth(1).unwrap_or_default();
    let mut status = "200 OK";
    let (kind, body) = match path {
        "/second.html" => (
            "text/html",
            &b"<!doctype html><title>Second</title><p>the second page"[..],
        ),
        "/scripted.html" => ("text/html", SCRIPTED.as_bytes()),
        "/ticking.html" => ("text/html", TICKING.as_bytes()),
        "/slow.html" => ("text/html", SLOW.as_bytes()),
        "/leaving.html" => ("text/html", LEAVING.as_bytes()),
        "/without_a_script.html" => ("text/html", WITHOUT_A_SCRIPT.as_bytes()),
        "/without_a_reading.html" => ("text/html", WITHOUT_A_READING.as_bytes()),
        "/shift_jis.html" => ("text/html", SHIFT_JIS),
        "/pictured.html" => ("text/html", PICTURED.as_bytes()),
        "/script.js" => ("text/javascript", script.as_bytes()),
        "/shift_jis.js" => ("text/javascript", SHIFT_JIS_SCRIPT),
        "/slow.js" | "/late.html" => {
            while !missed.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            match path {
                "/slow.js" => (
                    "text/javascript",
                    &b"document.querySelector('title').textContent = 'Run';"[..],
                ),
                _ => ("text/html", &b"<!doctype html><title>Late</title>"[..]),
            }
        }
        "/word" => ("text/plain", &b"read"[..]),
        "/never" => loop {
            std::thread::park();
        },
        "/missing.html" | "/sec" => {
            missed.store(true, Ordering::Relaxed);
            status = "404 Not Found";
            ("text/html", &b"no such page"[..])
        }
        _ => ("text/html", PAGE.as_bytes()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len(),
    );
    let _ = stream.write_all(body);
}

/// A shell with a pane of the first page, drawn by `program`, which its
/// person has permitted.
fn open(program: Vec<String>) -> Opened {
    open_at(format!("{}/first.html", served("")), program)
}

/// [`open`], of the page at `url`.
fn open_at(url: String, program: Vec<String>) -> Opened {
    let mut config = horizon_config::RawConfig::default();
    let grant = horizon_config::RawExtensionGrant {
        start: vec![program[0].clone()],
        ..Default::default()
    };
    config.grants.extension.insert("web".to_string(), grant);
    config.extension.insert(
        "web".to_string(),
        toml::Table::from_iter([("program".to_string(), toml::Value::from(program))]),
    );
    let (app, shell, _) = support::open_shell(
        1200,
        800,
        Opening {
            extensions: vec![
                support::package_dir().join("target/wasm32-wasip3/debug/horizon_web_plugin.wasm"),
            ],
            config,
            starter: Some(Arc::new(horizon::process::Starter::default())),
            ..Opening::default()
        },
    );
    let asked = Arc::new(Asked::default());
    (app.document().borrow_mut()).set_shell_provider(asked.clone());
    let opened = Opened { app, shell, asked };
    opened.until("the extensions", || opened.shell.extensions_read());
    let answer = opened.answered(
        "new",
        serde_json::json!({
            "plugin": "web", "arguments": [url], "directory": "/", "activate": true,
        }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened
}

/// [`open`], once the page is drawn.
fn on_the_page() -> Opened {
    let opened = open(vec![engine()]);
    opened.until("the page drawn", || opened.color(20., 20.) == RED);
    opened
}

impl Opened {
    /// The element the program draws.
    fn page(&self) -> NodeId {
        let pane = (self.model(Workspace::cursor_pane_id))
            .and_then(|pane| self.shell.pane_element(pane))
            .expect("the cursor's pane, drawn");
        find_one(&self.app, pane, "page")
    }

    /// A point of the window, from one of the element.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (left, top, ..) = self.bounds(self.page());
        (left + x, top + y)
    }

    /// The color painted at a point of the element.
    fn color(&self, x: f32, y: f32) -> [u8; 3] {
        let (x, y) = self.at(x, y);
        paint(&self.app).at(x as usize, y as usize)
    }

    /// The title of the cursor's pane, which is the page's.
    fn title(&self) -> String {
        self.model(|model| {
            let pane = model.cursor_pane_id().expect("a pane");
            model.pane_plugin(pane).expect("its plugin").title.clone()
        })
    }

    /// What the pane keeps.
    fn kept(&self) -> String {
        self.model(|model| {
            let pane = model.cursor_pane_id().expect("a pane");
            let plugin = model.pane_plugin(pane).expect("its plugin");
            plugin.state.as_str().unwrap_or_default().to_string()
        })
    }

    /// What the extension says beside the address.
    fn says(&self, what: &str) -> bool {
        horizon_ui::testing::text(&self.app).contains(what)
    }

    /// A press in the field of the address, its caret put at the end.
    fn press_the_address(&self) {
        let pane = (self.model(Workspace::cursor_pane_id))
            .and_then(|pane| self.shell.pane_element(pane))
            .expect("the cursor's pane, drawn");
        let (x, y) = self.middle(find_one(&self.app, pane, "address"));
        click_at(&self.app, x, y);
        self.key(Key::Named(NamedKey::End));
    }

    /// A press on the link at the page's top, once it is there.
    fn press_the_link(&self) {
        let (x, y) = self.at(10., 10.);
        self.until("the link", || {
            move_to(&self.app, x, y);
            self.asked.cursor.lock().unwrap().as_deref() == Some("pointer")
        });
        click_at(&self.app, x, y);
    }

    /// A press in the page's field, which has the keys once the input
    /// method is told of it.
    fn press_the_field(&self) -> (f32, f32, f32, f32) {
        let (x, y) = self.at(10., 110.);
        self.asked.areas.lock().unwrap().clear();
        click_at(&self.app, x, y);
        self.until("the place of the text", || {
            !self.asked.areas.lock().unwrap().is_empty()
        });
        self.area()
    }

    /// Where the input method was last told the text is.
    fn area(&self) -> (f32, f32, f32, f32) {
        *self.asked.areas.lock().unwrap().last().expect("an area")
    }
}

#[test]
fn a_wheel_over_the_element_scrolls_what_the_program_draws() {
    let opened = on_the_page();
    opened.until("the page's title", || opened.title() == "First");
    let (x, y) = opened.at(20., 20.);
    wheel(&opened.app, x, y, BlitzWheelDelta::Pixels(0., -1200.));
    opened.until("the band further down", || opened.color(20., 20.) == BLUE);
    // The address, the host's own, is where it was.
    assert_eq!(opened.at(20., 20.), (x, y));
}

/// Keys and an input method's text go to the page's field, the candidates
/// by its caret; and where its form goes is where the pane is.
#[test]
fn what_is_typed_and_composed_goes_into_the_pages_field() {
    let opened = on_the_page();
    let empty = opened.press_the_field();
    let (left, top) = opened.at(0., 100.);
    assert!((left..left + 4.).contains(&empty.0), "{empty:?}");
    assert!((top..top + 40.).contains(&empty.1), "{empty:?}");
    opened.type_text("ab");
    opened.until("the caret after it", || opened.area().0 > empty.0);
    let typed = opened.area();
    let composed = BlitzImeEvent::Preedit("にほん".to_string(), Some((9, 9)));
    opened.app.dispatch(UiEventData::Ime(composed));
    opened.until("the caret after what is composed", || {
        opened.area().0 > typed.0
    });
    let cleared = BlitzImeEvent::Preedit(String::new(), None);
    opened.app.dispatch(UiEventData::Ime(cleared));
    opened.commit("日本");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the second page", || opened.title() == "Second");
    let kept = opened.kept();
    assert!(
        kept.contains("second.html?q=ab%E6%97%A5%E6%9C%AC"),
        "{kept}"
    );
}

/// The input method is on while the focus is in a field of the page, and
/// not over the rest of it, where the keys are the page's.
#[test]
fn the_input_method_is_on_in_the_pages_fields_alone() {
    let opened = on_the_page();
    let on = || *opened.asked.composes.lock().unwrap() == Some(true);
    let press_the_band = || {
        let (x, y) = opened.at(20., 20.);
        click_at(&opened.app, x, y);
    };
    press_the_band();
    opened.settle();
    assert!(!on());
    opened.press_the_field();
    assert!(on());
    press_the_band();
    opened.until("the input method off", || !on());
}

#[test]
fn the_pages_text_is_copied_and_the_clipboards_pasted() {
    let opened = on_the_page();
    opened.press_the_field();
    opened.type_text("ab");
    let control = |key: &str| opened.key_with(Key::Character(key.into()), Modifiers::CONTROL);
    control("a");
    control("c");
    opened.until("the copy", || {
        *opened.asked.copied.lock().unwrap() == ["ab"]
    });
    assert_eq!(*opened.asked.pastes.lock().unwrap(), 0);
    control("v");
    opened.until("the paste asked for", || {
        *opened.asked.pastes.lock().unwrap() == 1
    });
    opened
        .app
        .dispatch(UiEventData::Paste("pasted".to_string()));
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the second page", || opened.title() == "Second");
    assert!(opened.kept().contains("?q=pasted"), "{}", opened.kept());
}

#[test]
fn a_link_has_its_cursor_and_is_followed() {
    let opened = on_the_page();
    let (x, y) = opened.at(20., 150.);
    move_to(&opened.app, x, y);
    // (The pointer is still by then.)
    opened.until("the link's cursor", || {
        opened.asked.cursor.lock().unwrap().as_deref() == Some("pointer")
    });
    click_at(&opened.app, x, y);
    opened.until("the second page", || opened.title() == "Second");
}

/// A page's scripts change it, have their timers and hear what its person
/// does. They read their own server and no other, which might be one only
/// this machine reaches.
#[test]
fn a_pages_scripts_are_run() {
    let page = format!("{}/scripted.html", served(&served("")));
    let opened = open_at(page, vec![engine()]);
    opened.until("the script's color", || opened.color(20., 20.) == RED);
    opened.until("what the script read", || opened.title() == "read, refused");
    let (x, y) = opened.at(20., 20.);
    click_at(&opened.app, x, y);
    opened.until("the script's answer", || opened.title() == "Pressed");
}

/// The address is the typist's while one is typed, whatever the page says
/// of itself meanwhile; and one that led nowhere is there to be corrected.
#[test]
fn an_address_is_typed_over_a_page_that_changes() {
    let server = served("");
    let opened = open_at(format!("{server}/ticking.html"), vec![engine()]);
    let ticks = || opened.title().parse::<usize>().unwrap_or_default();
    opened.until("a tick", || ticks() > 0);
    opened.press_the_address();
    opened.key_with(Key::Character("a".into()), Modifiers::CONTROL);
    opened.type_text(&format!("{server}/se"));
    // (The page says its next titles once its pictures are painted or not.)
    let now = ticks();
    opened.until("another tick", || ticks() > now);
    opened.type_text("c");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("that it is not there", || opened.says("404"));
    let now = ticks();
    opened.until("another tick", || ticks() > now);
    assert!(opened.kept().contains("ticking"), "{}", opened.kept());
    opened.press_the_address();
    opened.type_text("ond.html");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the second page", || opened.title() == "Second");
}

/// Nor is what is typed lost as the page a link led to comes meanwhile.
#[test]
fn an_address_is_typed_over_a_page_that_leaves() {
    let server = served("");
    let opened = open_at(format!("{server}/leaving.html"), vec![engine()]);
    opened.press_the_link();
    opened.until("the other page on its way", || opened.says("loading"));
    opened.press_the_address();
    opened.key_with(Key::Character("a".into()), Modifiers::CONTROL);
    opened.type_text(&format!("{server}/sec"));
    let mut asking = TcpStream::connect(server.trim_start_matches("http://")).unwrap();
    asking
        .write_all(b"GET /missing.html HTTP/1.1\r\n\r\n")
        .unwrap();
    opened.until("the other page", || opened.title() == "Late");
    opened.type_text("ond.html");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the second page", || opened.title() == "Second");
}

/// A page whose link led nowhere goes on: the scripts it was still waiting
/// for are run as they come.
#[test]
fn a_page_that_is_not_left_after_all_has_its_scripts_run() {
    let opened = open_at(format!("{}/slow.html", served("")), vec![engine()]);
    opened.until("the page", || opened.title() == "Waiting");
    opened.press_the_link();
    opened.until("its script run", || opened.title() == "Run");
    opened.until("that the link led nowhere", || opened.says("404"));
}

/// What never comes is done without: a script the page names, and what one
/// reads, which the page stands still for.
#[test]
fn a_script_that_never_comes_is_done_without() {
    let page = format!("{}/without_a_script.html", served(""));
    let opened = open_at(page, vec![engine()]);
    opened.until("the page", || opened.title() == "Waiting");
    opened.until("its other script run", || opened.title() == "Run");
}

#[test]
fn a_reading_that_never_comes_is_given_up() {
    let page = format!("{}/without_a_reading.html", served(""));
    let opened = open_at(page, vec![engine()]);
    opened.until("the reading given up", || opened.title() == "refused");
}

#[test]
fn a_page_is_read_in_the_encoding_it_declares() {
    let page = format!("{}/shift_jis.html", served(""));
    let opened = open_at(page, vec![engine()]);
    opened.until("its title", || opened.title() == "日本語");
}

/// Left in the middle of a composition, the page's field has the keys when
/// it is come back to, and nothing of what was composed.
#[test]
fn a_composition_ends_as_the_field_is_left() {
    let opened = on_the_page();
    opened.press_the_field();
    let composed = BlitzImeEvent::Preedit("にほん".to_string(), Some((9, 9)));
    opened.app.dispatch(UiEventData::Ime(composed));
    opened.settle();
    opened.press_the_address();
    opened.press_the_field();
    opened.type_text("ab");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the second page", || opened.title() == "Second");
    assert!(opened.kept().contains("?q=ab\""), "{}", opened.kept());
}

/// A file of the machine's is shown as a page and is for such a page's
/// use; a page from elsewhere neither uses one nor leads to one.
#[test]
fn a_file_is_for_a_page_that_is_one() {
    let directory = std::env::temp_dir().join(format!("hzb-web-files-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let place = format!("file://{}", directory.display());
    let page = format!(
        r#"<!doctype html><title>Local</title><style>
            body {{ margin: 0; }}
            .band {{ height: 100px; background: blue; }}
            a {{ display: block; height: 100px; }}
        </style><link rel="stylesheet" href="{place}/red.css">
        <div class="band"></div><a href="{place}/page.html">the file</a>"#
    );
    std::fs::write(directory.join("red.css"), ".band { background: red; }").unwrap();
    std::fs::write(directory.join("page.html"), &page).unwrap();
    let opened = open_at(format!("{place}/page.html"), vec![engine()]);
    opened.until("the file's color", || opened.color(20., 20.) == RED);
    drop(opened);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let page = page.replace("Local", "Remote");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(&stream).lines();
            while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len(),
            );
        }
    });
    let opened = open_at(format!("http://{address}/"), vec![engine()]);
    opened.until("the page's own color", || opened.color(20., 20.) == BLUE);
    let (x, y) = opened.at(10., 110.);
    click_at(&opened.app, x, y);
    opened.until("that it may not", || opened.says("may not open file:"));
    assert_eq!(opened.title(), "Remote");
    assert_eq!(opened.color(20., 20.), BLUE);
    let _ = std::fs::remove_dir_all(directory);
}

/// The images of a page that is left are let go of.
#[test]
fn a_pages_images_are_let_go_of_with_it() {
    use horizon_drawing::FromProgram;
    let kept = std::env::temp_dir().join(format!("hzb-web-images-{}", std::process::id()));
    let opened = open_at(
        format!("{}/pictured.html", served("")),
        keeping_its_output(&kept),
    );
    let images = || {
        let bytes = std::fs::read(&kept).unwrap_or_default();
        let mut from = &bytes[..];
        let mut images = String::new();
        while let Ok(Some(message)) = horizon_drawing::read::<FromProgram>(&mut from) {
            match message {
                FromProgram::Image { .. } => images.push('+'),
                FromProgram::ForgetImages => images.push('-'),
                _ => {}
            }
        }
        images
    };
    opened.until("its image", || {
        paint(&opened.app);
        images() == "+"
    });
    let (x, y) = opened.at(5., 5.);
    click_at(&opened.app, x, y);
    opened.until("another page's", || {
        paint(&opened.app);
        images() == "+-+"
    });
    drop(opened);
    let _ = std::fs::remove_file(kept);
}

/// The engine, its output copied to the file `kept`.
fn keeping_its_output(kept: &std::path::Path) -> Vec<String> {
    let (engine, kept) = (engine(), kept.to_string_lossy());
    ["sh", "-c", r#""$0" | tee "$1""#, &engine, &kept]
        .map(str::to_string)
        .to_vec()
}

/// What the engine has written so far to `kept`, a copy of its output: how
/// many pictures, and how many ticks the page says it has had.
fn written(kept: &std::path::Path) -> (usize, usize) {
    use horizon_drawing::FromProgram;
    let (mut pictures, mut ticks) = (0, 0);
    let bytes = std::fs::read(kept).unwrap_or_default();
    let mut from = &bytes[..];
    // (It may end in the middle of a message.)
    while let Ok(Some(message)) = horizon_drawing::read::<FromProgram>(&mut from) {
        match message {
            FromProgram::Picture { .. } => pictures += 1,
            FromProgram::Told(words) => {
                let words: serde_json::Value = serde_json::from_str(&words).unwrap();
                let title = words["title"].as_str().unwrap_or_default();
                ticks = title.parse().unwrap_or(ticks);
            }
            _ => {}
        }
    }
    (pictures, ticks)
}

/// The program sends a picture once the last one has been painted, however
/// often its page changes meanwhile, and none that would be painted where
/// nobody sees it: in a tab that is not shown.
#[test]
fn a_picture_waits_for_the_last_to_be_painted() {
    let kept = std::env::temp_dir().join(format!("hzb-web-written-{}", std::process::id()));
    let page = format!("{}/ticking.html", served(""));
    let opened = open_at(page, keeping_its_output(&kept));
    let pictures = || written(&kept).0;
    let ten_ticks_on = || {
        let now = written(&kept).1;
        opened.until("ten ticks more", || written(&kept).1 >= now + 10);
    };
    // Nothing is painted yet, so the first is all there is.
    ten_ticks_on();
    assert_eq!(pictures(), 1);
    paint(&opened.app);
    opened.until("the next picture", || pictures() == 2);
    ten_ticks_on();
    assert_eq!(pictures(), 2);

    let show_tab = |index: usize| {
        let root = opened.app.document().borrow().root_element().id;
        let label = horizon_ui::testing::find(&opened.app, root, "tab-label")[index];
        let (x, y) = opened.middle(label);
        click_at(&opened.app, x, y);
        opened.settle();
    };
    show_tab(0);
    paint(&opened.app);
    ten_ticks_on();
    assert_eq!(pictures(), 2);
    show_tab(1);
    paint(&opened.app);
    opened.until("the next picture, shown again", || pictures() == 3);
    drop(opened);
    let _ = std::fs::remove_file(kept);
}

/// The shell's own chords are the shell's, also while the keys go to the
/// element.
#[test]
fn a_chord_of_the_shells_is_not_the_programs() {
    let opened = on_the_page();
    opened.press_the_field();
    opened.chord();
    assert!(opened.model(Workspace::is_workspace_mode_active));
}

#[test]
fn the_program_ends_with_its_pane() {
    let ended = std::env::temp_dir().join(format!("hzb-web-ended-{}", std::process::id()));
    let script = r#""$0"; : > "$1""#.to_string();
    let program = vec![
        "sh".to_string(),
        "-c".to_string(),
        script,
        engine(),
        ended.to_string_lossy().into_owned(),
    ];
    let opened = open(program);
    opened.until("the page drawn", || opened.color(20., 20.) == RED);
    assert!(!ended.exists());
    opened.shell.execute(CommandId::CloseActiveTab);
    opened.until("the program's end", || ended.exists());
    let _ = std::fs::remove_file(ended);
}

/// A program that ends, or writes what is no message, leaves the shell as
/// it was; the extension says it has ended.
#[test]
fn a_program_that_says_no_message_is_said_to_have_ended() {
    for script in ["exit 1", "printf '\\377\\377\\377\\377more'; sleep 60"] {
        let program = ["sh", "-c", script].map(str::to_string).to_vec();
        let opened = open(program);
        opened.until("its end", || {
            horizon_ui::testing::text(&opened.app).contains("has ended")
        });
    }
}

/// How long a wheel over a real page takes to come back as a picture, and
/// to be painted, at 1x and 2x; and what is shown, as a PPM file. Not a
/// check: run by hand, with the page's URL in `HORIZON_WEB_URL` and a
/// directory for the files in `HORIZON_WEB_OUT`.
#[test]
#[ignore = "times a page of the network's"]
fn a_wheel_over_a_real_page_timed() {
    use std::time::Instant;

    /// Told of as the program's picture is in.
    struct Woken(std::thread::Thread, Mutex<Option<Instant>>);
    impl std::task::Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.1.lock().unwrap().get_or_insert_with(Instant::now);
            self.0.unpark();
        }
    }

    let url = std::env::var("HORIZON_WEB_URL").expect("HORIZON_WEB_URL");
    let out = PathBuf::from(std::env::var("HORIZON_WEB_OUT").expect("HORIZON_WEB_OUT"));
    let engine = std::env::var("HORIZON_WEB_ENGINE").unwrap_or_else(|_| engine());
    let opened = open_at(url, vec![engine]);
    let woken = Arc::new(Woken(std::thread::current(), Mutex::default()));
    opened.shell.set_waker(woken.clone().into());
    // Until nothing has come for two seconds, or ten have gone: a page may
    // move by itself.
    let calm = || {
        let (began, mut since) = (Instant::now(), Instant::now());
        while since.elapsed() < Duration::from_secs(2) && began.elapsed() < Duration::from_secs(10)
        {
            opened.settle();
            if woken.1.lock().unwrap().take().is_some() {
                since = Instant::now();
                // (The next picture waits for it.)
                paint(&opened.app);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    opened.until("the page's title", || !opened.title().contains("://"));
    for scale in [1u32, 2] {
        {
            use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};
            let document = opened.app.document();
            let viewport =
                Viewport::new(1200 * scale, 800 * scale, scale as f32, ColorScheme::Light);
            document.borrow_mut().set_viewport(viewport);
        }
        calm();
        paint(&opened.app).write_ppm(out.join(format!("page-{scale}x.ppm")));
        // (Over the diff: the list of files beside it scrolls by itself.)
        let (x, y) = opened.at(800., 300.);
        move_to(&opened.app, x, y);
        calm();
        let (mut back, mut laid_out, mut painted) = (Vec::new(), Vec::new(), Vec::new());
        // Down and up again, ten turns each: what is further down a page
        // may move by itself, and its pictures would be taken for the
        // wheel's.
        for turn in 0..60 {
            let by = if turn / 10 % 2 == 0 { -80. } else { 80. };
            woken.1.lock().unwrap().take();
            let turned = Instant::now();
            opened.app.dispatch(UiEventData::Wheel(wheel_at(x, y, by)));
            let came = loop {
                if let Some(came) = *woken.1.lock().unwrap() {
                    break came;
                }
                assert!(turned.elapsed() < Duration::from_secs(5), "no picture");
                std::thread::park_timeout(Duration::from_millis(50));
            };
            back.push(came - turned);
            let settling = Instant::now();
            opened.settle();
            laid_out.push(settling.elapsed());
            let painting = Instant::now();
            let picture = paint(&opened.app);
            painted.push(painting.elapsed());
            std::hint::black_box(&picture.pixels);
            std::thread::sleep(Duration::from_millis(20));
        }
        for (what, mut took) in [
            ("the picture back", back),
            ("the shell laid out", laid_out),
            ("the window painted on the CPU", painted),
        ] {
            took.sort();
            let at = |part: f64| took[(took.len() as f64 * part) as usize].as_secs_f64() * 1e3;
            println!(
                "{scale}x {what}: median {:.2} ms, p90 {:.2} ms",
                at(0.5),
                at(0.9)
            );
        }
    }
}

fn wheel_at(x: f32, y: f32, by: f64) -> horizon_ui::blitz_traits::events::BlitzWheelEvent {
    use horizon_ui::blitz_traits::events::{BlitzWheelEvent, PointerCoords};
    BlitzWheelEvent {
        delta: BlitzWheelDelta::Pixels(0., by),
        phase: Default::default(),
        source: Default::default(),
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
    }
}
