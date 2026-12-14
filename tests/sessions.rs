//! The list of the workspace's sessions (`plugins/sessions`), in a pane
//! of the shell: the sessions by project and in the order their owner
//! would look at them, the keys that move the choice and search, and what
//! the list has the shell do to the chosen one.
//!
//! The extension is the one cargo builds
//! (`./scripts/extensions.sh build`).

use horizon_ui::testing::Driven;
use std::path::{Path, PathBuf};

use horizon::workspace::{Opening, Shell};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{BlitzKeyEvent, KeyState, UiEventData};
use horizon_workspace::types::{Doing, ProgramState, ProgramStatus};
use horizon_workspace::{SessionId, SessionKind, Workspace};
use keyboard_types::{Key, Modifiers, NamedKey};

mod support;
use support::OnTheShell;

struct Opened {
    app: App,
    shell: Shell,
    /// The element the shell's view returned: what the tests look under.
    root: NodeId,
}

/// A shell with the list of sessions, the one extension these use: a
/// test reads only the extensions it uses, as each one read takes a
/// while. (Not the agent's: the agent sessions here are the list's data,
/// with no agent to host them, which would say each is out of reach.)
fn open() -> Opened {
    open_with(Opening::default())
}

/// The same, with the bar at the bottom of the window, which says the
/// keys of what has the focus (`plugins/status-bar`).
fn open_with_the_bar() -> Opened {
    open_with(Opening {
        extensions: vec![
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/wasm32-wasip2/debug/horizon_status_bar_plugin.wasm"),
        ],
        ..Opening::default()
    })
}

fn open_with(opening: Opening) -> Opened {
    let sessions = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/wasm32-wasip2/debug/horizon_sessions_plugin.wasm");
    let mut extensions = vec![sessions];
    extensions.extend(opening.extensions.iter().cloned());
    let (app, shell, root) = support::open_shell(
        1200,
        800,
        Opening {
            extensions,
            ..opening
        },
    );
    let opened = Opened { app, shell, root };
    opened.until("the extensions", || opened.shell.extensions_read());
    opened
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
    /// The text of each element of a class within the list, in document
    /// order.
    fn texts(&self, class: &str) -> Vec<String> {
        let found = self.nodes(class);
        let document = self.app.document();
        let document = document.borrow();
        (found.into_iter())
            .map(|node| document.get_node(node).unwrap().text_content())
            .collect()
    }

    /// A pane of the list, with the keys.
    fn list(&self) {
        let answer = self.shell.control(&ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({ "plugin": "sessions", "directory": "/", "activate": true }),
        }));
        std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
        self.app.run_effects();
        self.app.resolve();
    }

    /// The list over the workspace, as its extension's command puts it
    /// there, with the keys.
    fn manage(&self) {
        let answer = self.shell.control(&ControlRequest::Invoke(Invoke {
            command: "plugin-command".to_string(),
            args: serde_json::json!({ "name": "manage-sessions" }),
        }));
        std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
        self.app.run_effects();
        self.app.resolve();
        assert!(self.managed(), "{:?}", self.shell.modal());
    }

    /// Whether an extension's view is over the workspace.
    fn managed(&self) -> bool {
        matches!(
            self.shell.modal(),
            Some(horizon::workspace::Modal::Extension(_))
        )
    }

    /// The elements of a class within the list, in document order.
    /// What the bar at the bottom of the window says.
    fn bar(&self) -> String {
        let document = self.app.document();
        let document = document.borrow();
        (horizon_ui::testing::find(&self.app, self.root, "status-bar").into_iter())
            .map(|node| document.get_node(node).unwrap().text_content())
            .collect()
    }

    fn nodes(&self, class: &str) -> Vec<NodeId> {
        let lists = horizon_ui::testing::find(&self.app, self.root, "sessions");
        (lists.into_iter())
            .flat_map(|list| horizon_ui::testing::find(&self.app, list, class))
            .collect()
    }

    /// A click, or a right-click, on the middle of the element of the
    /// list's class `class` whose text begins with `text`.
    fn press(&self, class: &str, text: &str, right: bool) {
        let texts = self.texts(class);
        let at = (texts.iter().position(|said| said.starts_with(text)))
            .unwrap_or_else(|| panic!("no {class} {text:?} in {texts:?}"));
        let (x, y) = self.middle(self.nodes(class)[at]);
        match right {
            true => horizon_ui::testing::right_click_at(&self.app, x, y),
            false => horizon_ui::testing::click_at(&self.app, x, y),
        }
        self.app.run_effects();
        self.app.resolve();
        self.app.run_effects();
        self.app.resolve();
    }

    /// [`press`](Self::press) as a window has it: the page is drawn
    /// between the pointer coming over the element, its button going
    /// down, and its button coming up.
    fn press_over_frames(&self, class: &str, text: &str, right: bool) {
        use horizon_ui::testing::{Pointer, pointer_with};
        let texts = self.texts(class);
        let at = (texts.iter().position(|said| said.starts_with(text)))
            .unwrap_or_else(|| panic!("no {class} {text:?} in {texts:?}"));
        let (x, y) = self.middle(self.nodes(class)[at]);
        for step in [Pointer::Move, Pointer::Down, Pointer::Up] {
            pointer_with(&self.app, x, y, step, right);
            for _ in 0..2 {
                self.app.run_effects();
                self.app.resolve();
            }
        }
    }

    /// What the alert dialog asks before a session is ended, wherever it
    /// is: over the workspace, or over the list.
    fn asked(&self) -> Option<String> {
        let found = horizon_ui::testing::find(&self.app, self.root, "alert");
        let document = self.app.document();
        let document = document.borrow();
        (found.first()).map(|alert| document.get_node(*alert).unwrap().text_content())
    }

    /// Whether the alert dialog is over the list rather than over the
    /// workspace.
    fn asked_over_the_list(&self) -> bool {
        !self.nodes("alert").is_empty()
    }

    /// Presses the alert dialog's button saying `label`, and lets what it
    /// did take effect.
    fn answer(&self, label: &str) {
        let button = {
            let alerts = horizon_ui::testing::find(&self.app, self.root, "alert");
            let alert = *alerts.first().expect("an alert dialog");
            let buttons = horizon_ui::testing::find(&self.app, alert, "button");
            let document = self.app.document();
            let document = document.borrow();
            (buttons.into_iter())
                // (Its text is the key that does the same, and its label.)
                .find(|button| {
                    document
                        .get_node(*button)
                        .unwrap()
                        .text_content()
                        .ends_with(label)
                })
                .unwrap_or_else(|| panic!("no button {label:?}"))
        };
        let (x, y) = self.middle(button);
        horizon_ui::testing::click_at(&self.app, x, y);
        for _ in 0..2 {
            self.app.run_effects();
            self.app.resolve();
        }
    }

    /// The titles of the rows, in the order they are drawn.
    fn titles(&self) -> Vec<String> {
        self.texts("title")
    }

    /// The chosen row's title.
    fn chosen(&self) -> Option<String> {
        let chosen = self.texts("selected").into_iter().next()?;
        self.titles()
            .into_iter()
            .find(|title| chosen.starts_with(title.as_str()))
    }

    /// Steps the list's cursor to the row titled `title`: up to the first
    /// row, then down to it.
    fn choose(&self, title: &str) {
        let rows = self.titles().len();
        for _ in 0..rows {
            self.character("k");
        }
        for _ in 0..rows {
            if self.chosen().as_deref() == Some(title) {
                return;
            }
            self.character("j");
        }
        assert_eq!(self.chosen().as_deref(), Some(title));
    }
}

/// A repository and a directory outside one, to work in.
struct Places {
    base: PathBuf,
    letters: PathBuf,
    notes: PathBuf,
}

impl Places {
    fn made(name: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("horizon-sessions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (letters, notes) = (base.join("letters"), base.join("notes"));
        std::fs::create_dir_all(letters.join(".git")).unwrap();
        std::fs::create_dir_all(&notes).unwrap();
        Self {
            base,
            letters,
            notes,
        }
    }
}

impl Drop for Places {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// The sessions a test lists, beside the shell's first terminal: an
/// agent that waits to be allowed something, one derived from it at work,
/// a program that finished unseen, and an agent at rest elsewhere.
struct Made {
    first: SessionId,
    waiting: SessionId,
    derived: SessionId,
    finished: SessionId,
}

/// The icon the session at rest is given: a circle.
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><circle cx="8" cy="8" r="6"/></svg>"#;

fn make(opened: &Opened, places: &Places) -> Made {
    let first = opened.model(|model| model.active_terminal_session_id().unwrap());
    let (waiting, derived) = (SessionId::new(), SessionId::new());
    let (finished, resting) = (SessionId::new(), SessionId::new());
    let (letters, notes) = (places.letters.clone(), places.notes.clone());
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |since| since.as_millis() as u64);
    opened.shell.set_model.update(move |model| {
        model.set_session_derived_title(first, Some("shell"));
        model.set_session_directory(first, letters.clone());
        let mut add =
            |id, kind, title: &str, directory: &Path, doing, detail: Option<&str>, at: u64| {
                model.register_detached_session(kind, id);
                model.set_session_derived_title(id, Some(title));
                model.set_session_directory(id, directory.to_path_buf());
                // (`at` minutes after eight hours ago.)
                let at = now.saturating_sub(8 * 60 * 60_000) + at * 60_000;
                model.set_session_activity(id, Some(doing), detail.map(str::to_string), at);
            };
        // (An agent session's activity as the agent extension reads its
        // status.)
        let agent = |word: &str, app: Option<&str>| {
            Doing::Hosted(horizon_workspace::types::HostedActivity {
                app: app.map(str::to_string),
                icon: None,
                state: word.to_string(),
                attention: match word {
                    "waiting-for-approval" => Some(horizon_workspace::types::Attention::Approval),
                    "paused" => Some(horizon_workspace::types::Attention::Input),
                    "failed" => Some(horizon_workspace::types::Attention::Failed),
                    _ => None,
                },
                working: matches!(word, "running" | "running-a-tool"),
                present: !matches!(word, "loading" | "unavailable" | "terminated"),
                finished: word == "completed",
            })
        };
        add(
            waiting,
            SessionKind::Hosted("agent"),
            "build",
            &letters,
            agent("waiting-for-approval", Some("horizon")),
            Some("Run bash"),
            100,
        );
        add(
            derived,
            SessionKind::Hosted("agent"),
            "tests",
            &letters,
            agent("running", Some("claude")),
            None,
            200,
        );
        let done = Doing::Program(ProgramStatus {
            state: ProgramState::Done,
            blocked_on: None,
            app: Some("codex".to_string()),
        });
        add(
            finished,
            SessionKind::Terminal,
            "measure",
            &letters,
            done,
            None,
            300,
        );
        // (At rest, it is shown by its icon, as its host gives one.)
        let mut rested = agent("completed", None);
        if let Doing::Hosted(hosted) = &mut rested {
            hosted.icon = Some(ICON.to_string());
        }
        add(
            resting,
            SessionKind::Hosted("agent"),
            "wiki",
            &notes,
            rested,
            Some("Updated two pages."),
            400,
        );
        model.set_session_parent(derived, waiting);
        model.mark_session_seen(resting);
    });
    opened.app.run_effects();
    opened.app.resolve();
    Made {
        first,
        waiting,
        derived,
        finished,
    }
}

/// The list moved beside the first terminal, in its tab, as a person
/// moves it, both on the page, the keys the list's: the shell, the
/// places, the sessions, the list's pane and the terminal's.
fn the_list_beside_the_terminal() -> (
    Opened,
    Places,
    Made,
    horizon_workspace::PaneId,
    horizon_workspace::PaneId,
) {
    let (opened, places, made) = listing("cursor");
    let list = opened.model(|model| model.cursor_pane_id().unwrap());
    let terminal = opened.model(|model| model.pane_location_for_session(made.first).unwrap());
    opened.key_with(Key::Character("'".into()), Modifiers::CONTROL);
    opened.character("m");
    opened.key(Key::Named(NamedKey::ArrowDown));
    opened.key(Key::Named(NamedKey::Enter));
    opened.key(Key::Named(NamedKey::Escape));
    assert_eq!(
        opened.model(|model| model.tab_of(list)),
        opened.model(|model| model.tab_of(terminal))
    );
    opened.settle();
    // Opened from the mode, its cursor on the terminal, the list's cursor
    // starts on the terminal's session.
    assert_eq!(opened.chosen().as_deref(), Some("shell"));
    (opened, places, made, list, terminal)
}

impl Opened {
    /// Whether the pane's own element is of `class`.
    fn marked(&self, pane: horizon_workspace::PaneId, class: &str) -> bool {
        let element = self.shell.pane_element(pane).expect("the pane is drawn");
        horizon_ui::testing::find(&self.app, element, class)
            .first()
            .is_some_and(|first| *first == element)
    }

    fn veiled(&self, pane: horizon_workspace::PaneId) -> bool {
        let element = self.shell.pane_element(pane).expect("the pane is drawn");
        !horizon_ui::testing::find(&self.app, element, "veil").is_empty()
    }
}

/// With the focus in the list, on a session no pane shows: every pane but
/// the list's is veiled, as workspace mode veils them, and the cursor is
/// on none.
#[test]
fn on_a_session_no_pane_shows_the_list_veils_every_other_pane() {
    let (opened, _places, _, list, terminal) = the_list_beside_the_terminal();
    opened.choose("build");
    opened.settle();
    assert_eq!(opened.chosen().as_deref(), Some("build"));
    assert!(opened.veiled(terminal) && !opened.veiled(list));
    assert!(!opened.marked(terminal, "cursor"));
    assert!(opened.marked(list, "focused"));
}

/// On the terminal's session: its pane is the cursor's, as in workspace
/// mode. The focus and the keys stay the list's.
#[test]
fn on_a_session_a_pane_shows_that_pane_is_the_cursors() {
    let (opened, _places, _, list, terminal) = the_list_beside_the_terminal();
    opened.choose("build");
    opened.settle();
    for _ in 0..3 {
        opened.key(Key::Named(NamedKey::ArrowDown));
    }
    opened.settle();
    assert_eq!(opened.chosen().as_deref(), Some("shell"));
    assert!(opened.marked(terminal, "cursor"));
    assert!(!opened.veiled(list));
    assert!(opened.marked(list, "focused") && !opened.marked(terminal, "focused"));
}

/// The list in a group on the left, and two terminals side by side in one
/// on the right, the second with the focus: the shell, and the panes and
/// sessions of the two.
fn the_list_and_two_terminals() -> (
    Opened,
    horizon_workspace::PaneId,
    horizon_workspace::SessionId,
) {
    use horizon_workspace::Side;
    let config = horizon_config::parse(
        r#"
        startup_layout = "two"
        [layouts.two]
        split = "horizontal"
        children = [
          { tabs = [ { view = "sessions" } ] },
          { workspace = true },
        ]
        "#,
    )
    .unwrap();
    let opened = open_with(Opening {
        config,
        ..Opening::default()
    });
    opened.until("the layout", || {
        opened.model(|model| model.all_pane_ids().len()) == 2 && opened.titles().len() == 1
    });
    let first = opened.model(|model| {
        model.pane_location_for_session(model.active_terminal_session_id().expect("the terminal"))
    });
    let first = first.expect("its pane");
    let second = opened.shell.set_model.try_update(|model| {
        model.activate_pane(first);
        model.split_cursor_with_new_session(SessionKind::Terminal, Side::Right, true)
    });
    let second = second.expect("the model");
    opened.until("the second terminal", || opened.titles().len() == 2);
    opened.settle();
    (opened, first, second)
}

/// The focus on the second terminal, and on the first: the list's cursor
/// is on the session of the one with it.
#[test]
fn the_lists_cursor_follows_the_focus() {
    let (opened, first, _) = the_list_and_two_terminals();
    assert_eq!(opened.chosen().as_deref(), Some("Terminal #2"));
    opened.shell.set_model.update(|model| {
        model.activate_pane(first);
    });
    opened.settle();
    assert_eq!(opened.chosen().as_deref(), Some("Terminal #1"));
}

/// In workspace mode, the list's cursor follows the mode's, and the focus
/// stays where it was.
#[test]
fn in_workspace_mode_the_lists_cursor_follows_the_modes() {
    use horizon_workspace::Direction;
    let (opened, first, second) = the_list_and_two_terminals();
    opened.shell.set_model.update(|model| {
        model.activate_pane(first);
    });
    opened.settle();
    (opened.shell.set_model).update(Workspace::enter_workspace_mode);
    opened.settle();
    (opened.shell.set_model).update(|model| model.move_cursor(Direction::Right));
    opened.settle();
    assert_eq!(
        opened.model(|model| model.cursor_session_id()),
        Some(second)
    );
    assert_eq!(opened.chosen().as_deref(), Some("Terminal #2"));
    assert_ne!(
        opened.model(|model| model.active_session_id()),
        Some(second)
    );
}

/// The mode's cursor on the list's own pane, which shows no session: the
/// list's cursor stays where it was.
#[test]
fn on_the_lists_own_pane_the_lists_cursor_stays() {
    use horizon_workspace::Direction;
    let (opened, first, _) = the_list_and_two_terminals();
    opened.shell.set_model.update(|model| {
        model.activate_pane(first);
    });
    opened.settle();
    (opened.shell.set_model).update(Workspace::enter_workspace_mode);
    opened.settle();
    assert_eq!(opened.chosen().as_deref(), Some("Terminal #1"));
    (opened.shell.set_model).update(|model| model.move_cursor(Direction::Left));
    opened.settle();
    assert_eq!(opened.model(|model| model.cursor_session_id()), None);
    assert_eq!(opened.chosen().as_deref(), Some("Terminal #1"));
}

#[test]
fn the_chosen_sessions_tab_in_another_group_is_shown() {
    // The list in a group on the left, the terminal in one on the right,
    // with a second terminal shown over it.
    let config = horizon_config::parse(
        r#"
        startup_layout = "two"
        [layouts.two]
        split = "horizontal"
        children = [
          { tabs = [ { view = "sessions" } ] },
          { workspace = true },
        ]
        "#,
    )
    .unwrap();
    let opened = open_with(Opening {
        config,
        ..Opening::default()
    });
    opened.until("the layout", || {
        opened.model(|model| model.all_pane_ids().len()) == 2 && opened.titles().len() == 1
    });
    let terminal = opened.model(|model| {
        model.pane_location_for_session(model.active_terminal_session_id().expect("the terminal"))
    });
    let terminal = terminal.expect("its pane");
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text: None,
        key: Key::Character("'".into()),
        code: keyboard_types::Code::Unidentified,
        modifiers: Modifiers::CONTROL,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
    opened.shell.set_model.update(|model| {
        model.commit_workspace_mode_to(terminal);
    });
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text: None,
        key: Key::Character("'".into()),
        code: keyboard_types::Code::Unidentified,
        modifiers: Modifiers::CONTROL,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
    opened.character("t");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the second terminal", || opened.titles().len() == 2);
    let visible = || {
        opened.model(|model| {
            (model.visible_panes().iter())
                .map(|pane| pane.id)
                .collect::<Vec<_>>()
        })
    };
    let hidden = *(opened.model(|model| model.all_pane_ids()).iter())
        .find(|pane| !visible().contains(pane))
        .expect("a terminal in a tab not shown");
    let list = (visible().into_iter())
        .find(|pane| opened.model(|model| model.group_of(*pane) != model.group_of(hidden)))
        .expect("the list");
    // The keys the list's, as workspace mode gives them.
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text: None,
        key: Key::Character("'".into()),
        code: keyboard_types::Code::Unidentified,
        modifiers: Modifiers::CONTROL,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
    opened
        .shell
        .set_model
        .update(|model| model.commit_workspace_mode_to(list));
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text: None,
        key: Key::Character("'".into()),
        code: keyboard_types::Code::Unidentified,
        modifiers: Modifiers::CONTROL,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
    opened.key(Key::Named(NamedKey::Escape));
    let settle = || {
        for _ in 0..3 {
            opened.app.run_effects();
            opened.app.resolve();
        }
    };
    settle();
    // The list's cursor followed the focus to the second terminal. Moved
    // to the terminal not shown: its tab, in the other group, is shown,
    // and the list stays.
    assert_eq!(opened.chosen().as_deref(), Some("Terminal #2"));
    opened.choose("Terminal #1");
    settle();
    assert!(visible().contains(&hidden));
    assert!(visible().contains(&list));
    settle();
    let element = opened.shell.pane_element(hidden).expect("drawn");
    let marked = horizon_ui::testing::find(&opened.app, element, "cursor");
    assert_eq!(marked.first(), Some(&element));
}

#[test]
fn over_the_workspace_in_the_mode_the_lists_cursor_is_the_one_shown() {
    let opened = open();
    let places = Places::made("over-mode");
    let made = make(&opened, &places);
    let terminal = opened.model(|model| model.pane_location_for_session(made.first).unwrap());
    let element = opened
        .shell
        .pane_element(terminal)
        .expect("the terminal is drawn");
    let cursor =
        || horizon_ui::testing::find(&opened.app, element, "cursor").first() == Some(&element);
    let settle = || {
        for _ in 0..3 {
            opened.app.run_effects();
            opened.app.resolve();
        }
    };
    // In the mode, its cursor on the terminal.
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text: None,
        key: Key::Character("'".into()),
        code: keyboard_types::Code::Unidentified,
        modifiers: Modifiers::CONTROL,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
    settle();
    assert!(cursor());
    // The list over the workspace, still in the mode: its cursor starts
    // on the session of the mode's, the terminal's.
    opened.manage();
    settle();
    assert!(opened.model(Workspace::is_workspace_mode_active));
    assert_eq!(opened.chosen().as_deref(), Some("shell"));
    assert!(cursor());
    // On a session no pane shows, the list's is the one shown, on no
    // pane.
    opened.key(Key::Named(NamedKey::ArrowUp));
    settle();
    assert_eq!(opened.chosen().as_deref(), Some("measure"));
    assert!(!cursor());
    opened.key(Key::Named(NamedKey::Escape));
    settle();
    assert!(!opened.managed());
    assert!(cursor());
}

/// The list in a pane over the sessions [`make`] makes, its five rows
/// drawn, with the keys: the shell, the places and the sessions.
fn listing(name: &str) -> (Opened, Places, Made) {
    let opened = open();
    let places = Places::made(name);
    let made = make(&opened, &places);
    opened.list();
    opened.until("the rows", || opened.titles().len() == 5);
    (opened, places, made)
}

/// A project's sessions under its name: what waits on its owner, with what
/// was derived from it under it, then what finished unseen, then what
/// rests. Another project's after them.
#[test]
fn the_sessions_are_listed_by_project_with_what_waits_first() {
    let (opened, _places, _) = listing("listed");
    assert_eq!(
        opened.titles(),
        ["build", "tests", "measure", "shell", "wiki"]
    );
    let bands = opened.texts("band");
    assert!(
        bands[0].starts_with("letters") && bands[0].ends_with('4'),
        "{bands:?}"
    );
    assert!(bands[1].ends_with("notes1"), "{bands:?}");
}

/// Each row says what its session is and does, and its state: its title
/// and since when, and under it its kind, state and words.
#[test]
fn each_row_says_what_its_session_is_and_does() {
    let (opened, _places, _) = listing("rows");
    let rows = opened.texts("label");
    assert!(
        rows[0].starts_with("build") && rows[0].ends_with("horizon · approval · Run bash"),
        "{rows:?}"
    );
    assert!(rows[1].ends_with("claude · working"), "{rows:?}");
    assert!(
        rows[2].contains("codex") && rows[2].contains("unseen"),
        "{rows:?}"
    );
    assert!(
        rows[4].starts_with("wiki") && rows[4].ends_with("agent · Updated two pages."),
        "{rows:?}"
    );
    // (A terminal whose program says nothing has no state to be in since.)
    assert_eq!(rows[3], "shellterminal");
}

/// A session is shown by its kind's icon, or by the one its host gives
/// where it gives one, whatever it is doing; its state by a badge on the
/// icon's corner, in the state's color, turning while it is at work.
#[test]
fn a_row_is_shown_by_its_kinds_icon_with_its_state_on_the_corner() {
    let (opened, _places, _) = listing("icons");
    let leads = opened.nodes("lead");
    // What a lead draws: its shapes (a path by what it draws), and its
    // badge's classes.
    let drawn = |lead: NodeId| -> (Vec<String>, Vec<String>) {
        let document = opened.app.document();
        let document = document.borrow();
        let (mut shapes, mut badge) = (Vec::new(), Vec::new());
        let mut next = vec![lead];
        while let Some(id) = next.pop() {
            let node = document.get_node(id).unwrap();
            if let Some(element) = node.element_data() {
                let attr = |name: &str| element.attr(horizon_ui::blitz_dom::LocalName::from(name));
                let classes: Vec<String> = (attr("class").unwrap_or_default().split_whitespace())
                    .filter_map(|class| class.split("--").next())
                    .map(str::to_string)
                    .collect();
                match element.name.local.as_ref() {
                    "path" => shapes.push(format!("path {}", attr("d").unwrap_or_default())),
                    "circle" => shapes.push("circle".to_string()),
                    _ if classes.iter().any(|class| class == "badge") => badge = classes,
                    _ => {}
                }
            }
            next.extend(node.children.iter().rev());
        }
        badge.retain(|class| class != "badge");
        (shapes, badge)
    };
    // (Each row has a lead on its first line and an empty one under it.)
    let firsts: Vec<_> = (leads.iter().step_by(2)).map(|lead| drawn(*lead)).collect();
    let [build, tests, measure, shell, wiki] = &firsts[..] else {
        panic!("{firsts:?}")
    };
    // Two agents, a terminal at rest and one whose program finished, by
    // their kinds' icons; an agent at rest by the circle its host gives.
    assert_eq!(build.0, tests.0);
    assert_eq!(measure.0, shell.0);
    assert_ne!(build.0, measure.0);
    assert_eq!(wiki.0, ["circle"]);
    let badges: Vec<&Vec<String>> = firsts.iter().map(|(_, badge)| badge).collect();
    assert_eq!(
        badges,
        [
            &vec!["warning".to_string()],
            &vec!["info".to_string(), "turning".to_string()],
            &vec!["accent".to_string()],
            &vec![],
            &vec![],
        ]
    );
}

#[test]
fn a_row_is_as_tall_whatever_its_session_is_doing_or_says() {
    let (opened, _places, _) = listing("heights");
    let tall: Vec<i64> = (opened.nodes("row").into_iter())
        .map(|row| opened.bounds(row).3.round() as i64)
        .collect();
    assert!(tall.iter().all(|height| *height == tall[0]), "{tall:?}");
}

#[test]
fn the_lists_cursor_starts_on_the_session_the_focus_was_on() {
    let (opened, _places, _) = listing("cursor");
    assert_eq!(opened.chosen().as_deref(), Some("shell"));
}

/// The keys: a step, and the next that waits, round the list; up at the
/// top stays.
#[test]
fn the_keys_step_and_go_to_the_next_that_waits_round_the_list() {
    let (opened, _places, _) = listing("keys");
    opened.choose("build");
    opened.character("j");
    assert_eq!(opened.chosen().as_deref(), Some("tests"));
    opened.character("n");
    assert_eq!(opened.chosen().as_deref(), Some("measure"));
    opened.character("n");
    assert_eq!(opened.chosen().as_deref(), Some("build"));
    opened.key(Key::Named(NamedKey::ArrowUp));
    assert_eq!(opened.chosen().as_deref(), Some("build"));
}

/// A search is typed after `/`, and finds by what a row says. Escape
/// takes it back.
#[test]
fn a_search_finds_by_what_a_row_says_and_escape_takes_it_back() {
    let (opened, _places, _) = listing("search");
    opened.character("/");
    opened.until("the field", || !opened.texts("search").is_empty());
    opened.commit("codex");
    opened.until("the one found", || opened.titles() == ["measure"]);
    opened.key(Key::Named(NamedKey::Escape));
    opened.until("all of them", || opened.titles().len() == 5);
}

/// A session found stays under what it was derived from, and Enter keeps
/// what was found.
#[test]
fn a_session_found_stays_under_what_it_was_derived_from() {
    let (opened, _places, _) = listing("derived");
    opened.character("/");
    opened.until("the field", || !opened.texts("search").is_empty());
    opened.commit("claude working");
    opened.until("the one found", || opened.titles() == ["build", "tests"]);
    opened.key(Key::Named(NamedKey::Enter));
    assert_eq!(opened.titles(), ["build", "tests"]);
}

/// The model changes: the list follows it. Looked at, what finished is at
/// rest, and goes below what still works.
#[test]
fn the_list_follows_the_model_as_it_changes() {
    let (opened, _places, made) = listing("follows");
    (opened.shell.set_model).update(|model| _ = model.mark_session_seen(made.finished));
    opened.until("the order", || {
        opened.titles() == ["build", "tests", "measure", "shell", "wiki"]
            && !opened.texts("label")[2].contains("unseen")
    });
}

/// The list in a pane, with the window's bar, over the sessions [`make`]
/// makes.
fn listing_with_the_bar(name: &str) -> (Opened, Places, Made) {
    let opened = open_with_the_bar();
    let places = Places::made(name);
    let made = make(&opened, &places);
    opened.list();
    opened.until("the rows", || opened.titles().len() == 5);
    (opened, places, made)
}

impl Opened {
    /// Once the question asked is there, what it asks.
    fn question(&self) -> String {
        self.until("the question", || self.asked().is_some());
        self.asked().unwrap_or_default()
    }
}

/// `X` on a session with what was derived from it: asked in a dialog over
/// the whole workspace -- the pane is narrow -- its keys, and none of the
/// list's behind it, in the bar; kept on Escape.
#[test]
fn ending_a_session_with_what_derives_from_it_is_asked_over_the_workspace() {
    let (opened, _places, made) = listing_with_the_bar("ended-asked");
    opened.choose("build");
    opened.character("X");
    let asked = opened.question();
    assert!(
        asked.starts_with("Terminate “build” and the 1 derived from it?It ends what runs in them."),
        "{asked}"
    );
    assert!(!opened.asked_over_the_list());
    opened.until("the dialog's keys in the bar", || {
        opened.bar() == "yterminateenteranswertabswitchesckeep"
    });
    opened.key(Key::Named(NamedKey::Escape));
    opened.until("the question gone", || opened.asked().is_none());
    assert!(opened.has(made.waiting) && opened.has(made.derived));
}

/// One session: asked, and ended on `y`. The choice goes to what took its
/// place.
#[test]
fn a_session_is_ended_on_y_and_the_choice_goes_to_what_took_its_place() {
    let (opened, _places, made) = listing_with_the_bar("ended-one");
    opened.choose("tests");
    opened.character("x");
    let asked = opened.question();
    assert!(
        asked.starts_with("Terminate “tests”?It ends what runs in it."),
        "{asked}"
    );
    opened.character("y");
    opened.until("the session ended", || !opened.has(made.derived));
    opened.until("the rows", || {
        opened.titles() == ["build", "measure", "shell", "wiki"]
    });
    assert_eq!(opened.chosen().as_deref(), Some("measure"));
    assert!(opened.has(made.waiting));
}

/// With nothing derived from it, `X` ends the one.
#[test]
fn x_with_nothing_derived_ends_the_one() {
    let (opened, _places, made) = listing_with_the_bar("ended-alone");
    opened.choose("tests");
    opened.character("x");
    opened.question();
    opened.character("y");
    opened.until("the session ended", || !opened.has(made.derived));
    opened.until("the question gone", || opened.asked().is_none());
    opened.choose("build");
    opened.character("X");
    let asked = opened.question();
    assert!(
        asked.starts_with("Terminate “build”?It ends what runs in it."),
        "{asked}"
    );
    opened.character("y");
    opened.until("the session ended", || !opened.has(made.waiting));
}

/// `t`: a terminal where the chosen session works, in a tab of its own.
#[test]
fn a_terminal_is_opened_where_the_chosen_session_works() {
    let (opened, _places, _) = listing("terminal");
    opened.choose("build");
    let tabs = opened.model(Workspace::tab_count);
    opened.character("t");
    opened.until("the terminal", || {
        opened.model(Workspace::tab_count) == tabs + 1
    });
}

/// Enter on a session no pane shows puts it in a pane beside the list's,
/// with the keys, and the list is still there.
#[test]
fn the_chosen_session_is_gone_to_beside_the_list() {
    let (opened, _places, made) = listing("gone-to");
    let shown = |session: SessionId| {
        opened.model(|model| model.pane_location_for_session(session).is_some())
    };
    assert!(!shown(made.finished));
    opened.choose("measure");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the session's pane", || shown(made.finished));
    assert_eq!(
        opened.model(Workspace::active_session_id),
        Some(made.finished)
    );
    assert_eq!(opened.titles().len(), 5);
}

impl Opened {
    /// `tests`, derived from `build`, ended from its row's `⋯` menu and
    /// the dialog's button: the five rows are four.
    fn end_tests_by_its_menu(&self, made: &Made) {
        let triggers = self.nodes("trigger");
        let (x, y) = self.middle(triggers[1]);
        horizon_ui::testing::click_at(&self.app, x, y);
        self.settle();
        assert_eq!(self.texts("item").len(), 3);
        self.press("item", "Terminate", false);
        self.until("the question", || self.asked().is_some());
        self.answer("Terminate");
        self.until("the session ended", || !self.has(made.derived));
        self.until("the rows", || self.titles().len() == 4);
    }
}

/// A right-click on a row chooses it and opens its menu: what can be done
/// to it, each with its key. "With derived" is offered where some are
/// derived from it.
#[test]
fn a_right_click_on_a_row_chooses_it_and_opens_its_menu() {
    let (opened, _places, _) = listing("menu");
    opened.press("title", "tests", true);
    assert_eq!(opened.chosen().as_deref(), Some("tests"));
    assert_eq!(
        opened.texts("item"),
        ["Go toEnter", "Open a terminal theret", "Terminatex"]
    );
    opened.press("title", "build", true);
    assert_eq!(opened.chosen().as_deref(), Some("build"));
    assert_eq!(opened.texts("item").len(), 4);
}

/// An item does what its key does: asked, and kept with the dialog's
/// button.
#[test]
fn a_menus_item_does_what_its_key_does() {
    let (opened, _places, made) = listing("item");
    opened.press("title", "build", true);
    opened.press("item", "Terminate with derived", false);
    assert!(opened.texts("item").is_empty());
    opened.until("the question", || opened.asked().is_some());
    let asked = opened.asked().unwrap_or_default();
    assert!(
        asked.starts_with("Terminate “build” and the 1 derived from it?"),
        "{asked}"
    );
    opened.answer("Keep");
    opened.until("the question gone", || opened.asked().is_none());
    assert!(opened.has(made.waiting) && opened.has(made.derived));
}

/// A row's `⋯` opens the same menu, and a session is ended with the
/// dialog's button.
#[test]
fn a_rows_menu_button_opens_its_menu_and_ends_its_session() {
    let (opened, _places, made) = listing("trigger");
    opened.press("title", "tests", true);
    opened.key(Key::Named(NamedKey::Escape));
    assert!(opened.texts("item").is_empty());
    opened.end_tests_by_its_menu(&made);
}

/// The cursor on what took an ended session's place, and the next that
/// waits round the list from there.
#[test]
fn an_ended_sessions_place_has_the_cursor() {
    let (opened, _places, made) = listing("ended-place");
    opened.press("title", "tests", true);
    opened.key(Key::Named(NamedKey::Escape));
    opened.end_tests_by_its_menu(&made);
    assert_eq!(opened.chosen().as_deref(), Some("measure"));
    opened.character("n");
    assert_eq!(opened.chosen().as_deref(), Some("build"));
}

/// A click on a row goes to its session.
#[test]
fn a_click_on_a_row_goes_to_its_session() {
    let (opened, _places, made) = listing("click");
    assert!(!opened.model(|model| model.pane_location_for_session(made.finished).is_some()));
    opened.press("title", "measure", false);
    opened.until("the session's pane", || {
        opened.model(Workspace::active_session_id) == Some(made.finished)
    });
}

#[test]
fn a_session_is_ended_with_the_pointer_as_a_window_has_it() {
    let opened = open();
    let places = Places::made("frames");
    let made = make(&opened, &places);
    opened.list();
    opened.until("the rows", || opened.titles().len() == 5);
    let has = |session: SessionId| opened.model(|model| model.session_kind(session).is_some());

    // (The page drawn between a button going down and coming up, the menu
    // is still there for the click, and the row under it hears none.)
    opened.press_over_frames("title", "tests", true);
    assert_eq!(opened.texts("item").len(), 3);
    opened.press_over_frames("item", "Terminate", false);
    opened.until("the question", || opened.asked().is_some());
    assert!(opened.asked().unwrap().starts_with("Terminate “tests”?"));
    opened.answer("Terminate");
    opened.until("the session ended", || !has(made.derived));
}

/// The list over the workspace, as `Manage Sessions` puts it there, over
/// the sessions [`make`] makes, with the window's bar: the shell, the
/// places and the sessions. It has the keys.
fn managing(name: &str) -> (Opened, Places, Made) {
    let opened = open_with_the_bar();
    let places = Places::made(name);
    let made = make(&opened, &places);
    opened.manage_laid_out();
    (opened, places, made)
}

impl Opened {
    /// The list over the workspace, its rows there and laid out, with the
    /// keys.
    fn manage_laid_out(&self) {
        self.manage();
        self.until("the rows", || self.titles().len() >= 4);
        self.settle();
    }

    /// Once the list over the workspace is left.
    fn left(&self) {
        self.until("the list left", || {
            !self.managed() && self.titles().is_empty()
        });
    }

    fn has(&self, session: SessionId) -> bool {
        self.model(|model| model.session_kind(session).is_some())
    }
}

/// The session manager is the list over the workspace, as large as the
/// shell's lists over the workspace are.
#[test]
fn the_session_manager_is_the_list_over_the_workspace() {
    let (opened, _places, _) = managing("managed");
    assert_eq!(
        opened.titles(),
        ["build", "tests", "measure", "shell", "wiki"]
    );
    let over = horizon_ui::testing::find_one(&opened.app, opened.root, "over");
    let (_, _, width, height) = opened.bounds(over);
    assert_eq!(width, 560.);
    assert!(height <= 400., "{height}");
}

/// The bar says the list's keys, and what leaves it.
#[test]
fn the_session_managers_keys_are_in_the_bar() {
    let (opened, _places, _) = managing("managed-keys");
    opened.until("the list's keys in the bar", || {
        let bar = opened.bar();
        bar.starts_with("j/kmove") && bar.ends_with("escclose")
    });
}

#[test]
fn the_session_managers_cursor_starts_on_the_session_with_the_focus() {
    let (opened, _places, _) = managing("managed-cursor");
    assert_eq!(opened.chosen().as_deref(), Some("shell"));
}

/// A session is ended after a question asked over the list itself, which
/// is over the workspace already, and the list stays.
#[test]
fn a_session_ended_from_the_session_manager_is_asked_over_it_and_it_stays() {
    let (opened, _places, made) = managing("managed-ended");
    opened.choose("tests");
    opened.character("x");
    opened.until("the question", || opened.asked().is_some());
    assert!(opened.asked_over_the_list());
    opened.character("y");
    opened.until("the session ended", || !opened.has(made.derived));
    assert!(opened.managed());
    opened.until("the question gone", || opened.asked().is_none());
    opened.until("the rows", || opened.titles().len() == 4);
}

/// Gone to, a session no pane shows is in a pane beside the active one,
/// and the list is left, with what carried the command out.
#[test]
fn a_session_gone_to_from_the_session_manager_is_beside_the_active_pane() {
    let (opened, _places, made) = managing("managed-gone-to");
    let panes = || opened.model(|model| model.all_pane_ids().len());
    assert_eq!(panes(), 1);
    opened.choose("measure");
    opened.key(Key::Named(NamedKey::Enter));
    opened.left();
    assert_eq!(panes(), 2);
    assert_eq!(
        opened.model(Workspace::active_session_id),
        Some(made.finished)
    );
    opened.until("let go of", || !opened.shell.running("sessions"));
}

/// Escape leaves the list, a search under way or not: the keys go back to
/// the pane that had them.
#[test]
fn escape_leaves_the_session_manager_with_a_search_under_way() {
    let (opened, _places, made) = managing("managed-escape");
    opened.character("/");
    opened.until("the field", || !opened.texts("search").is_empty());
    opened.commit("measure");
    opened.until("the one found", || opened.titles() == ["measure"]);
    opened.key(Key::Named(NamedKey::Escape));
    opened.left();
    assert_eq!(opened.model(Workspace::active_session_id), Some(made.first));
}

/// Asked for again, the list is as it is first shown.
#[test]
fn the_session_manager_asked_for_again_is_as_it_is_first_shown() {
    let (opened, _places, _) = managing("managed-again");
    opened.character("/");
    opened.until("the field", || !opened.texts("search").is_empty());
    opened.commit("measure");
    opened.until("the one found", || opened.titles() == ["measure"]);
    opened.key(Key::Named(NamedKey::Escape));
    opened.left();
    opened.manage_laid_out();
    assert_eq!(opened.titles().len(), 5);
    assert!(opened.texts("search").is_empty());
}

/// Escape with a question asked answers the question, and the list stays;
/// so does a press beside the dialog.
#[test]
fn escape_or_a_press_beside_the_question_answers_it_and_the_session_manager_stays() {
    let (opened, _places, _) = managing("managed-question");
    opened.character("x");
    opened.until("the question", || opened.asked().is_some());
    opened.key(Key::Named(NamedKey::Escape));
    assert!(opened.managed());
    opened.until("the question gone", || opened.asked().is_none());
    opened.character("x");
    opened.until("the question", || opened.asked().is_some());
    // (Below the dialog, which is at the top of what it is over.)
    let over = opened.nodes("dialog-over")[0];
    let (x, y) = opened.middle(over);
    horizon_ui::testing::click_at(&opened.app, x, y + 100.);
    opened.settle();
    opened.until("the question gone", || opened.asked().is_none());
    assert!(opened.managed());
}

/// A terminal opened where a session works leaves the list too.
#[test]
fn a_terminal_opened_from_the_session_manager_leaves_it() {
    let (opened, _places, _) = managing("managed-terminal");
    let tabs = opened.model(Workspace::tab_count);
    opened.character("t");
    opened.left();
    assert_eq!(opened.model(Workspace::tab_count), tabs + 1);
}

/// What a view follows of the workspace is a stream it holds while it is
/// there: the list over the workspace lets go of its as it is left, while
/// the list in a pane, of the same instance, keeps its.
#[test]
fn a_view_lets_go_of_the_workspace_as_it_goes() {
    let opened = open();
    opened.list();
    opened.until("the list", || opened.shell.workspace_followers() > 0);
    let listed = opened.shell.workspace_followers();
    opened.manage();
    opened.until("the list over the workspace", || {
        opened.shell.workspace_followers() > listed
    });
    opened.app.run_effects();
    opened.app.resolve();
    opened.key(Key::Named(NamedKey::Escape));
    opened.until("its stream let go of", || {
        !opened.managed() && opened.shell.workspace_followers() == listed
    });
    assert!(opened.shell.running("sessions"));
}

/// A configuration with the list of sessions kept on the left, put in at
/// startup, and a layout of one view and no place for the workspace.
fn with_layouts() -> Opening {
    let config = horizon_config::parse(
        r#"
        startup_layout = "sidebar"

        [layouts.sidebar]
        split = "horizontal"
        children = [
          { weight = 1, view = "sessions" },
          { weight = 3, workspace = true },
        ]

        [layouts.alone]
        view = "sessions"

        [layouts.wrong]
        view = "terminal"
        "#,
    )
    .expect("a configuration");
    Opening {
        config,
        ..Opening::default()
    }
}

/// The panes showing the list of sessions.
fn lists(opened: &Opened) -> Vec<horizon_workspace::PaneId> {
    opened.model(|model| {
        (model.all_pane_ids().into_iter())
            .filter(|pane| {
                (model.pane_plugin(*pane)).is_some_and(|plugin| plugin.name == "sessions")
            })
            .collect()
    })
}

/// The shell over [`with_layouts`], its startup layout put in once the
/// list's extension is read: the shell, the terminal's pane and the
/// list's.
fn the_startup_layout() -> (Opened, horizon_workspace::PaneId, horizon_workspace::PaneId) {
    let opened = open_with(with_layouts());
    let terminal = opened.model(|model| model.cursor_pane_id().expect("a pane"));
    opened.until("the list", || lists(&opened).len() == 1);
    opened.settle();
    let list = lists(&opened)[0];
    (opened, terminal, list)
}

impl Opened {
    /// The layout `name` put in, from the palette's Apply Layout.
    fn apply(&self, name: &str) {
        (self.shell).execute(horizon_workspace::commands::CommandId::ApplyLayout);
        self.settle();
        self.commit(name);
        self.key(Key::Named(NamedKey::Enter));
        self.settle();
    }
}

/// The startup layout puts the list on the left, the workspace as it was
/// on its right, and the keys where they were.
#[test]
fn the_startup_layout_puts_the_list_left_of_the_workspace_once_it_is_read() {
    let (opened, terminal, list) = the_startup_layout();
    let (first, weights) = opened.model(|model| match model.layout() {
        horizon_workspace::types::LayoutNode::Split { children, .. } => (
            children[0].node.first_key(),
            children
                .iter()
                .map(|child| child.weight)
                .collect::<Vec<_>>(),
        ),
        _ => panic!("expected the list beside the workspace"),
    });
    assert_eq!(first, horizon_workspace::types::NodeKey::Pane(list));
    assert_eq!(weights, vec![1.0, 3.0]);
    assert!(opened.model(|model| model.is_active_pane(terminal)));
    opened.until("the rows", || !opened.titles().is_empty());
}

/// Put in again from the palette, a layout changes nothing, and makes no
/// second list.
#[test]
fn a_layout_put_in_again_changes_nothing() {
    let (opened, terminal, list) = the_startup_layout();
    opened.apply("sidebar");
    assert_eq!(lists(&opened), vec![list]);
    assert!(opened.model(|model| model.is_active_pane(terminal)));
}

/// A layout that is not well formed for one changes nothing.
#[test]
fn a_layout_not_well_formed_changes_nothing() {
    let (opened, terminal, list) = the_startup_layout();
    opened.apply("wrong");
    assert_eq!(lists(&opened), vec![list]);
    assert!(opened.model(|model| model.is_active_pane(terminal)));
}

/// A layout with no place for the workspace closes its panes; their
/// sessions stay, detached.
#[test]
fn a_layout_with_no_place_for_the_workspace_closes_its_panes() {
    let (opened, _, list) = the_startup_layout();
    let sessions = opened.model(|model| model.session_summaries().len());
    opened.apply("alone");
    assert_eq!(
        opened.model(|model| model.all_pane_ids()),
        std::collections::HashSet::from([list])
    );
    assert_eq!(
        opened.model(|model| model.session_summaries().len()),
        sessions
    );
    assert_eq!(opened.model(Workspace::detached_session_count), 1);
}

#[test]
fn a_working_sessions_badge_turns() {
    let opened = open();
    let places = Places::made("turning");
    let _made = make(&opened, &places);
    opened.list();
    opened.until("the rows", || opened.titles().len() == 5);
    // Only the session at work, "tests", has a badge that turns.
    let turning = horizon_ui::testing::find(&opened.app, opened.root, "turning");
    assert_eq!(turning.len(), 1);
    let rows = opened.nodes("row");
    let within =
        |row: NodeId| horizon_ui::testing::find(&opened.app, row, "turning").contains(&turning[0]);
    assert!(within(rows[1]), "the badge is not on the row of \"tests\"");
    // Turned a quarter in a quarter of a second.
    let transform = |seconds: f64| {
        opened.app.resolve_at(seconds);
        let document = opened.app.document();
        let document = document.borrow();
        let node = document.get_node(turning[0]).expect("the badge");
        let styles = node.primary_styles().expect("its style");
        format!("{:?}", styles.get_box().transform)
    };
    assert_eq!(transform(0.0), "GenericTransform([Rotate(Angle(0.0))])");
    assert_eq!(transform(0.25), "GenericTransform([Rotate(Angle(90.0))])");
}

/// Paints the list in a pane, in this machine's theme, to the file
/// `HORIZON_SESSIONS_OUT` names (a PPM): a picture for a person to look
/// at. With `HORIZON_SESSIONS_ASK` set, as it asks before it ends a
/// session; with `HORIZON_SESSIONS_MODAL`, as the session manager shows
/// it. Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_SESSIONS_OUT"]
fn paint_the_list() {
    let out = std::env::var("HORIZON_SESSIONS_OUT").expect("HORIZON_SESSIONS_OUT");
    let opened = open_with(Opening {
        config: horizon_config::load().clone(),
        ..Opening::default()
    });
    let places = Places::made("painted");
    make(&opened, &places);
    match std::env::var_os("HORIZON_SESSIONS_MODAL") {
        Some(_) => opened.manage(),
        None => opened.list(),
    }
    opened.app.run_effects();
    opened.app.resolve();
    opened.until("the rows", || opened.titles().len() == 5);
    if std::env::var_os("HORIZON_SESSIONS_ASK").is_some() {
        opened.character("X");
        opened.until("the question", || opened.asked().is_some());
    }
    menu_if_asked(&opened);
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}

/// For a picture: the menu of the row `HORIZON_SESSIONS_MENU` names
/// opened by a right-click, where it names one.
fn menu_if_asked(opened: &Opened) {
    if let Ok(title) = std::env::var("HORIZON_SESSIONS_MENU") {
        opened.press("title", &title, true);
        opened.until("the menu", || !opened.texts("item").is_empty());
        if let Ok(item) = std::env::var("HORIZON_SESSIONS_ITEM") {
            opened.press_over_frames("item", &item, false);
            opened.until("the question", || opened.asked().is_some());
        }
    }
}

/// The list on the left of the tab group, put there from the group's
/// strip, over the sessions [`make`] makes, with the keys: the shell, the
/// places, the sessions and the list's pane.
fn the_list_left_of_the_group() -> (Opened, Places, Made, horizon_workspace::PaneId) {
    use horizon_workspace::{PluginPane, Side};
    let opened = open();
    let places = Places::made("left");
    let made = make(&opened, &places);
    opened.shell.set_model.update(|model| {
        model.enter_workspace_mode();
        model.move_cursor(horizon_workspace::Direction::Up);
    });
    opened.shell.create_plugin(
        PluginPane {
            name: "sessions".to_string(),
            title: "Sessions".to_string(),
            state: serde_json::Value::Null,
        },
        horizon::workspace::Placement::Split(Side::Left),
    );
    opened.settle();
    opened.until("the rows", || opened.titles().len() == 5);
    let list = opened.model(|model| model.cursor_pane_id().expect("the list has the keys"));
    // (Laid out, the list has the keys.)
    opened.settle();
    assert_eq!(opened.beside_the_group(), 2);
    (opened, places, made, list)
}

impl Opened {
    /// How many are side by side at the top of the workspace.
    fn beside_the_group(&self) -> usize {
        self.model(|model| match model.layout() {
            horizon_workspace::types::LayoutNode::Split { children, .. } => children.len(),
            _ => 0,
        })
    }
}

/// Enter on a session no pane shows: its pane is in the group, and the
/// list keeps its place.
#[test]
fn a_session_gone_to_from_the_list_left_of_the_group_is_in_the_group() {
    let (opened, _places, made, list) = the_list_left_of_the_group();
    opened.choose("measure");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the session's pane", || {
        opened.model(|model| model.pane_location_for_session(made.finished).is_some())
    });
    assert_eq!(opened.beside_the_group(), 2);
    let in_group = opened.model(|model| {
        let pane = model
            .pane_location_for_session(made.finished)
            .expect("a pane");
        model.active_tab().expect("a tab").root.first_pane() != Some(list)
            && model.tab_panes(pane).contains(&pane)
    });
    assert!(in_group);
}

/// `t` from the list left of the group: a terminal in a tab of the group,
/// not a group made of the list.
#[test]
fn a_terminal_opened_from_the_list_left_of_the_group_is_a_tab_of_the_group() {
    let (opened, _places, _, list) = the_list_left_of_the_group();
    assert!(opened.model(|model| model.is_active_pane(list)));
    let tabs = opened.model(Workspace::tab_count);
    opened.character("t");
    opened.until("the terminal", || {
        opened.model(Workspace::tab_count) == tabs + 1
    });
    assert_eq!(opened.model(|model| model.tab_groups().len()), 1);
    assert_eq!(opened.beside_the_group(), 2);
}

/// Paints the workspace put in a layout with the list of sessions on the
/// left at startup, in this machine's theme and font, to the file
/// `HORIZON_SIDEBAR_OUT` names (a PPM): a picture for a person to look at.
/// Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_SIDEBAR_OUT"]
fn paint_the_sidebar() {
    let out = std::env::var("HORIZON_SIDEBAR_OUT").expect("HORIZON_SIDEBAR_OUT");
    let mine = horizon_config::load();
    let mut opening = with_layouts();
    opening.config.theme = mine.theme.clone();
    opening.config.ui = mine.ui.clone();
    opening.config.terminal = mine.terminal.clone();
    let opened = open_with(opening);
    let places = Places::made("sidebar");
    make(&opened, &places);
    opened.until("the list", || lists(&opened).len() == 1);
    opened.until("the rows", || opened.titles().len() == 5);
    menu_if_asked(&opened);
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}

/// In the search field the bar says the field's own keys, and none of the
/// list's, which are typed and searched for.
#[test]
fn in_the_search_field_the_bar_says_its_keys_and_a_typed_key_is_searched_for() {
    let (opened, _places, _) = listing_with_the_bar("searched");
    opened.until("the list's keys", || {
        opened.bar().starts_with("j/kmoveentergo to")
    });
    opened.character("/");
    opened.until("the field's keys", || {
        opened.bar().starts_with("enterdoneescclear")
    });
    let bar = opened.bar();
    assert!(!bar.contains("j/k") && !bar.contains("tterminal"), "{bar}");
    let tabs = opened.model(Workspace::tab_count);
    opened.character("t");
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), tabs);
}

/// Done with the search, the list's keys are the bar's again.
#[test]
fn done_with_the_search_the_lists_keys_are_the_bars_again() {
    let (opened, _places, _) = listing_with_the_bar("searched-done");
    opened.character("/");
    opened.until("the field's keys", || {
        opened.bar().starts_with("enterdoneescclear")
    });
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the list's keys again", || {
        opened.bar().starts_with("j/kmove")
    });
}
