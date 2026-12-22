//! Extensions in the shell: a pane of one, its state kept and its
//! commands carried out (the Markdown view, `plugins/markdown`); the
//! extensions read, read again and used from a file for now; a view put
//! over the workspace, a job, an interface one provides another and the
//! sessions one hosts (the fixtures, `plugins/fixture` and
//! `plugins/fixture-provider`); and the agent's extension over the real
//! agent.
//!
//! The components are built before these run (`scripts/gate.sh`):
//! `scripts/extensions.sh build`, and the agent's program with
//! `scripts/agent.sh build`.

use horizon_ui::testing::Driven;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use horizon::workspace::{Opening, Placement, Shell};
use horizon_control::contract::{EnvelopeBody, Invoke, Query};
use horizon_control::host::executor::ControlRequest;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::testing::click_at;
use horizon_workspace::commands::CommandId;
use horizon_workspace::{PaneId, PluginPane, SessionId, SessionKind, Workspace};
use keyboard_types::{Key, Modifiers, NamedKey};

mod support;
use support::OnTheShell;

/// The component of the extension built from `plugins/<name>`, where
/// cargo builds it.
fn built(name: &str) -> PathBuf {
    support::extension(name)
}

/// The Markdown view's component.
fn component() -> PathBuf {
    built("markdown")
}

/// The fixture extension's component.
fn fixture() -> PathBuf {
    built("fixture")
}

/// The extension that provides an interface to the fixture.
fn fixture_provider() -> PathBuf {
    built("fixture_provider")
}

/// The extensions the shell comes with, found as an executable in
/// `target/debug` finds them.
fn own() -> Vec<PathBuf> {
    horizon::extension::own_in(&support::package_dir().join("target/debug"))
}

/// A directory of the test's own, there and empty.
fn directory() -> tempfile::TempDir {
    support::scratch()
}

/// A shell with the Markdown view, the one extension of its own most of
/// these use: a test reads only the extensions it uses, as each one read
/// takes a while.
fn open() -> Opened {
    open_with(Opening {
        extensions: vec![component()],
        ..Opening::default()
    })
}

/// A shell over `opening`, with the extensions it names and no other,
/// once they are read.
fn open_with(opening: Opening) -> Opened {
    let opened = open_alone(opening);
    // (They are read once the shell is drawn.)
    opened.until("the extensions", || opened.shell.extensions_read());
    opened
}

/// A shell over `opening` alone: none of the extensions it comes with
/// but those `opening` names, and not waited for.
fn open_alone(opening: Opening) -> Opened {
    let (app, shell, _) = support::open_shell(1200, 800, opening);
    Opened {
        app,
        shell,
        _scratch: Vec::new(),
    }
}

/// A copy of the extension in `directory`, for a test to change: its
/// component, which is the whole of it.
fn package(directory: &Path) -> PathBuf {
    let package = directory.join("markdown.wasm");
    std::fs::copy(component(), &package).unwrap();
    package
}

/// `component` with its manifest's title changed: a build of an
/// extension that is not the last one, with only its own file to tell
/// them apart by. The title is of the same length, so the component is
/// the same but for those bytes.
fn retitled(component: &Path) -> Vec<u8> {
    let (from, to) = (
        &b"\"title\":\"Markdown\""[..],
        &b"\"title\":\"Notebook\""[..],
    );
    let mut bytes = std::fs::read(component).unwrap();
    // (Wherever the bytes are: the build keeps them in more than one
    // place.)
    let found: Vec<usize> = (bytes.windows(from.len()).enumerate())
        .filter_map(|(at, window)| (window == from).then_some(at))
        .collect();
    assert!(!found.is_empty(), "the manifest's title");
    for at in found {
        bytes[at..at + to.len()].copy_from_slice(to);
    }
    bytes
}

struct Opened {
    app: App,
    shell: Shell,
    /// The test's own directories, dropped after the app and the shell.
    _scratch: Vec<tempfile::TempDir>,
}

impl horizon_ui::testing::Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }
}

impl support::OnTheShell for Opened {
    fn shell(&self) -> &Shell {
        &self.shell
    }
}
impl Opened {
    /// The elements of a class in the cursor's pane, the extension's, in
    /// document order.
    fn all(&self, class: &str) -> Vec<NodeId> {
        let pane = (self.model(Workspace::cursor_pane_id))
            .and_then(|pane| self.shell.pane_element(pane))
            .expect("the cursor's pane, drawn");
        horizon_ui::testing::find(&self.app, pane, class)
    }

    fn text(&self) -> String {
        horizon_ui::testing::text(&self.app)
    }

    /// Asks the shell as the command line does, and lets what that
    /// changed take effect.
    fn ask(&self, command: &str, args: serde_json::Value) -> EnvelopeBody {
        let answer = self.shell.control(&ControlRequest::Invoke(Invoke {
            command: command.to_string(),
            args,
        }));
        self.settle();
        answer
    }

    /// `horizon new fixture.named <view>`: a pane of one of the fixture's
    /// views, with the keys.
    /// Permits what the question over the workspace asks, with its key.
    fn permit(&self) {
        use horizon_ui::blitz_traits::events::{BlitzKeyEvent, KeyState, UiEventData};
        self.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
            key: Key::Character("y".into()),
            code: keyboard_types::Code::KeyY,
            modifiers: Modifiers::default(),
            location: keyboard_types::Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: Some("y".into()),
        }));
        self.app.resolve();
        self.until("the question left", || self.shell.modal().is_none());
    }

    fn new_fixture(&self, view: &str) {
        let answer = self.ask(
            "new",
            serde_json::json!({
                "plugin": "fixture.named", "arguments": [view], "directory": "/", "activate": true,
            }),
        );
        std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    }

    /// A pane of the Markdown view on `file`, in a new tab, as one kept
    /// from the last run is made.
    fn markdown_pane(&self, file: &Path) {
        let state = format!("{{path: some({:?})}}", file.to_string_lossy());
        self.shell.create_plugin(
            PluginPane {
                name: "markdown".to_string(),
                title: "Markdown".to_string(),
                state: serde_json::Value::String(state),
            },
            Placement::NewTab,
        );
    }

    /// Chooses the Markdown view from the view chooser and `file` from the
    /// finder, and waits for its pane to show `said`.
    fn choose_markdown(&self, file: &str, said: &str) {
        self.shell.execute(CommandId::NewTab);
        self.settle();
        self.type_text("markdown");
        self.key(Key::Named(NamedKey::Enter));
        self.until("the files listed", || self.text().contains("2/2"));
        self.type_text(file);
        self.until("the file found", || self.text().contains("1/2"));
        self.key(Key::Named(NamedKey::Enter));
        self.until("the finder gone", || self.shell.modal().is_none());
        self.until("the pane on the file", || self.text().contains(said));
    }

    /// Whether the view chooser lists a view titled `title`: it lists
    /// what is loaded when it is opened.
    fn in_chooser(&self, title: &str) -> bool {
        self.shell.execute(CommandId::NewTab);
        self.settle();
        let listed = self.text().contains(title);
        self.key(Key::Named(NamedKey::Escape));
        listed
    }

    /// A session `extension` hosts, kept by the workspace as one kept from
    /// the last run is.
    fn hosted(&self, extension: &'static str, session: SessionId) {
        (self.shell.set_model)
            .update(|model| model.register_detached_session(SessionKind::Hosted("agent"), session));
        self.shell.keep_hosted(extension, session);
    }

    /// What the session list shows of `session`.
    fn summary(&self, session: SessionId) -> Option<horizon_workspace::types::SessionSummary> {
        self.model(|model| {
            (model.session_summaries().into_iter()).find(|summary| summary.id == session)
        })
    }

    /// The extensions loaded, as `horizon extension list` is told them:
    /// each one's name with where it is from and its file.
    fn extensions(&self) -> Vec<(String, String, PathBuf)> {
        let answer = self.shell.control(&ControlRequest::Query(Query {
            what: "extensions".to_string(),
        }));
        listed(&answer)
    }

    /// `horizon new markdown <file>`, from `directory`.
    fn new_markdown(&self, directory: &Path, file: &str) -> EnvelopeBody {
        self.ask(
            "new",
            serde_json::json!({
                "plugin": "markdown",
                "arguments": [file],
                "directory": directory.to_string_lossy(),
                "activate": true,
            }),
        )
    }

    /// What the cursor's pane keeps: its title and its state.
    fn kept(&self) -> (String, String) {
        self.kept_of(self.model(Workspace::cursor_pane_id).expect("a pane"))
    }

    /// What `pane` keeps: its title and its state.
    fn kept_of(&self, pane: PaneId) -> (String, String) {
        self.model(|model| {
            let plugin = model.pane_plugin(pane).expect("the pane's plugin");
            (
                plugin.title.clone(),
                plugin.state.as_str().unwrap_or_default().to_string(),
            )
        })
    }
}

/// Two pages in a directory of the test's own: `index.md`, with a link to
/// the other and one to a file that is not Markdown, and `a.md`.
fn pages() -> tempfile::TempDir {
    let directory = directory();
    std::fs::write(
        directory.path().join("index.md"),
        "---\ntitle: Index\nwritten: 2026-11-08\n---\n\nSee [a](a.md), [code](src/lib.rs).\n",
    )
    .unwrap();
    std::fs::write(
        directory.path().join("a.md"),
        "---\ntitle: Page A\n---\nbody\n",
    )
    .unwrap();
    directory
}

/// The shell with a pane of the Markdown view on [`pages`]' `index.md`,
/// asked for from the command line, with the keys: the shell, the pane
/// and the pages' directory.
fn on_the_index() -> (Opened, PaneId, PathBuf) {
    let directory = pages();
    let path = directory.path().to_path_buf();
    let mut opened = open();
    let answer = opened.new_markdown(&path, "index.md");
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the index", || opened.text().contains("written 2026-11-08"));
    opened.until("the title", || opened.kept().0 == "index.md");
    let pane = opened.model(Workspace::cursor_pane_id).expect("the pane");
    opened._scratch.push(directory);
    (opened, pane, path)
}

impl Opened {
    /// A press on the link at `index` of the cursor's pane, once the page
    /// has its links laid out.
    fn follow(&self, index: usize) {
        self.until("the links", || {
            self.all("link")
                .get(index)
                .is_some_and(|link| self.middle(*link) != (0., 0.))
        });
        let (x, y) = self.middle(self.all("link")[index]);
        click_at(&self.app, x, y);
    }
}

/// An extension the configuration names is shown in a pane made on what
/// the pane kept, the extension's own type as text, and titles the pane
/// for its file.
#[test]
fn an_extension_the_configuration_names_is_shown_in_a_pane_titled_for_its_file() {
    let directory = pages();
    let package = package(directory.path());
    let opened = open_alone(Opening {
        config: horizon_config::RawConfig {
            extensions: vec![package.to_string_lossy().into_owned()],
            ..horizon_config::RawConfig::default()
        },
        ..Opening::default()
    });
    opened.markdown_pane(&directory.path().join("index.md"));
    opened.until("the file", || opened.text().contains("written 2026-11-08"));
    opened.until("the title", || opened.kept().0 == "index.md");
}

/// A link to a Markdown file opens it in place, and the pane keeps the
/// extension's state as it follows: its file, and its title.
#[test]
fn a_link_followed_moves_the_state_the_pane_keeps() {
    let (opened, _, _) = on_the_index();
    opened.follow(0);
    opened.until("the page", || opened.text().contains("Page A"));
    opened.until("the state", || opened.kept().1.contains("a.md"));
    assert_eq!(opened.kept().0, "a.md");
}

/// A link that is not to a Markdown file stays put, with a notice of the
/// file, which is gone once a link is followed.
#[test]
fn a_link_to_a_file_that_is_not_markdown_stays_with_a_notice() {
    let (opened, _, _) = on_the_index();
    opened.follow(1);
    opened.until("the notice", || {
        opened.text().contains("Not a Markdown file: src/lib.rs")
    });
    assert!(opened.kept().1.contains("index.md"));
    opened.follow(0);
    opened.until("the page", || opened.text().contains("Page A"));
    assert!(!opened.text().contains("Not a Markdown file"));
}

#[test]
fn the_back_key_goes_back_to_the_file_before() {
    let (opened, _, _) = on_the_index();
    opened.follow(0);
    opened.until("the page", || opened.kept().1.contains("a.md"));
    opened.key(Key::Named(NamedKey::Backspace));
    opened.until("the index again", || {
        opened.text().contains("written 2026-11-08")
    });
    opened.until("the state again", || opened.kept().1.contains("index.md"));
}

/// The extension's command, by the name its manifest gives, carried out
/// on the cursor's pane: `back` goes back as the key does.
#[test]
fn the_extensions_command_by_its_name_goes_back_as_the_key_does() {
    let (opened, _, _) = on_the_index();
    opened.follow(0);
    opened.until("the page", || opened.kept().1.contains("a.md"));
    assert!(opened.shell.execute_plugin("back"));
    opened.until("back by the command", || {
        opened.kept().1.contains("index.md")
    });
    // (The title is read from the page after a layout.)
    opened.until("the title back", || opened.kept().0 == "index.md");
}

/// The file changed on disk: the host's watch wakes the extension's task,
/// and the pane reads it again.
#[test]
fn a_file_changed_on_disk_is_read_again() {
    let (opened, _, directory) = on_the_index();
    std::fs::write(directory.join("index.md"), "# Uno\n").unwrap();
    opened.until("the file read again", || opened.text().contains("Uno"));
}

/// A file that went away is said in the pane, and one written in its
/// place is shown, in the same pane.
#[test]
fn a_file_gone_is_said_and_one_written_in_its_place_is_shown() {
    let (opened, _, directory) = on_the_index();
    let tabs = opened.model(Workspace::tab_count);
    std::fs::remove_file(directory.join("index.md")).unwrap();
    opened.until("the file gone", || opened.text().contains("index.md: "));
    std::fs::write(directory.join("index.md"), "---\ntitle: Now\n---\n").unwrap();
    opened.until("the file back", || opened.text().contains("Now"));
    assert_eq!(opened.model(Workspace::tab_count), tabs);
}

/// A new pane of the extension: the new tab button opens the view
/// chooser, and typing finds the file under the shell's working directory.
#[test]
fn a_pane_is_made_on_a_file_found_by_typing_once_the_view_is_chosen() {
    let directory = pages();
    let opened = open();
    std::env::set_current_dir(directory.path()).unwrap();
    let root = opened.app.document().borrow().root_element().id;
    let button = horizon_ui::testing::find_one(&opened.app, root, "new-tab");
    let (x, y) = opened.middle(button);
    click_at(&opened.app, x, y);
    opened.settle();
    opened.type_text("markdown");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the files listed", || opened.text().contains("2/2"));
    opened.type_text("a.m");
    opened.until("the file found", || opened.text().contains("1/2"));
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the pane on the file", || opened.text().contains("Page A"));
    let (_, state) = opened.kept();
    assert!(state.contains("a.md"), "{state}");
}

/// The command line makes a pane of the extension on a file named from
/// where the caller is, in a new tab, and carries out the extension's
/// command on it by its name.
#[test]
fn the_command_line_makes_a_pane_on_a_file_and_carries_out_its_command() {
    let directory = pages();
    let opened = open();
    let tabs = opened.model(Workspace::tab_count);
    let answer = opened.new_markdown(directory.path(), "index.md");
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the index", || opened.text().contains("written 2026-11-08"));
    assert_eq!(opened.model(Workspace::tab_count), tabs + 1);
    opened.follow(0);
    opened.until("the page", || opened.kept().1.contains("a.md"));
    let answer = opened.ask("plugin-command", serde_json::json!({ "name": "back" }));
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("back on the index", || opened.kept().1.contains("index.md"));
}

/// Asked for a file a pane shows already, that pane is the one.
#[test]
fn a_file_a_pane_shows_already_is_that_panes() {
    let (opened, pane, directory) = on_the_index();
    let tabs = opened.model(Workspace::tab_count);
    let answer = opened.new_markdown(&directory, "index.md");
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    assert_eq!(opened.model(Workspace::tab_count), tabs);
    assert_eq!(opened.model(Workspace::cursor_pane_id), Some(pane));
}

/// A view chosen that a pane shows already is that pane: it is revealed
/// with the keys, and no pane is made.
#[test]
fn a_view_chosen_that_a_pane_shows_already_is_that_panes() {
    let directory = pages();
    let opened = open();
    std::env::set_current_dir(directory.path()).unwrap();
    opened.choose_markdown("a.m", "Page A");
    let pane = opened.model(Workspace::cursor_pane_id).expect("the pane");
    let element = opened.shell.pane_element(pane);
    assert!(element.is_some(), "the pane's view");
    opened.choose_markdown("index", "written 2026-11-08");
    let panes = opened.model(|model| model.all_pane_ids().len());
    assert_ne!(opened.model(Workspace::cursor_pane_id), Some(pane));
    opened.choose_markdown("a.m", "Page A");
    opened.until("the pane in front", || {
        opened.model(Workspace::cursor_pane_id) == Some(pane)
    });
    assert_eq!(opened.model(|model| model.all_pane_ids().len()), panes);
    assert!(opened.text().contains("Page A"), "{}", opened.text());
    assert_eq!(
        opened.shell.pane_element(pane),
        element,
        "the pane's view is the one it had"
    );
}

/// A view chosen on a state no pane shows is a new pane.
#[test]
fn a_view_chosen_on_another_state_is_a_new_pane() {
    let directory = pages();
    let opened = open();
    std::env::set_current_dir(directory.path()).unwrap();
    opened.choose_markdown("a.m", "Page A");
    let pane = opened.model(Workspace::cursor_pane_id).expect("the pane");
    let panes = opened.model(|model| model.all_pane_ids().len());
    opened.choose_markdown("index", "written 2026-11-08");
    opened.until("the new pane", || {
        opened.model(Workspace::cursor_pane_id) != Some(pane)
            && opened.text().contains("written 2026-11-08")
    });
    assert_eq!(opened.model(|model| model.all_pane_ids().len()), panes + 1);
}

/// What the command line names and is not there is refused: a file, the
/// file itself, a command, a plugin.
#[test]
fn what_the_command_line_names_that_is_not_there_is_refused() {
    let directory = pages();
    let opened = open();
    let new = |arguments: serde_json::Value| {
        serde_json::json!({
            "plugin": "markdown",
            "arguments": arguments,
            "directory": directory.path().to_string_lossy(),
            "activate": true,
        })
    };
    let refused = [
        opened.ask("new", new(serde_json::json!(["missing.md"]))),
        opened.ask("new", new(serde_json::json!([]))),
        opened.ask("plugin-command", serde_json::json!({ "name": "no-such" })),
        opened.ask(
            "new",
            serde_json::json!({ "plugin": "no-such", "directory": "/", "activate": false }),
        ),
    ];
    for answer in refused {
        std::assert_matches!(answer, EnvelopeBody::Error { .. }, "{answer:?}");
    }
}

/// An extension being written, shown in a preview pane from its package's
/// directory: the pane's alone, made on what the pane was given, and read
/// again when its component is built again.
#[test]
fn an_extension_s_package_is_previewed_and_read_again_when_built() {
    let (opened, markdown, directory) = on_the_index();
    let package = package(&directory);
    let answer = opened.ask(
        "new",
        serde_json::json!({
            "plugin": "preview",
            "arguments": [package.to_string_lossy(), "index.md"],
            "directory": directory.to_string_lossy(),
            "activate": true,
        }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    // A pane of its own, beside the extension's own view of the file.
    assert_ne!(opened.model(Workspace::cursor_pane_id), Some(markdown));
    // (What the preview pane itself says, whatever the other panes do.)
    let shows = |text: &str| {
        let panes = opened.all("preview");
        let document = opened.app.document();
        let document = document.borrow();
        (panes.iter())
            .filter_map(|pane| document.get_node(*pane))
            .any(|pane| pane.text_content().contains(text))
    };
    opened.until("the package shown", || shows("written 2026-11-08"));
    opened.follow(0);
    opened.until("the link followed in the preview", || shows("Page A"));
    std::fs::copy(component(), &package).unwrap();
    opened.until("the package read again", || shows("written 2026-11-08"));
}

/// What is saved of a pane of the extension: its name and its state.
#[test]
fn what_is_saved_of_a_pane_is_the_extensions_name_and_its_state() {
    let (opened, _, _) = on_the_index();
    let saved = opened.model(|model| model.to_persisted_json().unwrap());
    assert!(saved.contains("markdown"), "{saved}");
    assert!(saved.contains("index.md"), "{saved}");
}

#[test]
fn a_package_the_configuration_names_is_read_on_reload_and_again_when_built() {
    let directory = directory();
    std::fs::write(directory.path().join("first.md"), "# One\n").unwrap();
    let package = package(directory.path());

    // The shell starts with no extension; the configuration read again
    // names the package.
    let named = package.to_string_lossy().into_owned();
    let opened = open_alone(Opening {
        reload: Some(Box::new(move || {
            Ok(horizon_config::RawConfig {
                extensions: vec![named.clone()],
                ..horizon_config::RawConfig::default()
            })
        })),
        ..Opening::default()
    });
    let new = || opened.new_markdown(directory.path(), "first.md");
    std::assert_matches!(new(), EnvelopeBody::Error { .. });
    opened.shell.execute(CommandId::ReloadConfig);
    opened.until("the extension loaded", || {
        matches!(new(), EnvelopeBody::Ok { .. })
    });
    opened.until("the file", || opened.text().contains("One"));
    let pane = opened
        .model(|model| model.cursor_pane_id())
        .expect("the pane");
    let title = |opened: &Opened| {
        opened.model(|model| model.pane_plugin(pane).expect("the plugin").title.clone())
    };
    opened.until("the title", || title(&opened) == "first.md");

    // The package built again: the extension is read again by itself, and
    // the pane that shows it is made again on the file it showed. (What
    // tells the new one from the old here is its manifest: the title the
    // view chooser lists it under.)
    std::fs::write(&package, retitled(&component())).unwrap();
    opened.until("the extension read again", || opened.in_chooser("Notebook"));
    opened.until("the pane made again", || opened.text().contains("One"));
}

#[test]
fn an_extension_with_nothing_happening_has_nothing_to_draw() {
    use std::task::{Context, Waker};

    use horizon_ui::Live;
    use horizon_ui::blitz_dom::Document;

    let directory = directory();
    let file = directory.path().join("first.md");
    std::fs::write(&file, "# One\n").unwrap();
    let package = package(directory.path());
    let opened = open_alone(Opening {
        config: horizon_config::RawConfig {
            extensions: vec![package.to_string_lossy().into_owned()],
            ..horizon_config::RawConfig::default()
        },
        ..Opening::default()
    });
    // One pane of the extension, and one in a preview pane from its
    // package.
    opened.markdown_pane(&file);
    let Opened { app, shell, .. } = opened;
    shell.control(&ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({
            "plugin": "preview",
            "arguments": [package.to_string_lossy(), "first.md"],
            "directory": directory.path().to_string_lossy(),
            "split": serde_json::Value::Null,
            "activate": false,
        }),
    }));
    // As the window's own wiring does: the waker is handed over once, and
    // the window asks the document whether there is something to draw,
    // draws if so, and asks again after every draw.
    let handed = std::cell::Cell::new(false);
    app.on_poll(move |waker| {
        if !handed.replace(true) {
            shell.set_waker(waker.clone());
        }
    });
    let mut live = Live(app);
    let turn = |live: &mut Live| {
        let draws = live.poll(Some(Context::from_waker(Waker::noop())));
        if draws {
            live.0.resolve();
        }
        draws
    };
    let still = |live: &mut Live, what: &str| {
        let (started, mut still) = (Instant::now(), 0);
        while still < 40 {
            assert!(started.elapsed() < Duration::from_secs(20), "{what}");
            still = if turn(live) { 0 } else { still + 1 };
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    still(&mut live, "never still");

    // The file changed: the extension is woken for it, shows it, and is
    // still again.
    std::fs::write(&file, "# Uno\n").unwrap();
    let started = Instant::now();
    while !horizon_ui::testing::text(&live.0).contains("Uno") {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "not read again"
        );
        turn(&mut live);
        std::thread::sleep(Duration::from_millis(5));
    }
    still(&mut live, "never still again");
}

/// What the theme settings' pane has the shell write: the accents of the
/// seeds it was asked to save.
type Saved = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

/// The theme settings, an extension too: the seed is the shell's, which
/// draws the theme of it as it changes and writes it when asked
/// (`horizon:ui/theme`). A pane of them, its swatches drawn: the shell and
/// what it was asked to save.
fn theme_settings() -> (Opened, Saved) {
    let saved = Saved::default();
    let log = saved.clone();
    let opened = open_with(Opening {
        extensions: vec![built("theme_settings")],
        save_theme: Some(std::rc::Rc::new(move |seed: &horizon_theme::seed::Seed| {
            log.borrow_mut().push(seed.accent_config_value());
            Ok(PathBuf::from("/somewhere/config.toml"))
        })),
        ..Opening::default()
    });
    let answer = opened.ask(
        "new",
        serde_json::json!({ "plugin": "theme-settings", "directory": "/", "activate": true }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    // The derived colors, as swatches: sixteen, three, five, four, four.
    opened.until("the swatches", || opened.all("chip").len() == 32);
    (opened, saved)
}

impl Opened {
    /// A click on the element of `class` at `index` in the cursor's pane.
    fn click_on(&self, class: &str, index: usize) {
        let (x, y) = self.middle(self.all(class)[index]);
        click_at(&self.app, x, y);
        self.settle();
    }

    /// The theme's colors as drawn.
    fn scheme(&self) -> horizon_theme::scheme::Scheme {
        self.shell.theme.with_untracked(|theme| *theme.scheme())
    }

    /// The first accent of the theme settings' choices chosen.
    fn first_accent(&self) {
        self.click_on("trigger", 0);
        self.until("the choices", || !self.all("option").is_empty());
        self.click_on("option", 0);
    }
}

/// Nothing is unsaved at first, and nothing is kept of the pane but which
/// plugin it shows.
#[test]
fn the_theme_settings_start_saved_and_their_pane_keeps_nothing() {
    let (opened, _) = theme_settings();
    assert!(opened.all("unsaved").is_empty());
    assert_eq!(opened.kept().1, "");
}

/// The accent, chosen by name: the theme is drawn with that hue at once,
/// and nothing is written.
#[test]
fn an_accent_chosen_is_drawn_at_once_and_not_written() {
    let (opened, saved) = theme_settings();
    let before = opened.scheme();
    opened.first_accent();
    opened.until("the accent drawn", || {
        opened.scheme().accent != before.accent
    });
    opened.until("unsaved", || opened.all("unsaved").len() == 1);
    assert!(saved.borrow().is_empty());
}

#[test]
fn the_text_contrast_follows_the_keys_of_its_slider() {
    let (opened, _) = theme_settings();
    opened.click_on("track", 0);
    opened.key(Key::Named(NamedKey::Home));
    let low = opened.scheme().foreground;
    opened.key(Key::Named(NamedKey::End));
    opened.until("the contrast drawn", || opened.scheme().foreground != low);
}

/// Save: the shell writes the seed, and the view says where once it has.
#[test]
fn save_has_the_shell_write_the_seed_and_the_view_says_where() {
    let (opened, saved) = theme_settings();
    opened.first_accent();
    opened.until("unsaved", || opened.all("unsaved").len() == 1);
    opened.click_on("save", 0);
    opened.until("saved", || *saved.borrow() == ["red"]);
    opened.until("no longer unsaved", || opened.all("unsaved").is_empty());
    opened.until("where it was saved", || {
        opened.text().contains("Saved to /somewhere/config.toml")
    });
}

/// Asked for again, the pane of the theme settings there is is the one.
#[test]
fn the_theme_settings_asked_for_again_are_the_pane_there_is() {
    let (opened, _) = theme_settings();
    let tabs = opened.model(Workspace::tab_count);
    let answer = opened.ask(
        "new",
        serde_json::json!({ "plugin": "theme-settings", "directory": "/", "activate": true }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    assert_eq!(opened.model(Workspace::tab_count), tabs);
}

/// The extensions are read once the shell is drawn, not before: a pane of
/// one that is there already (kept from the last run) says so until they
/// have been, and is made then.
#[test]
fn a_pane_of_an_extension_waits_for_the_extensions_to_be_read() {
    let directory = directory();
    let file = directory.path().join("first.md");
    std::fs::write(&file, "# One\n").unwrap();
    // The reading waits until it is let go, however soon it would end.
    let (let_go, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let read_extensions: horizon::workspace::ReadExtensions = Arc::new(move |files, own| {
        let _ = held.lock().unwrap().recv();
        horizon::extension::load_all(files, own)
    });
    let opened = open_alone(Opening {
        extensions: vec![component()],
        read_extensions: Some(read_extensions),
        ..Opening::default()
    });
    // Drawn, with nothing read yet: a pane of the extension says it is
    // being read, and one asked for by name is not there to make.
    assert!(!opened.shell.extensions_read());
    opened.markdown_pane(&file);
    opened.settle();
    assert!(
        opened.text().contains("Reading this view's plugin."),
        "{}",
        opened.text()
    );
    let early = opened.new_markdown(directory.path(), "first.md");
    let EnvelopeBody::Error(error) = &early else {
        panic!("{early:?}");
    };
    assert!(
        format!("{error:?}").contains("still being read"),
        "{error:?}"
    );

    // Read: the pane is made on what it kept.
    let_go.send(()).unwrap();
    opened.until("the extensions", || opened.shell.extensions_read());
    opened.until("the file", || opened.text().contains("One"));
    assert!(!opened.text().contains("Reading this view's plugin."));
}

/// The extensions an answer says are loaded.
fn listed(answer: &EnvelopeBody) -> Vec<(String, String, PathBuf)> {
    let EnvelopeBody::Extensions(extensions) = answer else {
        panic!("the extensions, not {answer:?}");
    };
    (extensions.extensions.iter())
        .map(|entry| {
            (
                entry.name.clone(),
                entry.source.clone(),
                PathBuf::from(&entry.file),
            )
        })
        .collect()
}

/// Every extension the shell comes with (`OWN`) is built by
/// `scripts/extensions.sh`, so adding one to `OWN` without adding its
/// package there is caught here.
#[test]
fn scripts_extensions_builds_every_extension_the_shell_comes_with() {
    let script = std::fs::read_to_string(support::package_dir().join("scripts/extensions.sh"))
        .expect("scripts/extensions.sh");
    let words: Vec<&str> = (script.lines())
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(|line| line.split_whitespace())
        .collect();
    let built: Vec<&str> = (words.iter().zip(words.iter().skip(1)))
        .filter(|(word, _)| **word == "-p")
        .map(|(_, package)| package.trim_end_matches('\\'))
        .collect();
    for (file, package) in horizon::extension::OWN {
        assert!(
            built.contains(&package),
            "{package} ({file}) is not in scripts/extensions.sh: {built:?}"
        );
    }
}

/// The shell, with a configuration that, read again, names the fixture
/// (which says when it has been read), and a build of the Markdown view
/// that is not the shell's own, titled apart from it: the shell and that
/// build's file.
fn with_a_markdown_of_another_build() -> (Opened, PathBuf) {
    let scratch = support::scratch();
    let tried = scratch.path().join("tried.wasm");
    std::fs::write(&tried, retitled(&component())).unwrap();
    let named = fixture().to_string_lossy().into_owned();
    let extensions = own();
    assert_eq!(extensions.first(), Some(&component()));
    assert_eq!(
        extensions.len(),
        horizon::extension::OWN.len(),
        "{extensions:?}"
    );
    let mut opened = open_with(Opening {
        extensions,
        reload: Some(Box::new(move || {
            Ok(horizon_config::RawConfig {
                extensions: vec![named.clone()],
                ..horizon_config::RawConfig::default()
            })
        })),
        ..Opening::default()
    });
    opened._scratch.push(scratch);
    (opened, tried)
}

impl Opened {
    /// Where the extension `name` loaded is from, and its file.
    fn source_of(&self, name: &str) -> Option<(String, PathBuf)> {
        (self.extensions().into_iter())
            .find(|(named, ..)| named == name)
            .map(|(_, source, file)| (source, file))
    }

    /// `horizon extension use <file>`.
    fn use_file(&self, file: &Path) -> EnvelopeBody {
        self.answered(
            "extension-use",
            serde_json::json!({ "file": file.to_string_lossy() }),
        )
    }
}

/// An extension used from a file, for now, is in place of the one of its
/// name, and said so.
#[test]
fn an_extension_used_from_a_file_is_in_place_of_the_one_of_its_name() {
    let (opened, tried) = with_a_markdown_of_another_build();
    let own = Some(("own".to_string(), component()));
    assert_eq!(opened.source_of("markdown"), own);
    assert!(opened.in_chooser("Markdown") && !opened.in_chooser("Notebook"));
    let answer = opened.use_file(&tried);
    assert!(
        listed(&answer).contains(&(
            "markdown".to_string(),
            "temporary".to_string(),
            tried.clone()
        )),
        "{answer:?}"
    );
    assert_eq!(
        opened.source_of("markdown"),
        Some(("temporary".to_string(), tried))
    );
    assert!(opened.in_chooser("Notebook") && !opened.in_chooser("Markdown"));
    assert_eq!(opened.extensions().len(), horizon::extension::OWN.len());
}

/// A file that is no extension is refused, and nothing changes.
#[test]
fn a_file_that_is_no_extension_is_refused_for_use() {
    let (opened, tried) = with_a_markdown_of_another_build();
    let none = tried.with_file_name("none.wasm");
    std::fs::write(&none, b"not a component").unwrap();
    std::assert_matches!(opened.use_file(&none), EnvelopeBody::Error { .. });
    assert_eq!(
        opened.source_of("markdown"),
        Some(("own".to_string(), component()))
    );
}

/// The configuration read again leaves an extension used from a file in.
#[test]
fn the_configuration_read_again_leaves_what_is_used_from_a_file() {
    let (opened, tried) = with_a_markdown_of_another_build();
    opened.use_file(&tried);
    opened.shell.execute(CommandId::ReloadConfig);
    opened.until("the configuration's extension", || {
        opened.source_of("fixture").is_some()
    });
    assert_eq!(
        opened
            .source_of("fixture")
            .map(|(source, _)| source)
            .as_deref(),
        Some("configured")
    );
    assert_eq!(
        opened.source_of("markdown"),
        Some(("temporary".to_string(), tried))
    );
}

/// Reset by its name, an extension used from a file is the shell's own
/// again; one that is not in use for now is refused.
#[test]
fn an_extension_reset_by_its_name_is_the_shells_own_again() {
    let (opened, tried) = with_a_markdown_of_another_build();
    opened.use_file(&tried);
    let refused = opened.answered("extension-reset", serde_json::json!({ "name": "wiki" }));
    std::assert_matches!(refused, EnvelopeBody::Error { .. });
    let answer = opened.answered("extension-reset", serde_json::json!({ "name": "markdown" }));
    assert!(
        listed(&answer).contains(&("markdown".to_string(), "own".to_string(), component())),
        "{answer:?}"
    );
    assert!(opened.in_chooser("Markdown") && !opened.in_chooser("Notebook"));
}

/// The shell's own command lets go of what is used from files.
#[test]
fn the_shells_reset_command_lets_go_of_what_is_used_from_files() {
    let (opened, tried) = with_a_markdown_of_another_build();
    opened.use_file(&tried);
    assert_eq!(
        opened.source_of("markdown"),
        Some(("temporary".to_string(), tried))
    );
    opened.shell.execute(CommandId::ResetExtensions);
    opened.until("the shell's own", || {
        opened.source_of("markdown") == Some(("own".to_string(), component()))
    });
}

/// An extension reads its own settings, the configuration's table of its
/// name, and is told them again as they change: what it puts there and
/// takes away is written to the configuration's file, and what the
/// configuration read again says is told too
/// (`docs/extension-boundary-design.md`, "An extension's own settings").
#[test]
fn an_extension_reads_and_writes_its_own_settings() {
    let dir = support::scratch();
    let file = dir.path().join("config.toml");
    let read = |text: &str| -> horizon_config::RawConfig { toml::from_str(text).unwrap() };
    let mut opened = open_with(Opening {
        extensions: vec![fixture()],
        config: read(
            "[extension.fixture]\ngreeting = \"hi\"\nkept = \"yes\"\n\
             [extension.other]\nnot = \"its\"\n",
        ),
        settings_file: Some(file.clone()),
        ..Opening::default()
    });
    opened._scratch.push(dir);
    opened.new_fixture("settings");
    opened.until("what it put and took away", || {
        opened
            .shown()
            .contains(r#"settings {"kept":"yes","seen":{"times":1}}"#)
    });
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[extension.fixture.seen]\ntimes = 1\n",
        "the file is made, with what was put"
    );
    opened
        .shell
        .apply_config(&read("[extension.fixture]\nagain = true\n"));
    opened.until("the configuration read again", || {
        opened.shown().contains(r#"settings {"again":true}"#)
    });
}

/// The fixture's `over` view in a pane, which puts a view over the
/// workspace by its command, `show-over`: the shell, once that view is
/// there and laid out, with the keys.
fn with_a_view_over_the_workspace() -> Opened {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    opened.new_fixture("over");
    opened.until("the pane's view", || opened.text().contains("nothing over"));
    assert!(opened.shell.execute_plugin("show-over"));
    opened.until("the view over the workspace", || {
        opened.over() && opened.text().contains("over the workspace")
    });
    // (Laid out, it has the keys.)
    opened.settle();
    opened
}

impl Opened {
    /// Whether an extension's view is over the workspace.
    fn over(&self) -> bool {
        matches!(
            self.shell.modal(),
            Some(horizon::workspace::Modal::Extension(_))
        )
    }

    /// The view over the workspace gone from the page, and the extension
    /// told so, for the `count`th time.
    fn taken_away(&self, count: usize) {
        self.until("the view left", || !self.over());
        self.until("the extension told", || {
            self.text().contains(&format!("taken away {count}"))
        });
        assert!(
            !self.text().contains("over the workspace"),
            "{}",
            self.text()
        );
    }
}

/// Escape, which the view over the workspace has no use for, leaves it:
/// the view is gone from the page, and the extension hears and lets go of
/// it.
#[test]
fn escape_leaves_an_extensions_view_over_the_workspace_and_the_extension_hears() {
    let opened = with_a_view_over_the_workspace();
    opened.key(Key::Named(NamedKey::Escape));
    opened.taken_away(1);
}

/// The view over the workspace has the keys, and takes itself away on one
/// of its own.
#[test]
fn an_extensions_view_over_the_workspace_takes_itself_away_on_a_key_of_its_own() {
    let opened = with_a_view_over_the_workspace();
    opened.key(Key::Character("c".into()));
    opened.taken_away(1);
}

/// Something else put over the workspace takes the place of an
/// extension's view.
#[test]
fn something_else_over_the_workspace_takes_the_place_of_an_extensions_view() {
    let opened = with_a_view_over_the_workspace();
    opened.shell.execute(CommandId::NewTab);
    opened.settle();
    std::assert_matches!(
        opened.shell.modal(),
        Some(horizon::workspace::Modal::Chooser(_))
    );
    opened.until("the extension told", || {
        opened.text().contains("taken away 1")
    });
    assert!(
        !opened.text().contains("over the workspace"),
        "{}",
        opened.text()
    );
    opened.key(Key::Named(NamedKey::Escape));
    assert_eq!(opened.shell.modal(), None);
}

/// The pane gone while its view is over the workspace, the view goes with
/// it.
#[test]
fn an_extensions_view_over_the_workspace_goes_with_its_pane() {
    let opened = with_a_view_over_the_workspace();
    opened.shell.execute(CommandId::CloseActiveTab);
    opened.until("the view left", || !opened.over());
    assert!(
        !opened.text().contains("over the workspace"),
        "{}",
        opened.text()
    );
}

/// A job an extension starts goes on after the view that started it is
/// gone, and holds the extension's instance until it is done.
#[test]
fn an_extensions_job_runs_apart_from_its_view_until_it_is_done() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    opened.new_fixture("job");
    opened.until("the pane's view", || opened.text().contains("job started"));

    // The pane goes, and the keys to the terminal's session: the job waits
    // for another, and holds the instance.
    opened.shell.execute(CommandId::CloseActivePane);
    opened.until("the pane gone", || !opened.text().contains("job started"));
    opened.settle();
    assert!(opened.shell.running("fixture"), "the job holds it");

    // The keys go to a new terminal: the job is done, and the instance let
    // go of.
    let answer = opened.ask(
        "new",
        serde_json::json!({ "plugin": "terminal", "directory": "/", "activate": true }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("let go of", || !opened.shell.running("fixture"));
}

/// The fixture, with no pane of it: the only pane is the shell's
/// terminal.
fn the_fixture_with_no_pane() -> Opened {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    assert_eq!(opened.model(|model| model.all_pane_ids().len()), 1);
    opened
}

impl Opened {
    /// The fixture's own command `name`, from the command line.
    fn run_fixtures(&self, name: &str) {
        let answer = self.ask("plugin-command", serde_json::json!({ "name": name }));
        std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    }

    /// Once the fixture's view alone is over the workspace, laid out with
    /// the keys.
    fn alone_over(&self) {
        self.until("the view over the workspace", || {
            self.over() && self.text().contains("over the workspace")
        });
        self.settle();
    }

    fn alone_left(&self) {
        self.until("the view left", || {
            !self.over() && !self.text().contains("over the workspace")
        });
    }
}

/// An extension's own command, with no pane of it, that leaves nothing
/// over the workspace: what was made to carry it out is let go of.
#[test]
fn an_extensions_own_command_that_leaves_nothing_lets_go_of_what_carried_it_out() {
    let opened = the_fixture_with_no_pane();
    opened.run_fixtures("do-nothing");
    opened.until("let go of", || !opened.shell.running("fixture"));
    assert!(!opened.over());
}

/// One that puts a view over the workspace: what carries it out stays for
/// as long as the view does, and is let go of once the view is left.
#[test]
fn an_extensions_own_command_that_puts_a_view_over_is_kept_while_the_view_is() {
    let opened = the_fixture_with_no_pane();
    opened.run_fixtures("show-over-alone");
    opened.alone_over();
    assert!(opened.shell.running("fixture"));
    opened.key(Key::Named(NamedKey::Escape));
    opened.alone_left();
    opened.until("let go of", || !opened.shell.running("fixture"));
}

/// The view an extension's own command put over the workspace takes
/// itself away on a key of its own, and what carried it out is let go of.
#[test]
fn a_view_an_extensions_own_command_put_over_takes_itself_away() {
    let opened = the_fixture_with_no_pane();
    opened.run_fixtures("show-over-alone");
    opened.alone_over();
    opened.key(Key::Character("c".into()));
    opened.alone_left();
    opened.until("let go of", || !opened.shell.running("fixture"));
}

/// A chord the configuration binds to an extension's own command carries
/// it out, whatever the cursor's pane shows.
#[test]
fn a_chord_bound_to_an_extensions_own_command_carries_it_out() {
    let opened = the_fixture_with_no_pane();
    let config = horizon_config::parse(
        r#"
        [keybindings]
        "Ctrl+Shift+O" = "show-over-alone"
        "#,
    )
    .unwrap();
    opened.shell.apply_config(&config);
    opened.key_with(
        Key::Character("O".into()),
        Modifiers::CONTROL | Modifiers::SHIFT,
    );
    opened.alone_over();
    opened.key(Key::Named(NamedKey::Escape));
    opened.alone_left();
}

/// The fixture and the extension that provides it an interface
/// (`docs/agent-as-extension-design.md`): the provider's instance is made
/// for a call into it, and kept while a call into it has not returned or
/// a resource it handed out is held; what the consumer lets go of, the
/// provider hears of. Nothing has asked for it yet.
fn the_fixture_and_its_provider() -> Opened {
    let opened = open_with(Opening {
        extensions: vec![fixture(), fixture_provider()],
        ..Opening::default()
    });
    assert_eq!(opened.shell.providing(), 0, "nothing has asked for it");
    opened
}

impl Opened {
    /// A view that calls into the provider and waits, once the call is
    /// made: the provider is kept for it.
    fn a_call_that_waits(&self) {
        self.new_fixture("added");
        self.until("the call made", || self.text().contains("waiting"));
        self.until("the provider", || self.shell.providing() == 1);
    }

    /// A view that holds a tally the provider handed out, and adds to it.
    fn a_tally(&self) {
        self.new_fixture("tally");
        self.until("the tally", || self.text().contains("tally 2"));
        self.settle();
    }
}

#[test]
fn a_call_that_waits_keeps_the_provider_while_it_waits() {
    let opened = the_fixture_and_its_provider();
    opened.a_call_that_waits();
}

/// A tally handed out keeps the provider too; adding to it answers the
/// call that waits, in the provider's one instance.
#[test]
fn a_tally_handed_out_keeps_the_provider_and_answers_the_call_that_waits() {
    let opened = the_fixture_and_its_provider();
    opened.a_call_that_waits();
    opened.a_tally();
    assert_eq!(opened.shell.providing(), 1, "the tally is held");
}

/// The pane that holds the tally goes, and the tally with it: nothing
/// keeps the provider. The pane before it, in front again, has had its
/// answer.
#[test]
fn with_the_tally_and_the_call_gone_nothing_keeps_the_provider() {
    let opened = the_fixture_and_its_provider();
    opened.a_call_that_waits();
    opened.a_tally();
    opened.shell.execute(CommandId::CloseActiveTab);
    opened.until("the call answered", || opened.text().contains("added 2"));
    opened.until("the provider let go of", || opened.shell.providing() == 0);
}

/// A tally its holder drops is dropped in the provider: none is held.
#[test]
fn a_tally_its_holder_drops_is_dropped_in_the_provider() {
    let opened = the_fixture_and_its_provider();
    opened.new_fixture("tally-dropped");
    opened.until("the drop heard", || {
        opened.text().contains("held 0 after the drop")
    });
    opened.until("the provider let go of", || opened.shell.providing() == 0);
}

/// A call that waits, whose caller goes, no longer keeps the provider.
#[test]
fn a_call_that_waits_whose_caller_goes_no_longer_keeps_the_provider() {
    let opened = the_fixture_and_its_provider();
    opened.a_call_that_waits();
    opened.shell.execute(CommandId::CloseActiveTab);
    opened.until("the provider let go of", || opened.shell.providing() == 0);
}

/// The agent's program, which the shell starts for an extension once its
/// person permits it, Horizon's own as any other: what is sent to it, and
/// what it writes, carried line by line.
#[test]
fn an_extension_starts_the_agents_program_and_speaks_with_it() {
    use horizon::workspace::Modal;
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        agent_program: Some(Arc::new(horizon::agent_program::AgentProgram::own(
            PathBuf::from("cat"),
        ))),
        starter: Some(Arc::new(horizon::process::Starter::default())),
        ..Opening::default()
    });
    opened.new_fixture("program");
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    let text = opened.text();
    assert!(text.contains("Let “Fixture” start cat?"), "{text}");
    opened.permit();
    opened.until("what the program wrote", || {
        opened
            .text()
            .contains(r#"heard {"jsonrpc":"2.0","method":"hello"}"#)
    });
}

/// What the extension reaches for twice before its person answers is
/// asked once: the answer, a refusal too, is each one's.
#[test]
fn what_an_extension_reaches_for_twice_is_asked_once() {
    use horizon::workspace::Modal;
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        agent_program: Some(Arc::new(horizon::agent_program::AgentProgram::own(
            PathBuf::from("cat"),
        ))),
        starter: Some(Arc::new(horizon::process::Starter::default())),
        ..Opening::default()
    });
    // (Two panes of the view, each starting the program; their states are
    // told apart by spacing, which is the same state to the view.)
    for state in [r#"{view: "program"}"#, r#"{ view: "program" }"#] {
        opened.shell.create_plugin(
            PluginPane {
                name: "fixture.named".to_string(),
                title: "Fixture".to_string(),
                state: serde_json::Value::String(state.to_string()),
            },
            Placement::NewTab,
        );
    }
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    let tabs = opened.model(Workspace::tab_count);
    opened.key(Key::Named(NamedKey::Escape));
    opened.until("the refusal", || opened.text().contains("cat was refused"));
    opened.settle();
    assert!(opened.shell.modal().is_none());
    // (Each view's tab shown in turn: the two are the last.)
    for index in [tabs - 2, tabs - 1] {
        (opened.shell.set_model).update(|model| assert!(model.activate_tab_index(index)));
        opened.until("its refusal", || opened.text().contains("cat was refused"));
    }
}

/// A shell with the fixture, whose requests are answered by the test:
/// `first.example` sends them on to `second.example`, which answers
/// `hello`. The fixture's person has permitted `first.example`.
fn the_fixture_fetching() -> Opened {
    let fetcher: horizon::fetch::Fetcher = Arc::new(|request| {
        let url = request.uri().to_string();
        let (sent, body) = tokio::sync::mpsc::unbounded_channel();
        let answer = http::Response::builder();
        let answer = match url.as_str() {
            "https://first.example/thing" => answer
                .status(302)
                .header("location", "https://second.example/other"),
            "https://second.example/other" => {
                sent.send(b"hel".to_vec()).unwrap();
                sent.send(b"lo".to_vec()).unwrap();
                answer
            }
            _ => return Err(format!("{url}: not there")),
        };
        Ok(answer.body(body).unwrap())
    });
    let mut config = horizon_config::RawConfig::default();
    let grant = horizon_config::RawExtensionGrant {
        fetch: vec!["first.example".to_string()],
        ..Default::default()
    };
    config.grants.extension.insert("fixture".to_string(), grant);
    open_with(Opening {
        extensions: vec![fixture()],
        fetcher: Some(fetcher),
        config,
        ..Opening::default()
    })
}

/// What a URL names is fetched for an extension, each host it goes to
/// permitted: one permitted already is not asked about, and the one it is
/// sent on to is.
#[test]
fn an_extension_fetches_from_each_host_its_person_permits() {
    use horizon::workspace::Modal;
    let opened = the_fixture_fetching();
    opened.new_fixture("fetched");
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    let text = opened.text();
    assert!(
        text.contains("Let “Fixture” fetch from second.example?"),
        "{text}"
    );
    assert!(text.contains("https://second.example/other"), "{text}");
    opened.permit();
    opened.until("what was fetched", || {
        opened.text().contains("fetched hello")
    });
}

/// A host the extension's manifest does not name is refused, unasked.
#[test]
fn a_host_an_extension_does_not_name_is_refused_unasked() {
    let opened = the_fixture_fetching();
    opened.new_fixture("fetched-elsewhere");
    opened.until("the refusal", || opened.text().contains("not fetched"));
    let text = opened.text();
    assert!(text.contains("HttpRequestDenied"), "{text}");
    assert!(opened.shell.modal().is_none());
}

/// A shell with the fixture and the credentials extension, whose requests
/// are answered by the test: `api.example` answers what it was sent, the
/// Authorization it came with and its body. The credentials extension
/// gives `api.example` the key `api`, which its command writes as
/// `key-of-api`; its person has permitted the host and the command's
/// program.
fn the_fixture_with_credentials() -> Opened {
    let fetcher: horizon::fetch::Fetcher = Arc::new(|request| {
        let said = format!(
            "{} {} {} {}",
            request.method(),
            request.uri(),
            (request.headers().get("authorization"))
                .map(|value| value.to_str().unwrap().to_string())
                .unwrap_or_default(),
            String::from_utf8_lossy(request.body()),
        );
        let (sent, body) = tokio::sync::mpsc::unbounded_channel();
        sent.send(said.into_bytes()).unwrap();
        Ok(http::Response::new(body))
    });
    let mut config = horizon_config::RawConfig::default();
    let grant = horizon_config::RawExtensionGrant {
        fetch: vec!["api.example".to_string()],
        start: vec!["sh".to_string()],
    };
    config
        .grants
        .extension
        .insert("credentials".to_string(), grant);
    let settings: toml::Table = toml::from_str(
        r#"
        command = ["sh", "-c", "printf 'key-of-%s\n' \"$1\"", "sh"]
        hosts = { "api.example" = "api" }
        "#,
    )
    .expect("the settings");
    config.extension.insert("credentials".to_string(), settings);
    open_with(Opening {
        extensions: vec![fixture(), built("credentials")],
        agent_program: Some(Arc::new(horizon::agent_program::AgentProgram::own(
            PathBuf::from("cat"),
        ))),
        starter: Some(Arc::new(horizon::process::Starter::default())),
        fetcher: Some(fetcher),
        config,
        ..Opening::default()
    })
}

/// A request another extension gives the credentials extension is sent
/// with the key its command gives for the host, the extension that gave
/// it having no leave to reach the network of its own.
#[test]
fn the_credentials_extension_sends_a_request_with_the_key_of_its_host() {
    let opened = the_fixture_with_credentials();
    opened.new_fixture("credentialed");
    opened.until("the answer", || opened.text().contains("answered"));
    let text = opened.text();
    assert!(
        text.contains("answered 200 POST https://api.example/ask Bearer key-of-api question"),
        "{text}"
    );
    assert!(opened.shell.modal().is_none());
}

/// A host the credentials extension has no key of is refused, and nothing
/// is asked of its person.
#[test]
fn the_credentials_extension_refuses_a_host_it_has_no_key_of() {
    let opened = the_fixture_with_credentials();
    opened.new_fixture("credentialed-elsewhere");
    opened.until("the refusal", || opened.text().contains("not sent"));
    let text = opened.text();
    assert!(
        text.contains("elsewhere.example has no key in [extension.credentials.hosts]"),
        "{text}"
    );
    assert!(opened.shell.modal().is_none());
}

/// A session the provider hosts (`horizon:ui/hosted-sessions`), kept by
/// the workspace, once the provider has taken it in and says what it is:
/// the shell and the session.
fn a_hosted_session() -> (Opened, SessionId) {
    let opened = the_fixture_and_its_provider();
    let session = SessionId::new();
    opened.hosted("fixture-provider", session);
    opened.until("the session's summary", || {
        (opened.summary(session)).is_some_and(|summary| summary.activity.is_some())
    });
    (opened, session)
}

/// What the session list shows of a session an extension hosts is the
/// extension's, and what the workspace keeps keeps the extension's
/// instance.
#[test]
fn the_workspace_keeps_a_session_an_extension_hosts() {
    let (opened, session) = a_hosted_session();
    let short = &session.as_uuid().to_string()[..8];
    opened.until("the session's summary", || {
        opened.summary(session).is_some_and(|summary| {
            summary.title == format!("hosted {short}")
                && summary
                    .activity
                    .is_some_and(|activity| activity.state() == "running")
        })
    });
    assert_eq!(opened.shell.providing(), 1, "what the workspace keeps");
}

/// A pane of a view of no session is drawn on its tab by the icon its
/// extension's manifest says.
#[test]
fn a_views_pane_is_drawn_on_its_tab_by_the_icon_its_manifest_says() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    opened.new_fixture("heard");
    opened.until("the view's icon on its tab", || {
        let page = opened.app.document().borrow().root_element().id;
        let labels = horizon_ui::testing::find(&opened.app, page, "tab-label");
        let document = opened.app.document();
        let document = document.borrow();
        (labels.iter()).any(|label| {
            let icons = horizon_ui::testing::find(&opened.app, *label, "badged");
            (icons.iter()).any(|icon| {
                let node = document.get_node(*icon).unwrap();
                let svg = document.get_node(node.children[0]).unwrap();
                (svg.children.iter()).any(|child| {
                    (document.get_node(*child).unwrap().element_data())
                        .is_some_and(|element| &*element.name.local == "circle")
                })
            })
        })
    });
}

/// The name and the icon the extension gives its session's program are
/// the workspace's to show.
#[test]
fn the_icon_an_extension_gives_its_session_is_the_workspaces() {
    use horizon_workspace::types::Doing;
    let (opened, session) = a_hosted_session();
    let activity = opened.summary(session).and_then(|summary| summary.activity);
    let Some(Doing::Hosted(hosted)) = activity.map(|activity| activity.doing) else {
        panic!("the session's activity");
    };
    assert_eq!(hosted.app.as_deref(), Some("provided"));
    assert!(hosted.icon.is_some_and(|icon| icon.contains("<circle")));
}

/// What the extension says of the session changes, and the session list
/// follows.
#[test]
fn the_session_list_follows_what_an_extension_says_of_its_session() {
    let (opened, session) = a_hosted_session();
    opened.new_fixture("tally");
    opened.until("the summary changed", || {
        (opened.summary(session))
            .and_then(|summary| summary.activity)
            .is_some_and(|activity| {
                activity.state() == "waiting-for-input"
                    && activity.detail.as_deref() == Some("added 2")
            })
    });
}

/// Terminated, the extension hears so, and the workspace lets go of it.
#[test]
fn a_hosted_session_terminated_is_let_go_of_and_its_extension_hears() {
    let (opened, session) = a_hosted_session();
    opened.shell.terminate_hosted(session);
    assert!(!opened.shell.keeps_hosted(session));
    opened.new_fixture("terminated");
    opened.until("the extension told", || {
        opened
            .text()
            .contains(&format!("terminated {}", session.as_uuid()))
    });
}

/// An extension ends a session it hosts; one it does not host is left
/// alone, its access not saying it acts on the workspace's sessions.
#[test]
fn an_extension_ends_the_sessions_it_hosts_and_no_other() {
    let (opened, session) = a_hosted_session();
    let id = serde_json::json!([format!("\"{}\"", session.as_uuid())]);
    let answer = opened.extension_command("fixture", "end-session", id.clone());
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.settle();
    assert!(opened.shell.keeps_hosted(session));
    let answer = opened.extension_command("fixture-provider", "end-session", id);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until("let go of", || !opened.shell.keeps_hosted(session));
}

/// Kept and let go of: nothing keeps the extension then.
#[test]
fn a_hosted_session_let_go_of_keeps_the_extension_no_more() {
    let (opened, session) = a_hosted_session();
    opened.until("kept", || opened.shell.keeps_hosted(session));
    opened.shell.let_go_of_hosted(session);
    opened.until("the provider let go of", || opened.shell.providing() == 0);
}

impl Opened {
    /// The fixture's own command `name`, given `arguments`, from the
    /// command line: what it answers.
    fn run_with(&self, name: &str, arguments: serde_json::Value) -> EnvelopeBody {
        self.extension_command("fixture", name, arguments)
    }

    /// `extension`'s own command `name`, given `arguments`, from the
    /// command line: what it answers.
    fn extension_command(
        &self,
        extension: &str,
        name: &str,
        arguments: serde_json::Value,
    ) -> EnvelopeBody {
        self.answered(
            "plugin-command",
            serde_json::json!({
                "extension": extension, "name": name, "arguments": arguments,
            }),
        )
    }
}

/// A session the provider hosts, and the directory the shell says it
/// started it in: what a session resumed after a restart has (the shell's
/// own record, kept across one).
fn a_hosted_session_started_in(directory: &Path) -> (Opened, SessionId) {
    let (opened, session) = a_hosted_session();
    (opened.shell.set_model).update(|model| {
        model.set_session_start_directory(session, directory.to_path_buf());
    });
    (opened, session)
}

/// The files under the directory the shell started a session in are
/// listed for the extension that hosts it, in the finder's order, and the
/// listing says when it is complete.
#[test]
fn an_extension_lists_the_files_of_a_session_it_hosts() {
    let root = directory();
    std::fs::write(root.path().join("README.md"), "").unwrap();
    std::fs::create_dir_all(root.path().join("docs")).unwrap();
    std::fs::write(root.path().join("docs/notes.txt"), "").unwrap();
    std::fs::write(root.path().join("docs/roadmap.md"), "").unwrap();
    let (opened, session) = a_hosted_session_started_in(root.path());
    let answer = opened.extension_command(
        "fixture-provider",
        "list-files",
        serde_json::json!([format!("\"{}\"", session.as_uuid())]),
    );
    let EnvelopeBody::Answered { text } = answer else {
        panic!("{answer:?}");
    };
    let root = root.path().canonicalize().unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], root.to_string_lossy());
    assert_eq!(
        &lines[1..],
        ["README.md", "docs/notes.txt", "docs/roadmap.md", "complete"]
    );
}

/// A session the shell kept no directory for -- one it started before it
/// kept one -- is no listing: it is refused, not listed from anywhere.
#[test]
fn a_session_the_shell_kept_no_directory_for_is_refused() {
    let (opened, session) = a_hosted_session();
    let answer = opened.extension_command(
        "fixture-provider",
        "list-files",
        serde_json::json!([format!("\"{}\"", session.as_uuid())]),
    );
    let EnvelopeBody::Error(refused) = answer else {
        panic!("{answer:?}");
    };
    assert!(refused.message.contains("no directory"), "{refused:?}");
}

/// A file under the directory the shell started a session in is read by
/// the extension that hosts it, through the directory's descriptor: one
/// within the size asked for, and under that directory once `..` and
/// links are followed.
#[test]
fn an_extension_reads_a_file_of_a_session_it_hosts() {
    let root = directory();
    let outside = directory();
    std::fs::write(root.path().join("small.txt"), "12345678").unwrap();
    std::fs::write(root.path().join("large.txt"), "123456789").unwrap();
    std::fs::write(outside.path().join("secret.txt"), "s").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        root.path().join("link.txt"),
    )
    .unwrap();
    let (opened, session) = a_hosted_session_started_in(root.path());
    let read = |path: &str| {
        opened.extension_command(
            "fixture-provider",
            "read-file",
            serde_json::json!([format!("\"{}\"", session.as_uuid()), format!("\"{path}\"")]),
        )
    };
    let EnvelopeBody::Answered { text } = read("small.txt") else {
        panic!("the small file");
    };
    assert_eq!(text, "12345678");
    let refused = |path: &str| match read(path) {
        EnvelopeBody::Error(refused) => refused.message,
        other => panic!("{path}: {other:?}"),
    };
    assert!(refused("large.txt").contains("too large: 9"));
    let away = format!(
        "../{}/secret.txt",
        outside.path().file_name().unwrap().to_string_lossy()
    );
    for path in [away.as_str(), "link.txt"] {
        let why = refused(path);
        assert!(why.contains("NotPermitted"), "{why}");
    }
    assert!(refused("none.txt").contains("refused"));
    assert!(refused(".").contains("not a file"));
}

/// A session the extension does not host is no listing either, wherever
/// the shell says it was started.
#[test]
fn a_session_an_extension_does_not_host_is_refused() {
    let root = directory();
    let opened = the_fixture_and_its_provider();
    let session = SessionId::new();
    (opened.shell.set_model).update(|model| {
        model.register_detached_session(SessionKind::Hosted("fixture-provider"), session);
        model.set_session_start_directory(session, root.path().to_path_buf());
    });
    let answer = opened.extension_command(
        "fixture-provider",
        "list-files",
        serde_json::json!([format!("\"{}\"", session.as_uuid())]),
    );
    let EnvelopeBody::Error(refused) = answer else {
        panic!("{answer:?}");
    };
    assert!(
        refused.message.contains("not one `fixture-provider` hosts"),
        "{refused:?}"
    );
}

/// An extension's own command that takes arguments, asked for by name
/// with them, carries them out.
#[test]
fn an_extensions_command_is_given_its_arguments() {
    let opened = the_fixture_with_no_pane();
    let answer = opened.run_with("show-words-over", serde_json::json!([r#""ab""#, "2"]));
    assert_eq!(
        answer,
        EnvelopeBody::Answered {
            text: String::new()
        }
    );
    opened.until("the words over the workspace", || {
        opened.text().contains("abab")
    });
}

/// Arguments that are not an extension's command's parameters are
/// refused.
#[test]
fn arguments_that_are_not_an_extensions_commands_parameters_are_refused() {
    let opened = the_fixture_with_no_pane();
    let answer = opened.run_with("show-words-over", serde_json::json!([r#""ab""#]));
    std::assert_matches!(answer, EnvelopeBody::Error { .. }, "{answer:?}");
}

/// What an extension's command answers, or refuses, is the answer.
#[test]
fn what_an_extensions_command_answers_or_refuses_is_the_answer() {
    let opened = the_fixture_with_no_pane();
    let answer = opened.run_with("count-words", serde_json::json!([r#""one two three""#]));
    assert_eq!(
        answer,
        EnvelopeBody::Answered {
            text: "3".to_string()
        }
    );
    let answer = opened.run_with("count-words", serde_json::json!([r#""""#]));
    let EnvelopeBody::Error(refused) = answer else {
        panic!("{answer:?}");
    };
    assert!(refused.message.contains("no words to count"), "{refused:?}");
}

/// The real agent's program (`rad-agent`, built by
/// `scripts/agent.sh build`), with a provider that has no key (a turn
/// ends at once and says why) and its keys in a file of the test's own
/// instead of the keystore, its places in a directory of the test's
/// own, which is given too. The agent reads its places from the
/// environment it inherits: a test that calls this is the only one in its
/// process.
fn offline_agent() -> (
    tempfile::TempDir,
    Arc<horizon::agent_program::AgentProgram>,
    Arc<horizon::process::Starter>,
) {
    let program = support::rad_agent();
    let dir = support::scratch();
    let path = dir.path();
    std::fs::write(
        path.join("config.toml"),
        "default_model = { provider = \"offline\", model = \"offline-model\" }\n",
    )
    .unwrap();
    std::fs::create_dir_all(path.join("providers")).unwrap();
    std::fs::write(
        path.join("providers/offline.json"),
        serde_json::json!({
            "name": "offline", "engine": "openai", "display_name": "offline",
            "base_url": "http://127.0.0.1:9/v1", "models": [],
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(path.join("providers.toml"), "keys = \"file\"\n").unwrap();
    unsafe {
        std::env::set_var("RAD_AGENT_CONFIG", path.join("config.toml"));
        std::env::set_var("RAD_AGENT_SESSIONS_DIR", path.join("sessions"));
        std::env::set_var("XDG_DATA_HOME", path.join("data"));
    }
    let program = Arc::new(horizon::agent_program::AgentProgram::own(program));
    let starter = Arc::new(horizon::process::Starter {
        log: Some(path.join("agent.log")),
        ..horizon::process::Starter::default()
    });
    (dir, program, starter)
}

/// An agent session of the workspace, through the agent extension that
/// comes with the shell (`docs/agent-as-extension-design.md`), over the
/// real agent with a second agent configured, `offline-acp`, and made
/// with it from the command line, told `hello`: the shell, the agent's
/// directory, the agent's name for the session and the workspace's.
fn an_agent_session() -> (Opened, PathBuf, String, SessionId) {
    let (scratch, program, starter) = offline_agent();
    let dir = scratch.path().to_path_buf();
    let mut config = support::permitting("agent", &program);
    let entry = toml::to_string(&toml::Table::from_iter([(
        "command".to_string(),
        toml::Value::from(vec![program.own.program.to_string_lossy().into_owned()]),
    )]))
    .unwrap();
    support::name_agent(&mut config, "offline-acp", &entry);
    let mut opened = open_with(Opening {
        extensions: vec![built("agent"), built("sessions")],
        config,
        agent_program: Some(program),
        starter: Some(starter),
        ..Opening::default()
    });
    opened._scratch.push(scratch);
    let answer = opened.answered(
        "new",
        serde_json::json!({
            "plugin": "agent", "arguments": ["offline-acp"], "named": { "prompt": "hello" }, "directory": "/tmp",
            "activate": true,
        }),
    );
    let EnvelopeBody::Ok {
        session_id: Some(named),
    } = answer
    else {
        panic!("{answer:?}");
    };
    let session = SessionId::from_uuid(uuid::Uuid::parse_str(&named).unwrap());
    (opened, dir, named, session)
}

/// `new agent` starts a session and is answered with the agent's name for
/// it; its pane is the extension's view, with what it was told, and what
/// the session list shows of it is the extension's.
#[test]
fn a_new_agent_session_is_the_agent_extensions() {
    let (opened, _, _, session) = an_agent_session();
    opened.until("the session's view", || opened.text().contains("hello"));
    opened.until("the session's title", || {
        opened
            .summary(session)
            .is_some_and(|summary| summary.title == "hello")
    });
    assert!(opened.shell.keeps_hosted(session));
}

/// The control plane's `send`, as the CLI sends it, is the agent
/// extension's command: the session is sent it, and the agent keeps what
/// it was sent in the session's record.
#[test]
fn the_control_planes_send_reaches_an_agent_session_through_its_extension() {
    let (opened, dir, named, _) = an_agent_session();
    let answer = opened.answered(
        "plugin-command",
        serde_json::json!({
            "extension": "agent", "name": "send",
            "arguments": [format!("\"{named}\""), r#""and again""#],
        }),
    );
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until("what was sent", || opened.text().contains("and again"));
    let record = dir.join("sessions").join(format!("{named}.jsonl"));
    opened.until("the session's record", || {
        std::fs::read_to_string(&record)
            .is_ok_and(|text| text.contains("\"hello\"") && text.contains("and again"))
    });
}

#[test]
fn the_session_list_shows_the_agent_a_session_was_made_with() {
    let (opened, ..) = an_agent_session();
    let answer = opened.answered(
        "new",
        serde_json::json!({ "plugin": "sessions", "directory": "/", "activate": true }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the configured agent in the session list", || {
        opened.text().contains("offline-acp")
    });
}

#[test]
fn an_agent_session_terminated_is_let_go_of() {
    let (opened, _, named, session) = an_agent_session();
    opened.until("kept", || opened.shell.keeps_hosted(session));
    let answer = opened.ask(
        "terminate-session",
        serde_json::json!({ "session_id": named }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("let go of", || !opened.shell.keeps_hosted(session));
}

/// A session the agent has not, kept from the last run, is out of reach,
/// and not asked for again.
#[test]
fn an_agent_session_the_agent_has_not_is_out_of_reach() {
    let (dir, program, starter) = offline_agent();
    let mut opened = open_with(Opening {
        extensions: vec![built("agent")],
        config: support::permitting("agent", &program),
        agent_program: Some(program),
        starter: Some(starter),
        ..Opening::default()
    });
    opened._scratch.push(dir);
    let gone = SessionId::new();
    (opened.shell.set_model)
        .update(|model| model.register_detached_session(SessionKind::Hosted("agent"), gone));
    opened.shell.execute(CommandId::NewTab);
    opened.until("out of reach", || {
        opened.model(|model| {
            (model.session_activity(gone))
                .is_some_and(|activity| activity.state() == "unavailable" && !activity.present())
        })
    });
}

/// The agent extension used from a file of its own while one of its
/// sessions is open, over the real agent: the session goes on in the
/// instance the extension is now, resumed on a process of the agent that
/// instance started, and is sent to there.
#[test]
fn an_agent_session_goes_on_when_its_extension_is_used_from_a_file() {
    let (scratch, program, starter) = offline_agent();
    let dir = scratch.path().to_path_buf();
    let mut opened = open_with(Opening {
        extensions: vec![built("agent")],
        config: support::permitting("agent", &program),
        agent_program: Some(program),
        starter: Some(starter),
        ..Opening::default()
    });
    opened._scratch.push(scratch);
    let answer = opened.answered(
        "new",
        serde_json::json!({
            "plugin": "agent", "named": { "prompt": "before" }, "directory": "/tmp",
            "activate": true,
        }),
    );
    let EnvelopeBody::Ok {
        session_id: Some(named),
    } = answer
    else {
        panic!("{answer:?}");
    };
    let session = SessionId::from_uuid(uuid::Uuid::parse_str(&named).unwrap());
    opened.until("the session's view", || opened.text().contains("before"));
    let record = dir.join("sessions").join(format!("{named}.jsonl"));
    opened.until("the session's record", || {
        std::fs::read_to_string(&record).is_ok_and(|text| text.contains("\"before\""))
    });

    let tried = dir.join("agent.wasm");
    std::fs::copy(built("agent"), &tried).unwrap();
    let answer = opened.answered(
        "extension-use",
        serde_json::json!({ "file": tried.to_string_lossy() }),
    );
    std::assert_matches!(answer, EnvelopeBody::Extensions(_), "{answer:?}");

    // Shown again, its history with it, and kept by the workspace.
    opened.until("the session's view again", || {
        let text = opened.text();
        text.contains("before") && !text.contains("no agent has the session")
    });
    opened.until("kept again", || opened.shell.keeps_hosted(session));
    let answer = opened.answered(
        "plugin-command",
        serde_json::json!({
            "extension": "agent", "name": "send",
            "arguments": [format!("\"{named}\""), r#""and again""#],
        }),
    );
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until("what was sent", || opened.text().contains("and again"));
    opened.until("the session's record", || {
        std::fs::read_to_string(&record).is_ok_and(|text| text.contains("and again"))
    });
}

/// The agent extension as the agent's client (`plugins/agent`), over the
/// real agent's program with a provider that has no key: another
/// extension starts and prompts a session through it, and the workspace
/// keeps the session, its title what it was first sent.
#[test]
fn the_agent_extension_starts_a_session_another_extension_prompts() {
    let (dir, program, starter) = offline_agent();
    let mut opened = open_with(Opening {
        extensions: vec![fixture(), built("agent")],
        config: support::permitting("agent", &program),
        agent_program: Some(program),
        starter: Some(starter),
        ..Opening::default()
    });
    opened._scratch.push(dir);
    opened.new_fixture("agent");
    opened.until("the agent's answer", || {
        let text = opened.text();
        text.contains("heard ") && !text.contains("heard 0") || text.contains("refused")
    });
    let text = opened.text();
    assert!(!text.contains("refused"), "{text}");
    let id = text
        .split("session ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap();
    let session = SessionId::from_uuid(uuid::Uuid::parse_str(id).unwrap());

    // The workspace keeps it: what the session list shows is the agent
    // extension's.
    opened.hosted("agent", session);
    opened.until("the session's title", || {
        opened
            .summary(session)
            .is_some_and(|summary| summary.title == "hello")
    });
}

/// A shell with the fixture and the agent extension, whose default agent
/// is `cat`, which answers nothing. With `named`, the settings name the
/// scripted agent as `other`.
fn the_fixture_with_agents(named: bool) -> Opened {
    let scripted = support::scripted_agent();
    let scripted = scripted.to_string_lossy().into_owned();
    let mut config = horizon_config::RawConfig::default();
    let grant = horizon_config::RawExtensionGrant {
        start: vec![scripted.clone()],
        ..Default::default()
    };
    config.grants.extension.insert("agent".to_string(), grant);
    if named {
        let command = [&scripted, "--name", "other", "--session", "other-session"];
        let entry = toml::to_string(&toml::Table::from_iter([(
            "command".to_string(),
            toml::Value::from(command.to_vec()),
        )]))
        .unwrap();
        support::name_agent(&mut config, "other", &entry);
    }
    open_with(Opening {
        extensions: vec![fixture(), built("agent")],
        config,
        agent_program: Some(Arc::new(horizon::agent_program::AgentProgram::own(
            PathBuf::from("cat"),
        ))),
        starter: Some(Arc::new(horizon::process::Starter::default())),
        ..Opening::default()
    })
}

/// Another extension starts a session of the agent it names, where the
/// settings name several: the scripted agent `other`, not the default.
#[test]
fn another_extension_starts_a_session_of_the_agent_it_names() {
    let opened = the_fixture_with_agents(true);
    opened.new_fixture("agent-other");
    opened.until("the session", || {
        let text = opened.text();
        text.contains("session ") || text.contains("refused")
    });
    let text = opened.text();
    // (The default agent is `cat`: a session there is, is the named
    // agent's.)
    assert!(!text.contains("refused"), "{text}");
}

/// An agent the settings do not name is refused to another extension.
#[test]
fn an_agent_the_settings_do_not_name_is_refused_to_another_extension() {
    let opened = the_fixture_with_agents(false);
    opened.new_fixture("agent-other");
    opened.until("the refusal", || opened.text().contains("refused"));
    let text = opened.text();
    assert!(text.contains("no agent is named `other`"), "{text}");
}

/// The fixture's view `named`, on `rows`, in a pane of its own with the
/// keys: an extension with several views of a pane, one of which shows
/// another (`words`). The shell and the pane.
fn the_rows_view() -> (Opened, PaneId) {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    opened.new_fixture_view("fixture.named");
    opened.until("the pane's view", || !opened.all("row").is_empty());
    let pane = opened.model(Workspace::cursor_pane_id).unwrap();
    (opened, pane)
}

impl Opened {
    /// `horizon new <plugin> rows`.
    fn new_fixture_view(&self, plugin: &str) -> EnvelopeBody {
        self.ask(
            "new",
            serde_json::json!({
                "plugin": plugin, "arguments": ["rows"], "directory": "/", "activate": true,
            }),
        )
    }

    /// The command of the cursor's pane's view, once the view, laid out,
    /// has it.
    fn run_views(&self, command: &str) {
        self.until(command, || self.shell.execute_plugin(command));
    }

    /// The pane in front again, with the keys.
    fn back_to(&self, pane: PaneId) {
        self.shell
            .set_model
            .update(|model| _ = model.reveal_pane(pane));
        self.settle();
    }

    fn plugin_of(&self, pane: PaneId) -> Option<String> {
        self.model(|model| model.pane_plugin(pane).map(|plugin| plugin.name.clone()))
    }

    /// How many panes the tab of `pane` has.
    fn in_tab(&self, pane: PaneId) -> usize {
        self.model(|model| model.tab_panes(pane).len())
    }
}

/// Of several views, the extension's name alone names none; the
/// extension's name and the view's name one.
#[test]
fn an_extensions_view_is_named_by_the_extension_and_the_view() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    let answer = opened.new_fixture_view("fixture");
    std::assert_matches!(answer, EnvelopeBody::Error { .. }, "{answer:?}");
    let answer = opened.new_fixture_view("fixture.named");
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
}

/// Beside: in a split of the asking view's pane, with the keys.
#[test]
fn an_extensions_view_shows_another_beside_itself() {
    let (opened, named) = the_rows_view();
    opened.run_views("show-words-beside");
    opened.until("the words beside", || {
        opened.text().contains("words beside")
    });
    let words = opened.model(Workspace::cursor_pane_id).unwrap();
    assert_ne!(words, named);
    assert_eq!(opened.in_tab(named), 2);
    assert_eq!(opened.plugin_of(words).as_deref(), Some("fixture.words"));
}

/// Beside again: the tab's pane of that view, made again on the state.
#[test]
fn an_extensions_view_shown_beside_again_is_the_pane_it_has_there() {
    let (opened, named) = the_rows_view();
    opened.run_views("show-words-beside");
    opened.until("the words beside", || {
        opened.text().contains("words beside")
    });
    let words = opened.model(Workspace::cursor_pane_id).unwrap();
    opened.back_to(named);
    opened.run_views("show-words-beside");
    opened.until("the words pane on it again", || {
        opened.model(Workspace::cursor_pane_id) == Some(words)
    });
    assert_eq!(opened.in_tab(named), 2);
}

/// Aside: beside, too, the keys staying in the view that asked; and the
/// pane there is of that view shows what is shown aside next.
#[test]
fn an_extensions_view_shows_another_aside_and_keeps_the_keys() {
    let (opened, named) = the_rows_view();
    opened.run_views("show-words-aside");
    opened.until("the words aside", || opened.text().contains("words aside"));
    assert_eq!(opened.model(Workspace::cursor_pane_id), Some(named));
    assert_eq!(opened.in_tab(named), 2);
    opened.run_views("show-words-beside");
    opened.until("the words beside", || {
        opened.text().contains("words beside")
    });
    opened.back_to(named);
    opened.run_views("show-words-aside");
    opened.until("the words aside again", || {
        opened.text().contains("words aside")
    });
    assert_eq!(opened.model(Workspace::cursor_pane_id), Some(named));
    assert_eq!(opened.in_tab(named), 2);
}

#[test]
fn an_extensions_view_shows_another_in_a_new_tab() {
    let (opened, named) = the_rows_view();
    opened.run_views("show-words-in-a-new-tab");
    opened.until("the words in a new tab", || {
        opened.text().contains("words in a new tab")
    });
    let words = opened.model(Workspace::cursor_pane_id).unwrap();
    assert_eq!(opened.in_tab(named), 1);
    assert_eq!(opened.in_tab(words), 1);
    assert_ne!(
        opened.model(|model| model.tab_of(words)),
        opened.model(|model| model.tab_of(named))
    );
}

/// Here: in the asking view's place.
#[test]
fn an_extensions_view_shows_another_in_its_place() {
    let (opened, named) = the_rows_view();
    opened.run_views("show-words-here");
    opened.until("the words here", || {
        opened.plugin_of(named).as_deref() == Some("fixture.words")
            && opened.text().contains("words here")
    });
    assert_eq!(opened.in_tab(named), 1);
}

/// A view that traps as it is made says what it said in its pane, for as
/// long as the pane is there.
#[test]
fn a_view_that_traps_as_it_is_made_says_so_in_its_pane() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    // (The fixture's view `trapped` names a node that is not its own.)
    opened.new_fixture("trapped");
    opened.until("what it said", || {
        opened.text().contains("not a node of this plugin")
    });
    assert!(!opened.text().contains("shown"), "{}", opened.text());
    // (And goes on saying it.)
    opened.settle();
    assert!(opened.text().contains("not a node of this plugin"));
}

/// The theme is given to an extension whose access says it changes it:
/// the fixture's does not, and its call is refused.
#[test]
fn the_theme_is_not_given_to_an_extension_whose_access_does_not_say_it() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    opened.new_fixture("themed");
    opened.until("what it said", || {
        opened
            .text()
            .contains("the theme is not given to this plugin")
    });
}

/// The workspace is read by an extension whose access says it reads it;
/// one whose access does not is trapped as it reads.
#[test]
fn the_workspace_is_read_by_an_extension_whose_access_says_it_and_no_other() {
    let (opened, _) = a_hosted_session();
    let answer = opened.extension_command("fixture", "count-sessions", serde_json::json!([]));
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    let answer =
        opened.extension_command("fixture-provider", "count-sessions", serde_json::json!([]));
    std::assert_matches!(answer, EnvelopeBody::Error(_), "{answer:?}");
}

/// A page an extension opens as its person presses on its view is opened;
/// one it opens by itself is not.
#[test]
fn a_page_is_opened_as_the_person_presses_and_not_by_the_extension_itself() {
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        open_url: Some({
            let log = log.clone();
            std::rc::Rc::new(move |url: &str| log.borrow_mut().push(url.to_owned()))
        }),
        ..Opening::default()
    });
    opened.new_fixture("opener");
    opened.until("the button", || {
        opened
            .all("open")
            .first()
            .is_some_and(|button| opened.middle(*button) != (0., 0.))
    });
    let (x, y) = opened.middle(opened.all("open")[0]);
    click_at(&opened.app, x, y);
    opened.until("the page opened", || !log.borrow().is_empty());
    opened.settle();
    assert_eq!(*log.borrow(), ["https://by-press.example/"]);
}

/// An extension's command is answered in the frame it answers in: the
/// command line waits on it, and nothing else may wake the page.
#[test]
fn an_extensions_command_is_answered_in_the_frame_it_answers_in() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    let (answer, answers) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "plugin-command".to_string(),
        args: serde_json::json!({
            "extension": "fixture", "name": "count-words", "arguments": [r#""a b""#],
        }),
    });
    (opened.shell).control_answering(&request, move |body| _ = answer.send(body));
    opened.app.run_effects();
    // (Its effects alone: what the frame they run in answers.)
    assert_eq!(
        answers.try_recv().ok(),
        Some(EnvelopeBody::Answered {
            text: "2".to_string()
        })
    );
}

impl Opened {
    /// `Manage Extensions`: the pane that lists the extensions, with the
    /// keys.
    fn manage(&self) {
        self.shell.execute(CommandId::ManageExtensions);
        self.until("the extensions listed", || {
            self.model(Workspace::cursor_pane_id)
                .and_then(|pane| self.shell.pane_element(pane))
                .is_some_and(|pane| {
                    !horizon_ui::testing::find(&self.app, pane, "extension").is_empty()
                })
        });
        self.settle();
    }

    /// A press on the first of `class` in the cursor's pane.
    fn press(&self, class: &str) {
        let (x, y) = self.middle(self.all(class)[0]);
        click_at(&self.app, x, y);
        self.settle();
    }
}

/// The Markdown view with a pane on a file, and the extensions listed in
/// another, over a configuration of the test's own: the shell, the pane
/// and the configuration's file.
fn managing_the_markdown_view() -> (Opened, PaneId, PathBuf) {
    let directory = pages();
    let page = directory.path().join("a.md");
    let file = directory.path().join("config.toml");
    std::fs::write(&file, "# mine\n[ui]\nfont_family = \"Mono\"\n").unwrap();
    let mut opened = open_with(Opening {
        extensions: vec![component()],
        config: horizon_config::parse(&std::fs::read_to_string(&file).unwrap()).unwrap(),
        settings_file: Some(file.clone()),
        ..Opening::default()
    });
    opened._scratch.push(directory);
    opened.markdown_pane(&page);
    opened.until("the page", || opened.text().contains("body"));
    let pane = opened.model(Workspace::cursor_pane_id).unwrap();
    opened.manage();
    (opened, pane, file)
}

/// Turned off by its switch, an extension is not run and its views are
/// not to choose; its pane stays, and says so. The configuration has it,
/// the rest of the file as it was. Turned on again, the pane shows what it
/// did.
#[test]
fn an_extension_is_disabled_and_enabled_by_its_switch() {
    let (opened, pane, file) = managing_the_markdown_view();
    let listing = opened.model(Workspace::cursor_pane_id).unwrap();
    opened.press("switch");
    opened.until("the instance gone", || !opened.shell.running("markdown"));
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains("# mine\n[ui]\nfont_family = \"Mono\"\n"),
        "{written}"
    );
    let config = horizon_config::parse(&written).unwrap();
    assert_eq!(config.disabled_extensions, ["markdown"]);
    assert!(config.ui.font_family.is_some());
    let answer = opened.new_markdown(Path::new("/"), "other.md");
    std::assert_matches!(answer, EnvelopeBody::Error(_), "{answer:?}");

    opened.back_to(pane);
    opened.until("the pane says so", || {
        opened
            .text()
            .contains("The extension “Markdown” is disabled.")
    });
    assert_eq!(opened.plugin_of(pane).as_deref(), Some("markdown"));

    opened.back_to(listing);
    opened.press("switch");
    let written = std::fs::read_to_string(&file).unwrap();
    let config = horizon_config::parse(&written).unwrap();
    assert!(config.disabled_extensions.is_empty(), "{written}");
    opened.back_to(pane);
    opened.until("the page again", || opened.text().contains("body"));
}

/// Space turns the selected extension, and so does the view's command.
#[test]
fn the_keys_and_the_command_turn_the_selected_extension() {
    let (opened, _, _) = managing_the_markdown_view();
    opened.key(Key::Character(" ".into()));
    opened.until("disabled", || !opened.in_listing_enabled("markdown"));
    let answer = opened.ask(
        "plugin-command",
        serde_json::json!({ "name": "toggle-extension" }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    assert!(opened.in_listing_enabled("markdown"));
}

impl Opened {
    /// Whether `horizon extension list` says `name` is enabled.
    fn in_listing_enabled(&self, name: &str) -> bool {
        self.settle();
        let answer = self.shell.control(&ControlRequest::Query(Query {
            what: "extensions".to_string(),
        }));
        let EnvelopeBody::Extensions(listed) = answer else {
            panic!("{answer:?}");
        };
        (listed.extensions.iter().find(|one| one.name == name))
            .expect("listed")
            .enabled
    }
}

/// The keys on a switch turn its own extension, once.
#[test]
fn a_switch_with_the_keys_turns_its_extension_once() {
    let (opened, _, _) = managing_the_markdown_view();
    horizon_ui::El(opened.all("switch")[0]).focus();
    opened.settle();
    opened.key(Key::Character(" ".into()));
    assert!(!opened.in_listing_enabled("markdown"));
    opened.key(Key::Named(NamedKey::Enter));
    assert!(opened.in_listing_enabled("markdown"));
}

/// Where the configuration cannot be written, the extension is disabled
/// all the same, and the list says it was not written.
#[test]
fn what_could_not_be_written_is_said_and_holds() {
    let directory = directory();
    let file = directory.path().join("a-file");
    std::fs::write(&file, "").unwrap();
    let opened = open_with(Opening {
        extensions: vec![component()],
        settings_file: Some(file.join("config.toml")),
        ..Opening::default()
    });
    opened.manage();
    opened.press("switch");
    assert!(!opened.in_listing_enabled("markdown"));
    let text = opened.text();
    assert!(text.contains("Not written to the configuration"), "{text}");
}

/// An extension the configuration disables is not run from the start, and
/// is listed; the configuration read again without it enables it.
#[test]
fn an_extension_the_configuration_disables_is_not_there_until_it_is_enabled() {
    let config = horizon_config::RawConfig {
        disabled_extensions: vec!["markdown".to_string()],
        ..Default::default()
    };
    let opened = open_with(Opening {
        extensions: vec![component()],
        config,
        ..Opening::default()
    });
    assert!(!opened.in_chooser("Markdown"));
    assert!(!opened.in_listing_enabled("markdown"));
    opened.manage();
    assert!(opened.text().contains("Markdown"));
    opened
        .shell
        .apply_config(&horizon_config::RawConfig::default());
    opened.settle();
    assert!(opened.in_chooser("Markdown"));
    assert!(opened.in_listing_enabled("markdown"));
}

/// The session an extension hosts is let go of as the extension is
/// disabled, not ended, and resumed when it is enabled again.
#[test]
fn a_hosted_session_waits_out_its_extension_being_disabled() {
    let opened = the_fixture_and_its_provider();
    let session = SessionId::new();
    let kind = SessionKind::Hosted("fixture-provider");
    (opened.shell.set_model).update(|model| model.register_detached_session(kind, session));
    opened.until("kept", || opened.shell.keeps_hosted(session));
    let state = || {
        (opened.summary(session).expect("the session").activity)
            .map(|activity| activity.state().to_string())
    };
    opened.until("running", || state().as_deref() == Some("running"));

    (opened.shell.enable_extension("fixture-provider", false)).unwrap();
    opened.settle();
    assert!(!opened.shell.keeps_hosted(session));
    assert_eq!(opened.shell.providing(), 0);
    assert_eq!(state().as_deref(), Some("unavailable"));

    (opened.shell.enable_extension("fixture-provider", true)).unwrap();
    opened.until("kept again", || opened.shell.keeps_hosted(session));
    opened.until("running again", || state().as_deref() == Some("running"));
}

/// A job does not keep an extension that is disabled.
#[test]
fn an_extensions_job_ends_as_it_is_disabled() {
    let opened = open_with(Opening {
        extensions: vec![fixture()],
        ..Opening::default()
    });
    opened.new_fixture("job");
    opened.until("the pane's view", || opened.text().contains("job started"));
    opened.shell.enable_extension("fixture", false).unwrap();
    opened.until("let go of", || !opened.shell.running("fixture"));
}

/// What a disabled extension asked its person is asked no longer.
#[test]
fn what_an_extension_asked_leaves_as_it_is_disabled() {
    use horizon::workspace::Modal;
    let opened = the_fixture_fetching();
    opened.new_fixture("fetched");
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    opened.shell.enable_extension("fixture", false).unwrap();
    opened.until("the question left", || opened.shell.modal().is_none());
    opened.settle();
    assert!(opened.shell.modal().is_none());
}

/// The list says what an extension reaches, and what is permitted of it;
/// what is taken back is asked for again.
#[test]
fn what_an_extension_is_permitted_is_listed_and_taken_back() {
    use horizon::workspace::Modal;
    let opened = the_fixture_fetching();
    opened.manage();
    let text = opened.text();
    assert!(text.contains("each once you permit it"), "{text}");
    assert!(text.contains("first.example"), "{text}");
    assert!(
        text.contains("Calls ") && text.contains("agent/sessions"),
        "{text}"
    );
    assert_eq!(opened.all("permitted").len(), 1);
    let button = horizon_ui::testing::find(&opened.app, opened.all("permitted")[0], "button")[0];
    let (x, y) = opened.middle(button);
    click_at(&opened.app, x, y);
    opened.settle();
    assert!(opened.all("permitted").is_empty());
    opened.new_fixture("fetched");
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    assert!(opened.text().contains("fetch from first.example?"));
}

/// Paints the list of the extensions the shell comes with, one of them
/// disabled and one permitted some of what it reaches, to the file
/// `HORIZON_EXTENSIONS_OUT` names (a PPM): a picture for a person to look
/// at. Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_EXTENSIONS_OUT"]
fn paint_the_extensions() {
    let out = std::env::var_os("HORIZON_EXTENSIONS_OUT").expect("HORIZON_EXTENSIONS_OUT");
    let mut config = horizon_config::RawConfig {
        disabled_extensions: vec!["board".to_string()],
        ..Default::default()
    };
    let grant = horizon_config::RawExtensionGrant {
        fetch: vec!["cdn.agentclientprotocol.com".to_string()],
        start: vec!["npx".to_string()],
    };
    config.grants.extension.insert("agent".to_string(), grant);
    let opened = open_with(Opening {
        extensions: own(),
        config,
        settings_file: Some(PathBuf::from("/home/you/.config/horizon/config.toml")),
        ..Opening::default()
    });
    opened.manage();
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}
