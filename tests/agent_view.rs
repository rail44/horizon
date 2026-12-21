//! The agent's view, the agent extension's pane (`plugins/agent`), over a
//! scripted agent (`crates/horizon-scripted-agent`), driven as an owner
//! drives it: what the session sends shown and followed, a long history
//! built only near what is in view, the composer, an approval answered from
//! the view, the model picker over the workspace.
//!
//! The components and the scripted agent are built before these run
//! (`scripts/gate.sh`): `scripts/extensions.sh build` and
//! `cargo build --workspace`.

use horizon_ui::testing::Driven;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use horizon::workspace::{Opening, Shell};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{
    BlitzKeyEvent, BlitzWheelDelta, BlitzWheelEvent, KeyState, PointerCoords, UiEventData,
};
use horizon_ui::testing::{click_at, move_to};
use horizon_workspace::{SessionId, Workspace};
use keyboard_types::{Code, Key, Modifiers, NamedKey};

mod support;
use support::OnTheShell;

struct Opened {
    app: App,
    shell: Shell,
    session: String,
    opened_urls: Rc<RefCell<Vec<String>>>,
    /// The test's own directories, dropped after the app and the shell.
    _scratch: Vec<tempfile::TempDir>,
}

/// The scripted agent, where cargo builds it.
fn scripted() -> std::path::PathBuf {
    support::scripted_agent()
}

/// The arguments Horizon's own agent of `agents` is started with.
fn args_of(agents: &mut horizon::agent_program::AgentProgram) -> &mut Vec<String> {
    &mut agents.own.args
}

/// A shell with the extensions it comes with, its agent the scripted one
/// with `history` turns before it is asked anything, and an agent session
/// in front.
fn open(history: usize) -> Opened {
    open_in(history, horizon_config::RawConfig::default())
}

/// [`open`], the shell read from `config`.
fn open_in(history: usize, config: horizon_config::RawConfig) -> Opened {
    open_given(history, config, &[])
}

/// [`open_in`], the agent given `arguments` too.
fn open_given(history: usize, config: horizon_config::RawConfig, arguments: &[&str]) -> Opened {
    open_reading(history, config, arguments, &[])
}

/// [`open_given`], the shell reading the extensions `more` too.
fn open_reading(
    history: usize,
    config: horizon_config::RawConfig,
    arguments: &[&str],
    more: &[&str],
) -> Opened {
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = vec!["--history".into(), history.to_string()];
    args_of(&mut agents).extend(arguments.iter().map(|argument| argument.to_string()));
    let mut opened = open_shell_reading(agents, Workspace::mvp(), config, more);
    let answer = opened.answered(
        "new",
        serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
    );
    let EnvelopeBody::Ok {
        session_id: Some(session),
    } = answer
    else {
        panic!("{answer:?}");
    };
    opened.session = session;
    if history > 0 {
        opened.until("the history", || {
            opened.text().contains(&format!("answer {history}"))
        });
    } else {
        opened.until("the view", || {
            (opened.shell.model.with_untracked(Workspace::cursor_pane_id))
                .and_then(|pane| opened.shell.pane_element(pane))
                .is_some()
                && !opened.all("composer").is_empty()
        });
    }
    opened
}

/// A shell over `model`, its agent `program`, once its extensions are read.
fn open_shell(program: std::path::PathBuf, model: Workspace) -> Opened {
    open_shell_with(horizon::agent_program::AgentProgram::own(program), model)
}

/// A shell over `model`, its agents `agents`, once its extensions are
/// read: the agent's, and the bar at the bottom of the window, which says
/// the keys. A test reads only the extensions it uses, as each one read
/// takes a while.
fn open_shell_with(agents: horizon::agent_program::AgentProgram, model: Workspace) -> Opened {
    open_shell_in(agents, model, horizon_config::RawConfig::default())
}

/// [`open_shell_with`], the shell read from `config`.
fn open_shell_in(
    agents: horizon::agent_program::AgentProgram,
    model: Workspace,
    config: horizon_config::RawConfig,
) -> Opened {
    open_shell_reading(agents, model, config, &[])
}

/// [`open_shell_in`], the shell reading the extensions `more` too, each
/// by its name.
fn open_shell_reading(
    agents: horizon::agent_program::AgentProgram,
    model: Workspace,
    config: horizon_config::RawConfig,
    more: &[&str],
) -> Opened {
    // (The test's person has permitted its agents.)
    let mut config = config;
    let permitted = support::permitting("agent", &agents).grants.extension;
    config.grants.extension.extend(permitted);
    let opening = Opening {
        model,
        agent_program: Some(Arc::new(agents)),
        starter: Some(Arc::new(horizon::process::Starter::default())),
        config,
        ..Opening::default()
    };
    open_shell_opening(more, opening)
}

/// A shell opened with `opening`, reading the agent's extension, the
/// status bar's and `more`, each by its name.
fn open_shell_opening(more: &[&str], opening: Opening) -> Opened {
    // (What the extensions keep is kept in a data home of the test's
    // own: the agent's keeps the ACP registry there.)
    let scratch = support::scratch();
    let data = scratch.path().to_path_buf();
    unsafe { std::env::set_var("HORIZON_DATA_HOME", &data) };
    let mut extensions = vec![
        support::extension("agent"),
        support::extension("status_bar"),
    ];
    extensions.extend(more.iter().map(|name| support::extension(name)));
    let opened_urls = Rc::new(RefCell::new(Vec::new()));
    let log = opened_urls.clone();
    let (app, shell, _) = support::open_shell(
        900,
        700,
        Opening {
            extensions,
            open_url: Some(Rc::new(move |url| log.borrow_mut().push(url.to_owned()))),
            ..opening
        },
    );
    let opened = Opened {
        app,
        shell,
        session: String::new(),
        opened_urls,
        _scratch: vec![scratch],
    };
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
    /// Lets what came take effect, for a while.
    fn settle(&self) {
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            self.app.run_effects();
            self.app.resolve();
        }
    }

    fn text(&self) -> String {
        horizon_ui::testing::text(&self.app)
    }

    /// The elements of a class in the cursor's pane, in document order.
    fn all(&self, class: &str) -> Vec<NodeId> {
        let pane = (self.shell.model.with_untracked(Workspace::cursor_pane_id))
            .and_then(|pane| self.shell.pane_element(pane))
            .expect("the cursor's pane, drawn");
        horizon_ui::testing::find(&self.app, pane, class)
    }

    /// What the CLI's `send` does: the agent extension's command.
    fn send(&self, text: &str) {
        let answer = self.answered(
            "plugin-command",
            serde_json::json!({
                "extension": "agent", "name": "send",
                "arguments": [format!("\"{}\"", self.session), format!("\"{text}\"")],
            }),
        );
        std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    }

    /// Top and bottom of a node's box on the page.
    fn span(&self, node: NodeId) -> (f64, f64) {
        let document = self.app.document();
        let document = document.borrow();
        let bounds = document.get_client_bounding_rect(node).expect("a box");
        (bounds.y, bounds.y + bounds.height)
    }

    fn click(&self, node: NodeId) {
        let (x, y) = {
            let document = self.app.document();
            let document = document.borrow();
            let bounds = document.get_client_bounding_rect(node).expect("a box");
            (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
        };
        click_at(&self.app, x as f32, y as f32);
        self.app.resolve();
    }

    fn wheel(&self, down: f64) {
        let coords = PointerCoords {
            page_x: 400.,
            page_y: 300.,
            screen_x: 400.,
            screen_y: 300.,
            client_x: 400.,
            client_y: 300.,
        };
        move_to(&self.app, 400., 300.);
        self.app.dispatch(UiEventData::Wheel(BlitzWheelEvent {
            delta: BlitzWheelDelta::Pixels(0., -down),
            phase: Default::default(),
            source: Default::default(),
            coords,
            buttons: Default::default(),
            mods: Default::default(),
            element: Default::default(),
        }));
        self.app.resolve();
        self.settle();
    }

    fn press(&self, key: NamedKey, code: Code, shift: bool) {
        let mut modifiers = Modifiers::default();
        if shift {
            modifiers |= Modifiers::SHIFT;
        }
        self.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
            key: Key::Named(key),
            code,
            modifiers,
            location: keyboard_types::Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: None,
        }));
        self.app.resolve();
    }

    /// Permits what the question over the workspace asks, with its key.
    fn permit(&self) {
        self.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
            key: Key::Character("y".into()),
            code: Code::KeyY,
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

    fn field(&self) -> NodeId {
        self.all("field")[0]
    }

    fn field_height(&self) -> f32 {
        let document = self.app.document();
        let document = document.borrow();
        let node = document.get_node(self.field()).unwrap();
        node.final_layout().size.height
    }

    /// Where the column ends: where the composer starts, less its padding.
    fn column_bottom(&self) -> f64 {
        self.span(self.all("composer")[0]).0 - 30.
    }

    fn last_bottom(&self) -> f64 {
        self.span(*self.all("unit").last().unwrap()).1
    }
}

#[test]
fn a_plain_click_opens_only_http_links_from_the_conversation() {
    let opened = open(0);
    opened.send("links (https://example.test/user). file:///tmp/not-a-link");
    opened.until("the reply", || opened.text().contains("Local file"));
    opened.click(opened.all("receipt-line")[0]);
    opened.until("the expandable tool call", || {
        !opened.all("opens").is_empty()
    });
    opened.click(opened.all("opens")[0]);
    opened.until("the tool output", || opened.text().contains("Printed"));
    assert!(opened.opened_urls.borrow().is_empty());

    let links = opened.all("link");
    let labels = {
        let doc = opened.app.document();
        let doc = doc.borrow();
        links
            .iter()
            .map(|id| doc.get_node(*id).unwrap().text_content())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels,
        [
            "https://example.test/user",
            "https://example.test/output",
            "https://example.test/label",
            "https://example.test/reply?a=1&b=2",
            "https://example.test/_draft_/report",
            "https://example.test/O'Reilly",
            "http://example.test/inline",
            "HTTPS://example.test/code",
            "Local file",
        ]
    );
    // (The last is a link to a file, which no extension here opens: a
    // press on it hands the desktop nothing.)
    opened.click(links[8]);
    for (index, link) in links.into_iter().take(8).enumerate() {
        opened.click(link);
        opened.until("the URL handed to the desktop", || {
            opened.opened_urls.borrow().len() > index
        });
    }
    assert_eq!(
        *opened.opened_urls.borrow(),
        [
            "https://example.test/user",
            "https://example.test/output",
            "https://example.test/target",
            "https://example.test/reply?a=1&b=2",
            "https://example.test/_draft_/report",
            "https://example.test/O'Reilly",
            "http://example.test/inline",
            "HTTPS://example.test/code",
        ]
    );
    // The pointer on the link whose text is another URL than its target:
    // the target is said over the composer, until the pointer leaves.
    let label = opened.all("link")[2];
    let (x, y) = horizon_ui::testing::middle(&opened.app, label);
    horizon_ui::testing::move_to(&opened.app, x, y);
    opened.until("the link's target", || {
        (opened.all("link-target").first())
            .is_some_and(|said| opened.text_of(*said) == "https://example.test/target")
    });
    let (x, y) = horizon_ui::testing::middle(&opened.app, opened.field());
    horizon_ui::testing::move_to(&opened.app, x, y);
    opened.until("the target gone", || opened.all("link-target").is_empty());
    // A second turn's call is its own: the first turn's is not patched.
    opened.send("links (https://example.test/again).");
    opened.until("the second turn's receipt", || {
        opened.all("receipt-line").len() == 2
    });
}

#[test]
fn a_history_opens_at_its_end_and_follows_what_streams_in() {
    let opened = open(30);
    opened.settle();
    // Of the 60 units, the ones near the end are elements.
    let units = opened.all("unit");
    assert!((4..30).contains(&units.len()), "{}", units.len());
    let column_bottom = opened.column_bottom();
    let at_end = |bottom: f64| bottom <= column_bottom + 1. && bottom > column_bottom - 40.;
    assert!(
        at_end(opened.last_bottom()),
        "{} {column_bottom}",
        opened.last_bottom()
    );

    opened.send("stream 40");
    opened.until("what streamed", || opened.text().contains("part 40"));
    opened.settle();
    assert!(
        at_end(opened.last_bottom()),
        "{} {column_bottom}",
        opened.last_bottom()
    );
    // The units first built are no longer all elements: the turn grew
    // past what is kept built above the view.
    let after = opened.all("unit");
    assert!(!units.contains(after.last().unwrap()));
}

#[test]
fn a_scroll_away_from_the_end_stops_the_following_and_back_resumes_it() {
    let opened = open(30);
    opened.settle();
    let column_bottom = opened.column_bottom();
    let at_end = |bottom: f64| (bottom - column_bottom).abs() <= 1.;
    assert!(
        at_end(opened.last_bottom()),
        "{} {column_bottom}",
        opened.last_bottom()
    );

    opened.wheel(-300.);
    let away = opened.last_bottom();
    assert!(
        (away - column_bottom - 300.).abs() <= 1.,
        "{away} {column_bottom}"
    );
    // What is in view stays where it is while the turn below it grows.
    let in_view = opened.all("unit")[0];
    let place = opened.span(in_view);
    opened.send("stream 3");
    opened.until("what streamed", || opened.text().contains("part 3"));
    opened.settle();
    assert_eq!(opened.all("unit")[0], in_view);
    assert_eq!(opened.span(in_view), place);
    assert!(opened.last_bottom() > away);

    opened.wheel(100_000.);
    assert!(at_end(opened.last_bottom()), "{}", opened.last_bottom());
    opened.send("stream 2");
    opened.until("what streamed", || {
        opened.text().matches("part 2").count() >= 2
    });
    opened.settle();
    assert!(at_end(opened.last_bottom()), "{}", opened.last_bottom());
}

#[test]
fn a_turn_taller_than_the_view_is_followed_as_it_grows() {
    use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};

    let opened = open(30);
    (opened.app.document().borrow_mut()).set_viewport(Viewport::new(
        1125,
        875,
        1.25,
        ColorScheme::Light,
    ));
    opened.app.resolve();
    opened.settle();
    // How far the column is scrolled and can be.
    let scroll = || {
        let column = opened.all("column")[0];
        let document = opened.app.document();
        let document = document.borrow();
        let node = document.get_node(column).unwrap();
        (
            node.scroll_offset().y,
            node.final_layout().scroll_height() as f64,
        )
    };
    opened.send("stream 150");
    let mut away = Vec::new();
    while !opened.text().contains("part 150") {
        opened.settle();
        let (at, end) = scroll();
        if end - at > 1. {
            away.push((at, end));
        }
    }
    opened.settle();
    assert!(away.is_empty(), "{away:?}");
    let (at, end) = scroll();
    assert!(end - at <= 1., "{at} {end}");
}

/// Another tab shown and this one shown again, the conversation is where
/// it was scrolled to.
#[test]
fn the_conversation_is_where_it_was_after_another_tab_was_shown() {
    let opened = open(30);
    opened.settle();
    opened.wheel(-500.);
    let column = opened.all("column")[0];
    let scrolled = || {
        let document = opened.app.document();
        let document = document.borrow();
        document.get_node(column).unwrap().scroll_offset().y
    };
    let was = scrolled();
    assert!(was > 0., "{was}");

    let agent = (opened.shell.model.with_untracked(Workspace::cursor_pane_id)).unwrap();
    let shown = || {
        let document = opened.app.document();
        let document = document.borrow();
        (document.get_node(column)).is_some_and(|node| node.flags.is_in_document())
    };
    // The workspace's terminal tab shown in its place.
    opened
        .shell
        .set_model
        .update(|model| _ = model.activate_tab_index(0));
    opened.settle();
    assert!(!shown());
    opened
        .shell
        .set_model
        .update(|model| _ = model.show_tab_of(agent));
    opened.until("the conversation shown", shown);
    opened.settle();
    assert_eq!(scrolled(), was);
}

#[test]
fn a_long_history_is_scrolled_through_with_few_units_built() {
    let opened = open(200);
    opened.settle();
    let built = opened.all("unit").len();
    assert!((4..40).contains(&built), "{built} of 400 built");
    // A scroll to the top builds the first units, and still few.
    for _ in 0..40 {
        opened.wheel(-100_000.);
        if opened.text().contains("question 1 ") || opened.text().contains("question 1\n") {
            break;
        }
    }
    opened.until("the first question", || {
        opened.all("unit").first().is_some_and(|&first| {
            let document = opened.app.document();
            let document = document.borrow();
            document.get_node(first).unwrap().text_content() == "question 1"
        })
    });
    assert!(
        opened.all("unit").len() < 40,
        "{}",
        opened.all("unit").len()
    );
}

/// Scrolled up a little at a time, the box always has a unit in view:
/// as the range built moves, none is left built and never measured, which
/// would stop the work on what is built until something else moved it.
#[test]
fn a_long_history_scrolled_up_bit_by_bit_always_shows_a_unit() {
    let opened = open(200);
    opened.settle();
    let column = opened.all("column")[0];
    // (The scrolling box's own rect is moved by its scroll: what is in
    // view is from its height, up from where the composer starts.)
    let height = {
        let document = opened.app.document();
        let document = document.borrow();
        f64::from(
            document
                .get_node(column)
                .unwrap()
                .final_layout()
                .size
                .height,
        )
    };
    let mut blank = Vec::new();
    let scrolled = || {
        let document = opened.app.document();
        let document = document.borrow();
        document.get_node(column).unwrap().scroll_offset().y
    };
    for step in 0..1000 {
        if scrolled() <= 0. {
            break;
        }
        opened.wheel(-150.);
        let bottom = opened.span(opened.all("composer")[0]).0;
        let top = bottom - height;
        let shown = (opened.all("unit").into_iter())
            .map(|unit| opened.span(unit))
            .any(|(from, to)| to > top && from < bottom);
        if !shown {
            blank.push(step);
        }
    }
    assert!(blank.is_empty(), "nothing shown after steps {blank:?}");
    assert!(scrolled() <= 0., "{} short of the top", scrolled());
}

#[test]
fn the_composer_sends_on_enter_and_grows_with_its_lines() {
    let opened = open(1);
    opened.click(opened.field());
    let one_row = opened.field_height();
    opened.commit("日本語の");
    opened.commit("依頼");
    // Shift+Enter is the field's own: a new line, and a taller field.
    opened.press(NamedKey::Enter, Code::Enter, true);
    opened.commit("二行目");
    opened.settle();
    assert!(
        opened.field_height() > one_row,
        "{} {one_row}",
        opened.field_height()
    );
    assert!(!opened.text().contains("answer to:"));

    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || {
        opened.text().contains("answer to: 日本語の依頼")
    });
    opened.settle();
    assert_eq!(opened.field_height(), one_row);

    // Nothing typed and nothing pending: Enter asks for nothing.
    let answers = opened.text().matches("answer to:").count();
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.settle();
    assert_eq!(opened.text().matches("answer to:").count(), answers);
}

/// A session asked to write a file, its approval shown.
fn an_approval_asked() -> Opened {
    let opened = open(1);
    opened.send("ask");
    opened.until("the approval", || !opened.all("deny").is_empty());
    let text = opened.text();
    assert!(text.contains("Write a file"), "{text}");
    opened
}

/// Enter with nothing typed approves, from the field.
#[test]
fn enter_with_nothing_typed_approves() {
    let opened = an_approval_asked();
    opened.click(opened.field());
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the agent told", || opened.text().contains("approved"));
    opened.until("the approval gone", || opened.all("approval").is_empty());
}

/// A command the agent asks to run is shown in full, with where, and
/// answered with the option whose name is clicked.
#[test]
fn a_command_asked_for_is_answered_with_the_option_named() {
    let opened = open(1);
    opened.send("run");
    opened.until("the approval", || {
        opened.text().contains("Always allow npm test")
    });
    let text = opened.text();
    assert!(text.contains("npm test"), "{text}");
    assert!(text.contains("in /work"), "{text}");
    assert!(text.contains("Allow once"), "{text}");
    let always = opened.all("approve")[1];
    opened.click(always);
    opened.until("the agent told", || opened.text().contains("chose always"));
}

/// A request the agent withdraws (`$/cancel_request`) is answered
/// cancelled, and its approval goes.
#[test]
fn an_approval_the_agent_withdraws_goes() {
    let opened = open(1);
    opened.send("withdraw");
    opened.until("the agent told", || {
        opened.text().contains("withdrawn, answered cancelled")
    });
    opened.until("the approval gone", || opened.all("deny").is_empty());
}

/// A click on an approval's deny denies.
#[test]
fn a_click_on_deny_denies() {
    let opened = an_approval_asked();
    opened.click(opened.all("deny")[0]);
    opened.until("the agent told", || opened.text().contains("denied"));
}

#[test]
fn background_work_has_a_line_whose_stop_stops_it() {
    let opened = open(0);
    opened.send("job");
    opened.until("the job's line", || !opened.all("stop-terminal").is_empty());
    let text = opened.text();
    assert!(text.contains("Background · sleep 600"), "{text}");

    opened.click(opened.all("stop-terminal")[0]);
    opened.until("the agent told", || opened.text().contains("stopped job-1"));
    opened.until("the line gone", || opened.all("stop-terminal").is_empty());
    assert!(!opened.text().contains("Background · sleep 600"));
}

#[test]
fn a_child_in_the_background_has_a_line_whose_stop_stops_it() {
    let opened = open(0);
    opened.send("task");
    opened.until("the child's line", || !opened.all("stop-task").is_empty());
    let text = opened.text();
    assert!(text.contains("Background · look around"), "{text}");

    opened.click(opened.all("stop-task")[0]);
    opened.until("the agent told", || {
        opened.text().contains("stopped child-1")
    });
    opened.until("the line gone", || opened.all("stop-task").is_empty());
    assert!(!opened.text().contains("Background · look around"));
}

/// A session with its model, `alpha-1`, shown.
fn a_session_with_its_model() -> Opened {
    let opened = open(1);
    opened.until("the model", || opened.text().contains("alpha-1"));
    opened
}

/// The model picker is over the workspace: the session's groups, under the
/// effort; a group, then its models. Typing narrows the rows; Enter takes
/// the one chosen, and the agent says the session has changed, which the
/// pane shows.
#[test]
fn the_model_picker_is_over_the_workspace_and_sets_what_is_picked() {
    use horizon::workspace::Modal;
    let opened = a_session_with_its_model();
    assert!(opened.shell.execute_plugin("switch-model"));
    opened.until("the picker", || {
        matches!(opened.shell.modal(), Some(Modal::Extension(_))) && opened.text().contains("Beta")
    });
    opened.settle();
    assert!(opened.text().contains("Alpha"), "{}", opened.text());
    opened.commit("alp");
    opened.until("the rows narrowed", || !opened.text().contains("Beta"));
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the group's models", || opened.text().contains("alpha-2"));
    opened.press(NamedKey::ArrowDown, Code::ArrowDown, false);
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the picker left", || opened.shell.modal().is_none());
    opened.until("the model set", || {
        opened.text().contains("alpha-2") && !opened.text().contains("alpha-1")
    });
}

/// The effort's own step: Escape steps back to the groups, and from there
/// leaves; the keys' hints say what Escape does at each step.
#[test]
fn escape_steps_back_from_the_effort_to_the_groups_and_then_leaves() {
    let opened = a_session_with_its_model();
    assert!(opened.shell.execute_plugin("switch-effort"));
    opened.until("the effort step", || {
        opened.shell.modal().is_some() && opened.text().contains("low")
    });
    opened.settle();
    assert!(opened.text().ends_with("escback"), "{}", opened.text());
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the groups", || {
        opened.text().contains("Beta") && !opened.text().contains("low")
    });
    opened.until("Escape said to close", || {
        opened.text().ends_with("escclose")
    });
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the picker left", || opened.shell.modal().is_none());
}

/// The rows of the agent's commands offered over the composer, each with
/// whether the keys are on it; none while none are offered.
fn commands_offered(opened: &Opened) -> Vec<(String, bool)> {
    let Some(&list) = opened.all("slash-commands").first() else {
        return Vec::new();
    };
    let rows = horizon_ui::testing::find(&opened.app, list, "item");
    (rows.into_iter())
        .map(|row| {
            let chosen = {
                let document = opened.app.document();
                let document = document.borrow();
                let classes = (document.get_node(row))
                    .and_then(|node| {
                        node.element_data()?
                            .attr(horizon_ui::blitz_dom::local_name!("class"))
                    })
                    .unwrap_or_default()
                    .to_string();
                horizon_ui::testing::has_class(&classes, "selected")
            };
            (opened.text_of(row), chosen)
        })
        .collect()
}

/// A session in front, its composer with the keys and `/` typed in it:
/// the agent's commands offered, all three.
fn slash() -> Opened {
    let opened = open(0);
    opened.click(opened.field());
    opened.commit("/");
    opened.until("the commands", || commands_offered(&opened).len() == 3);
    opened
}

/// A leading `/` offers the commands the session's agent has, over the
/// composer, each with what it does, the first chosen; the bar says what
/// Enter does then.
#[test]
fn a_leading_slash_offers_the_agents_commands() {
    let opened = slash();
    let offered = commands_offered(&opened);
    assert!(offered[0].0.starts_with("/review"), "{offered:?}");
    assert!(offered[0].0.contains("Review the changes"), "{offered:?}");
    assert!(offered[0].1, "{offered:?}");
    opened.until("the bar says what Enter does", || {
        opened.text().contains("complete")
    });
}

/// What follows the `/` narrows them: names that begin with it first,
/// then those that hold it.
#[test]
fn what_follows_the_slash_narrows_the_commands_offered() {
    let opened = slash();
    opened.commit("pl");
    opened.until("the commands narrowed", || {
        commands_offered(&opened).len() == 2
    });
    let offered = commands_offered(&opened);
    assert!(offered[0].0.starts_with("/plan"), "{offered:?}");
    assert!(offered[1].0.starts_with("/explain"), "{offered:?}");
}

#[test]
fn the_arrows_choose_among_the_commands_offered() {
    let opened = slash();
    let chosen = |wanted: [bool; 3]| commands_offered(&opened).iter().map(|row| row.1).eq(wanted);
    opened.press(NamedKey::ArrowDown, Code::ArrowDown, false);
    opened.until("the second chosen", || chosen([false, true, false]));
    opened.press(NamedKey::ArrowUp, Code::ArrowUp, false);
    opened.until("the first chosen", || chosen([true, false, false]));
}

/// Tab puts the command chosen in the field: what is typed next follows
/// it, and nothing more is offered.
#[test]
fn tab_puts_the_command_chosen_in_the_field() {
    let opened = slash();
    opened.commit("pl");
    opened.until("the commands narrowed", || {
        commands_offered(&opened).len() == 2
    });
    opened.press(NamedKey::Tab, Code::Tab, false);
    opened.until("the commands put away", || {
        commands_offered(&opened).is_empty()
    });
    assert!(in_field(&opened));
    opened.commit("the work");
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || {
        opened.text().contains("answer to: /plan the work")
    });
}

/// A click on a command offered does what Tab does, and leaves the keys
/// in the field.
#[test]
fn a_click_on_a_command_offered_puts_it_in_the_field() {
    let opened = slash();
    let review = horizon_ui::testing::find(&opened.app, opened.all("slash-commands")[0], "item")[0];
    opened.click(review);
    opened.until("the commands put away", || {
        commands_offered(&opened).is_empty()
    });
    assert!(in_field(&opened));
    opened.commit("this");
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || {
        opened.text().contains("answer to: /review this")
    });
}

/// A directory of a few files, and a session started in it, the keys in
/// its composer; its agent given `arguments`.
fn among_files(arguments: &[&str]) -> (Opened, PathBuf) {
    let scratch = support::scratch();
    let directory = scratch.path().to_path_buf();
    std::fs::create_dir_all(directory.join("src/workspace")).unwrap();
    for file in [
        "src/workspace/hosted.rs",
        "src/workspace/mod.rs",
        "notes.md",
    ] {
        std::fs::write(directory.join(file), "x").unwrap();
    }
    let directory = directory.canonicalize().unwrap();
    let mut opened = open_given(0, horizon_config::RawConfig::default(), arguments);
    opened._scratch.push(scratch);
    // (Where the shell started the session, as it records it.)
    let session = SessionId::from_uuid(opened.session.parse().unwrap());
    (opened.shell.set_model).update(|model| {
        model.set_session_start_directory(session, directory.clone());
    });
    opened.click(opened.field());
    (opened, directory)
}

/// What is attached, in the composer or in a sent message: each file's
/// name, and `image` for an image.
fn attached(opened: &Opened, within: NodeId) -> Vec<String> {
    let files = horizon_ui::testing::find(&opened.app, within, "attachment");
    let images = horizon_ui::testing::find(&opened.app, within, "thumb");
    (files.into_iter())
        .map(|file| opened.text_of(file).replace('\u{2715}', ""))
        .chain(images.into_iter().map(|_| "image".to_string()))
        .collect()
}

/// An `@` offers the files of the directory the session began in, each by
/// its path, those whose name begins with what is typed first; the one
/// picked is in the field by its path and attached by its name, and goes
/// with the prompt as a link to the file, which the message sent shows.
#[test]
fn an_at_offers_the_sessions_files_and_the_one_picked_goes_with_the_prompt() {
    let (opened, directory) = among_files(&[]);
    opened.commit("see @");
    opened.until("the files", || commands_offered(&opened).len() == 3);
    opened.commit("mo");
    opened.until("the files narrowed", || {
        commands_offered(&opened).len() == 1
    });
    let offered = commands_offered(&opened);
    assert_eq!(offered[0].0, "src/workspace/mod.rs", "{offered:?}");
    opened.until("the bar says what Enter does", || {
        opened.text().contains("complete")
    });
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the files put away", || {
        commands_offered(&opened).is_empty()
    });
    let composer = opened.all("composer")[0];
    assert_eq!(attached(&opened, composer), ["mod.rs"]);
    // A second file, and the first taken away again.
    opened.commit("and @notes");
    opened.until("the other file", || commands_offered(&opened).len() == 1);
    opened.press(NamedKey::Tab, Code::Tab, false);
    opened.until("two attached", || attached(&opened, composer).len() == 2);
    let first = horizon_ui::testing::find(&opened.app, composer, "remove")[0];
    opened.click(first);
    opened.until("one attached", || {
        attached(&opened, composer) == ["notes.md"]
    });
    assert!(in_field(&opened), "the focus stays in the field");
    opened.press(NamedKey::Enter, Code::Enter, false);
    let link = format!("(with the link file://{}/notes.md)", directory.display());
    opened.until("the answer", || opened.text().contains(&link));
    assert!(
        (opened.text()).contains("answer to: see src/workspace/mod.rs and notes.md"),
        "{}",
        opened.text()
    );
    assert!(attached(&opened, composer).is_empty());
    let sent = opened.all("user")[0];
    assert_eq!(attached(&opened, sent), ["notes.md"]);
}

/// A PNG three pixels wide and two high.
const PNG: [u8; 74] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2, 8, 6, 0,
    0, 0, 157, 116, 102, 26, 0, 0, 0, 17, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31,
    134, 25, 144, 57, 0, 155, 126, 11, 245, 114, 176, 185, 60, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
    96, 130,
];

/// The image `PNG` pasted where the focus is.
fn paste_image(opened: &Opened) {
    let field = focused(opened).expect("the focus");
    assert!(horizon_ui::image_paste::paste(
        field,
        "image/png",
        PNG.to_vec()
    ));
    opened.app.resolve();
}

/// The file picked after an `@`, and sent.
fn send_file(opened: &Opened, named: &str) {
    opened.commit(&format!("@{named}"));
    opened.until("the file", || commands_offered(opened).len() == 1);
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the files put away", || commands_offered(opened).is_empty());
    opened.press(NamedKey::Enter, Code::Enter, false);
}

/// For an agent that takes files embedded in a prompt, a file picked goes
/// with its text; one too large for that, as a link to it. For one that
/// takes images, a file that is an image goes as the image, which the
/// message sent shows.
#[test]
fn a_file_picked_goes_as_its_text_or_as_the_image_it_is_where_the_agent_takes_them() {
    let (opened, directory) = among_files(&["--embedded", "--images"]);
    std::fs::write(directory.join("large.txt"), vec![b'x'; (256 << 10) + 1]).unwrap();
    std::fs::write(directory.join("shot.png"), PNG).unwrap();
    let at = |file: &str| format!("file://{}/{file}", directory.display());
    send_file(&opened, "notes");
    let embedded = format!("(with the file {}: x)", at("notes.md"));
    opened.until("the file's text", || opened.text().contains(&embedded));
    send_file(&opened, "large");
    let linked = format!("(with the link {})", at("large.txt"));
    opened.until("the link", || opened.text().contains(&linked));
    send_file(&opened, "shot");
    opened.until("the image", || {
        opened.text().contains("(with an image, image/png)")
    });
    let sent = opened.all("user");
    assert_eq!(attached(&opened, sent[0]), ["notes.md"]);
    assert_eq!(attached(&opened, sent[1]), ["large.txt"]);
    assert_eq!(attached(&opened, sent[2]), ["image"]);
}

/// An image pasted into the composer of an agent that takes images is
/// attached, drawn small, and goes with the prompt, with no text too; the
/// message sent shows it.
#[test]
fn an_image_pasted_is_attached_and_goes_with_the_prompt() {
    let (opened, _) = among_files(&["--images"]);
    let composer = opened.all("composer")[0];
    paste_image(&opened);
    opened.until("the image attached", || {
        attached(&opened, composer) == ["image"]
    });
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || {
        opened.text().contains("(with an image, image/png)")
    });
    assert!(attached(&opened, composer).is_empty());
    let sent = opened.all("user")[0];
    assert_eq!(attached(&opened, sent), ["image"]);
}

/// An image pasted in a format no view draws is attached by its format's
/// name, and goes with the prompt as the format it is.
#[test]
fn an_image_pasted_in_a_format_not_drawn_is_attached_by_its_formats_name() {
    let (opened, _) = among_files(&["--images"]);
    let composer = opened.all("composer")[0];
    let field = focused(&opened).expect("the focus");
    assert!(horizon_ui::image_paste::paste(
        field,
        "image/tiff",
        b"II*\0".to_vec()
    ));
    opened.app.resolve();
    opened.until("the image attached", || {
        attached(&opened, composer) == ["image/tiff"]
    });
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || {
        opened.text().contains("(with an image, image/tiff)")
    });
    let sent = opened.all("user")[0];
    assert_eq!(attached(&opened, sent), ["image/tiff"]);
}

/// An image pasted that is too large to be handed over is not attached:
/// the composer says so.
#[test]
fn an_image_pasted_that_is_too_large_is_refused() {
    let (opened, _) = among_files(&["--images"]);
    let composer = opened.all("composer")[0];
    let field = focused(&opened).expect("the focus");
    let large = vec![0; horizon_ui::image_paste::LIMIT + 1];
    assert!(horizon_ui::image_paste::paste(field, "image/png", large));
    opened.app.resolve();
    opened.until("the refusal", || {
        opened.text().contains("This image is too large to attach")
    });
    assert!(attached(&opened, composer).is_empty());
}

/// An image pasted for an agent that takes none is not attached: the
/// composer says so until something is typed.
#[test]
fn an_image_pasted_for_an_agent_that_takes_none_is_refused() {
    let (opened, _) = among_files(&[]);
    let composer = opened.all("composer")[0];
    paste_image(&opened);
    opened.until("the refusal", || {
        opened.text().contains("This agent takes no images")
    });
    assert!(attached(&opened, composer).is_empty());
    opened.commit("a");
    opened.until("the refusal gone", || {
        !opened.text().contains("This agent takes no images")
    });
}

/// Escape puts the commands away and leaves what is typed, for Enter to
/// send; typing offers them again.
#[test]
fn escape_puts_the_commands_away_and_leaves_what_is_typed() {
    let opened = slash();
    opened.commit("ex");
    opened.until("the commands", || commands_offered(&opened).len() == 1);
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the commands put away", || {
        commands_offered(&opened).is_empty()
    });
    assert!(in_field(&opened));
    opened.commit("p");
    opened.until("the commands again", || {
        commands_offered(&opened).len() == 1
    });
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the commands put away", || {
        commands_offered(&opened).is_empty()
    });
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || opened.text().contains("answer to: /exp"));
}

/// What has the keyboard focus.
fn focused(opened: &Opened) -> Option<NodeId> {
    opened.app.document().borrow().get_focussed_node_id()
}

/// Whether the composer's field has the keyboard focus: a text field in
/// the composer.
fn in_field(opened: &Opened) -> bool {
    let Some(at) = focused(opened) else {
        return false;
    };
    let composer = opened.all("composer")[0];
    let document = opened.app.document();
    let document = document.borrow();
    let node = document.get_node(at).unwrap();
    let field = (node.element_data()).is_some_and(|element| element.text_input_data().is_some());
    let mut up = Some(at);
    while let Some(id) = up {
        if id == composer {
            return field;
        }
        up = document.get_node(id).and_then(|node| node.parent);
    }
    false
}

/// Escape in the field leaves it for the view; from the view, a character
/// key or Enter goes back into it.
#[test]
fn keys_move_between_the_field_and_the_view() {
    let opened = open(1);
    opened.until("the conversation", || opened.text().contains("answer 1"));
    let field = opened.field();
    opened.click(field);
    opened.until("the field focused", || in_field(&opened));

    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the view focused", || {
        focused(&opened).is_some() && !in_field(&opened)
    });
    let view = focused(&opened).unwrap();
    {
        let document = opened.app.document();
        let document = document.borrow();
        let node = document.get_node(view).unwrap();
        assert!(
            node.attr(horizon_ui::blitz_dom::local_name!("tabindex"))
                .is_some()
        );
    }
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        key: Key::Character("x".into()),
        code: Code::KeyX,
        modifiers: Modifiers::default(),
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
        text: Some("x".into()),
    }));
    opened.app.resolve();
    opened.until("the field again", || in_field(&opened));

    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the view again", || focused(&opened) == Some(view));
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the field by Enter", || in_field(&opened));
    // (Enter from the view moves, and sends nothing.)
    opened.settle();
    assert_eq!(opened.all("unit").len(), 2, "{}", opened.text());
}

/// What the view's shell is asked to put on the clipboard.
#[derive(Default)]
struct Clipboard(std::sync::Mutex<Vec<String>>);

impl horizon_ui::blitz_traits::shell::ShellProvider for Clipboard {
    fn set_clipboard_text(
        &self,
        text: String,
    ) -> Result<(), horizon_ui::blitz_traits::shell::ClipboardError> {
        self.0.lock().unwrap().push(text);
        Ok(())
    }
}

/// A press on the conversation leaves the field, so that Ctrl+C copies
/// what is selected there.
#[test]
fn what_is_selected_in_the_conversation_is_copied() {
    let opened = open(1);
    let clipboard = Arc::new(Clipboard::default());
    (opened.app.document().borrow_mut()).set_shell_provider(clipboard.clone());
    opened.until("the conversation", || opened.text().contains("answer 1"));
    let field = opened.field();
    opened.click(field);
    opened.commit("a draft");
    opened.until("the field focused", || in_field(&opened));

    let answer = *opened.all("text").last().expect("the answer's text");
    opened.click(answer);
    opened.until("the field left", || !in_field(&opened));
    let paragraph = {
        let document = opened.app.document();
        let document = document.borrow();
        let mut at = answer;
        // (Down to the element whose text it is.)
        loop {
            let node = document.get_node(at).unwrap();
            match node.children.first() {
                Some(&child) if document.get_node(child).unwrap().is_element() => at = child,
                _ => break at,
            }
        }
    };
    horizon_ui::testing::select(
        &opened.app,
        (horizon_ui::El(paragraph), 0),
        (horizon_ui::El(paragraph), 6),
    );
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        key: Key::Character("c".into()),
        code: Code::KeyC,
        modifiers: Modifiers::CONTROL,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
        text: None,
    }));
    opened.app.resolve();
    assert_eq!(*clipboard.0.lock().unwrap(), vec!["answer".to_string()]);
}

/// A turn thinking shows so, with its dots, until it says something.
#[test]
fn a_turn_thinks_until_it_answers() {
    let opened = open(0);
    opened.send("think 800");
    opened.until("the thinking", || !opened.all("thinking").is_empty());
    assert_eq!(opened.all("d").len(), 3);
    opened.until("the answer", || opened.text().contains("thought it over"));
    assert!(opened.all("thinking").is_empty());
}

/// What a turn does now is said on one line, with its `Stop`, which stays
/// where it is through its calls and the thinking between them.
#[test]
fn a_turns_line_and_its_stop_stay_in_place_through_its_calls() {
    let opened = open(0);
    opened.send("tools 6");
    opened.until("the turn's line", || {
        !opened.all("live").is_empty() && !opened.all("receipt-line").is_empty()
    });
    let mut tops = Vec::new();
    while !opened.text().contains("read 6 files") {
        let lines = opened.all("live");
        assert_eq!(lines.len(), 1, "{}", opened.text());
        let top = opened.span(lines[0]).0;
        if tops.last() != Some(&top) {
            tops.push(top);
        }
        opened.settle();
    }
    assert_eq!(tops.len(), 1, "{tops:?}");
    opened.until("the turn ended", || opened.all("live").is_empty());
}

/// What the judge decided is among the calls it decided of, not counted
/// with them, and what the system says during a turn is in its card, where
/// it came.
#[test]
fn a_verdict_is_among_its_calls_and_a_notice_where_it_came_in_the_turn() {
    let opened = open(0);
    opened.send("judged");
    opened.until("the turn ended", || {
        opened.text().contains("ran them") && opened.all("live").is_empty()
    });
    let turn = opened.all("turn")[0];
    let within = |class: &str| horizon_ui::testing::find(&opened.app, turn, class);
    let said = |node: NodeId| {
        let document = opened.app.document();
        let document = document.borrow();
        document.get_node(node).unwrap().text_content()
    };
    let receipts = within("receipt-line");
    let lines: Vec<String> = receipts.iter().map(|line| said(*line)).collect();
    assert_eq!(lines, ["Ran 2 commands", "Ran 1 command1 failed"]);
    let notices = within("notice");
    assert_eq!(notices.len(), 1);
    assert_eq!(said(notices[0]), "A tool is gone");
    let top = |node: NodeId| opened.span(node).0;
    assert!(top(receipts[0]) < top(notices[0]) && top(notices[0]) < top(receipts[1]));

    for receipt in receipts {
        opened.click(receipt);
        opened.settle();
    }
    let calls: Vec<String> = (within("call-row").into_iter()).map(said).collect();
    assert_eq!(
        calls,
        [
            "Run npm test",
            "Run git push",
            "Judge allowed: Run npm test",
            "Judge allowed: Run git push",
            "Run make",
            "Judge could not decide: Run make",
        ]
    );
    opened.click(within("call-row")[2]);
    opened.settle();
    assert!(
        (opened.text()).contains("harmful 0.05, unrequested 0.10 (clef; 240 ms)"),
        "{}",
        opened.text()
    );
    {
        let p = horizon_ui::testing::paint(&opened.app);
        eprintln!("{}x{}", p.width, p.height);
    }
}

/// The pane's commands answer what the session waits on.
#[test]
fn the_panes_commands_answer_the_approval() {
    let opened = open(1);
    opened.send("ask");
    opened.until("the approval", || !opened.all("approval").is_empty());
    assert!(opened.shell.execute_plugin("approve-tool-call"));
    opened.until("the agent told", || opened.text().contains("approved"));
    opened.send("ask");
    opened.until("the approval", || !opened.all("approval").is_empty());
    assert!(opened.shell.execute_plugin("deny-tool-call"));
    opened.until("the agent told", || opened.text().contains("denied"));
}

/// `text` as a WAVE string.
fn wave(text: &str) -> String {
    serde_json::Value::String(text.to_string()).to_string()
}

/// Runs the agent extension's command `name` with its WAVE `arguments`.
fn agent_command(opened: &Opened, name: &str, arguments: &[String]) -> EnvelopeBody {
    opened.answered(
        "plugin-command",
        serde_json::json!({
            "extension": "agent", "name": name, "arguments": arguments,
        }),
    )
}

/// A session of the scripted agent logging its requests, with its view in
/// front: the shell, the workspace's id of the session and the log.
fn a_logged_session() -> (Opened, String, PathBuf) {
    let session = horizon_workspace::SessionId::new();
    let (opened, log) = open_logging_agent(session);
    let answer = opened.answered(
        "new",
        serde_json::json!({
            "plugin": "agent", "named": { "prompt": "hello" }, "directory": "/tmp",
            "activate": true,
        }),
    );
    let EnvelopeBody::Ok {
        session_id: Some(named),
    } = answer
    else {
        panic!("{answer:?}");
    };
    assert_eq!(named, session.as_uuid().to_string());
    opened.until("the view", || !opened.all("composer").is_empty());
    opened.until("the answer", || opened.text().contains("answer to: hello"));
    (opened, named, log)
}

/// Each agent command on a session id no session has is an error naming
/// it, and none asks the agent to resume or list a session.
#[test]
fn an_agent_command_on_a_session_no_session_has_is_an_error() {
    let (opened, _, log) = a_logged_session();
    let missing = horizon_workspace::SessionId::new().as_uuid().to_string();
    let w = wave(&missing);
    let commands = [
        ("approve", vec![w.clone(), wave("call-1000")]),
        (
            "deny",
            vec![w.clone(), wave("call-1000"), "none".to_string()],
        ),
        ("cancel-turn", vec![w.clone()]),
        ("send", vec![w.clone(), wave("hello")]),
        ("set-model", vec![w.clone(), wave("Alpha"), wave("alpha-1")]),
        ("set-effort", vec![w.clone(), wave("low")]),
    ];
    for (name, arguments) in commands {
        let answer = agent_command(&opened, name, &arguments);
        let EnvelopeBody::Error(error) = answer else {
            panic!("{name}: {answer:?}");
        };
        assert!(
            error.message.contains(&missing) && error.message.contains("not running"),
            "{name}: {}",
            error.message
        );
    }
    let asked = asked_of_the_agent(&log);
    assert!(!asked.contains(&"session/resume".to_string()), "{asked:?}");
    assert!(!asked.contains(&"session/list".to_string()), "{asked:?}");
}

/// A session that ended is not running: each agent command says so, and
/// none resumes it.
#[test]
fn an_ended_agent_session_is_not_running_and_is_not_resumed() {
    let (opened, session, log) = a_logged_session();
    let answer = opened.answered(
        "terminate-session",
        serde_json::json!({ "session_id": session }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    let id = horizon_workspace::SessionId::from_uuid(uuid::Uuid::parse_str(&session).unwrap());
    opened.until("the session closed", || {
        acp_requests(&log, "session/close").len() == 1
    });
    opened.until("the session let go of", || !opened.shell.keeps_hosted(id));
    opened.settle();
    opened.settle();
    let prompts = acp_requests(&log, "session/prompt").len();
    let w = wave(&session);
    let commands = [
        ("approve", vec![w.clone(), wave("call-1000")]),
        (
            "deny",
            vec![w.clone(), wave("call-1000"), "none".to_string()],
        ),
        ("cancel-turn", vec![w.clone()]),
        ("send", vec![w.clone(), wave("hello")]),
        ("set-model", vec![w.clone(), wave("Alpha"), wave("alpha-1")]),
        ("set-effort", vec![w.clone(), wave("low")]),
    ];
    for (name, arguments) in commands {
        let answer = agent_command(&opened, name, &arguments);
        let EnvelopeBody::Error(error) = answer else {
            panic!("{name}: {answer:?}");
        };
        assert!(
            error.message.contains(&session) && error.message.contains("not running"),
            "{name}: {}",
            error.message
        );
    }
    let asked = asked_of_the_agent(&log);
    assert!(!asked.contains(&"session/resume".to_string()), "{asked:?}");
    assert!(!asked.contains(&"session/list".to_string()), "{asked:?}");
    assert_eq!(
        acp_requests(&log, "session/prompt").len(),
        prompts,
        "{asked:?}"
    );
}

/// An approval nothing waits under is an error naming it; one that waits
/// is approved or denied, and a turn cancelled when none is under way is a
/// success.
#[test]
fn an_approval_that_is_not_waiting_is_an_error() {
    let (opened, session, log) = a_logged_session();
    let w = wave(&session);
    let answer = agent_command(&opened, "approve", &[w.clone(), wave("call-1000")]);
    let EnvelopeBody::Error(error) = answer else {
        panic!("{answer:?}");
    };
    assert!(error.message.contains("call-1000"), "{}", error.message);
    let reason = format!("some({})", wave("why not"));
    let answer = agent_command(&opened, "deny", &[w.clone(), wave("call-1000"), reason]);
    let EnvelopeBody::Error(error) = answer else {
        panic!("{answer:?}");
    };
    assert!(error.message.contains("call-1000"), "{}", error.message);
    assert!(
        !(acp_requests(&log, "session/prompt")
            .iter()
            .any(|request| request["params"]["prompt"][0]["text"] == "why not")),
        "the reason was sent"
    );
    let answer = agent_command(&opened, "cancel-turn", std::slice::from_ref(&w));
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");

    let answer = agent_command(&opened, "send", &[w.clone(), wave("ask")]);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    opened.until("the approval", || !opened.all("approval").is_empty());
    let answer = agent_command(&opened, "approve", &[w.clone(), wave("call-1000")]);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    opened.until("the approval's answer", || {
        opened.text().contains("approved")
    });
    let answer = agent_command(&opened, "approve", &[w.clone(), wave("call-1000")]);
    std::assert_matches!(answer, EnvelopeBody::Error(_), "{answer:?}");

    let answer = agent_command(&opened, "send", &[w.clone(), wave("ask")]);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    opened.until("the second approval", || !opened.all("approval").is_empty());
    let answer = agent_command(
        &opened,
        "deny",
        &[w.clone(), wave("call-1001"), "none".to_string()],
    );
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    opened.until("the denial", || opened.text().contains("denied"));
}

/// A model or effort the session does not offer is an error naming it; one
/// it offers is set, and one the agent refuses is an error too.
#[test]
fn a_model_or_effort_not_offered_is_an_error() {
    let (opened, session, log) = a_logged_session();
    let w = wave(&session);
    let answer = agent_command(
        &opened,
        "set-model",
        &[w.clone(), wave("Alpha"), wave("nope")],
    );
    let EnvelopeBody::Error(error) = answer else {
        panic!("{answer:?}");
    };
    assert!(
        error.message.contains("Alpha") && error.message.contains("nope"),
        "{}",
        error.message
    );
    let answer = agent_command(
        &opened,
        "set-model",
        &[w.clone(), wave("Gamma"), wave("alpha-1")],
    );
    let EnvelopeBody::Error(error) = answer else {
        panic!("{answer:?}");
    };
    assert!(
        error.message.contains("Gamma") && error.message.contains("alpha-1"),
        "{}",
        error.message
    );
    let answer = agent_command(&opened, "set-effort", &[w.clone(), wave("turbo")]);
    let EnvelopeBody::Error(error) = answer else {
        panic!("{answer:?}");
    };
    assert!(error.message.contains("turbo"), "{}", error.message);

    let answer = agent_command(
        &opened,
        "set-model",
        &[w.clone(), wave("Alpha"), wave("alpha-2")],
    );
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    let answer = agent_command(&opened, "set-effort", &[w.clone(), wave("low")]);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    let answer = agent_command(
        &opened,
        "set-model",
        &[w.clone(), wave("Alpha"), wave("refused")],
    );
    let EnvelopeBody::Error(error) = answer else {
        panic!("{answer:?}");
    };
    assert!(error.message.contains("refused"), "{}", error.message);

    let set: Vec<(String, String)> = (acp_requests(&log, "session/set_config_option").iter())
        .map(|request| {
            let params = &request["params"];
            let value = params["value"].as_str().unwrap_or_default();
            let id = params["configId"].as_str().unwrap_or_default();
            (id.to_string(), value.to_string())
        })
        .collect();
    assert!(
        set.contains(&("model".to_string(), "alpha-2".to_string())),
        "{set:?}"
    );
    assert!(
        set.contains(&("effort".to_string(), "low".to_string())),
        "{set:?}"
    );
    assert!(
        !set.iter()
            .any(|(_, value)| value == "nope" || value == "turbo"),
        "{set:?}"
    );
}

/// A send answers once the session is found and the prompt sent, not
/// waiting for the agent to take it, and what follows it reaches the
/// session after it.
#[test]
fn a_send_answers_once_sent_and_what_follows_reaches_the_session_after_it() {
    let (mut opened, session, log) = a_logged_session();
    let gate_scratch = support::scratch();
    let gate = gate_scratch.path().join("gate");
    opened._scratch.push(gate_scratch);
    let prompt = format!("hold {}", gate.display());
    let w = wave(&session);
    let (answer, answers) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "plugin-command".to_string(),
        args: serde_json::json!({
            "extension": "agent", "name": "send",
            "arguments": [w.clone(), wave(&prompt)],
        }),
    });
    (opened.shell).control_answering(&request, move |body| _ = answer.send(body));
    // (The agent answers the prompt only once the file is there: a send
    // that waited for that would not answer at all.)
    let mut sent = None;
    opened.until("the send answered", || {
        sent = answers.try_recv().ok();
        sent.is_some()
    });
    let sent = sent.expect("the send's answer");
    std::assert_matches!(sent, EnvelopeBody::Answered { ref text } if text.is_empty(), "{sent:?}");
    assert!(!gate.exists(), "the gate was open");
    assert!(
        !opened.text().contains("let go"),
        "the agent had answered the prompt already"
    );
    let answer = agent_command(
        &opened,
        "set-model",
        &[w.clone(), wave("Alpha"), wave("alpha-2")],
    );
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    let requests = acp_log(&log);
    let prompt_at = (requests.iter())
        .position(|request| {
            request["method"] == "session/prompt"
                && request["params"]["prompt"][0]["text"] == prompt.as_str()
        })
        .expect("the prompt asked");
    let set_at = (requests.iter())
        .position(|request| request["method"] == "session/set_config_option")
        .expect("the option asked");
    assert!(prompt_at < set_at, "{requests:?}");
    std::fs::write(&gate, "").unwrap();
    opened.until("the held prompt answered", || {
        opened.text().contains("let go")
    });
}

/// A session the workspace is resuming is waited for: a command sent while
/// the agent has not answered `session/resume` yet goes to it once it has.
#[test]
fn an_agent_command_waits_for_a_session_being_resumed() {
    use horizon_workspace::SessionKind;
    let session = horizon_workspace::SessionId::new();
    let id = session.as_uuid().to_string();
    let scratch = support::scratch();
    let log = scratch.path().join("requests.jsonl");
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = vec![
        "--session".to_string(),
        id.clone(),
        "--history".to_string(),
        "1".to_string(),
        "--request-log".to_string(),
        log.to_string_lossy().into_owned(),
        "--slow-resume".to_string(),
        "500".to_string(),
    ];
    let mut model = Workspace::mvp();
    model.register_detached_session(SessionKind::hosted("agent"), session);
    model.close_active_tab();
    let mut opened = open_shell_with(agents, model);
    opened._scratch.push(scratch);
    opened.until("the resume asked", || {
        acp_requests(&log, "session/resume").len() == 1
    });
    let answer = agent_command(&opened, "send", &[wave(&id), wave("while resuming")]);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text.is_empty(), "{answer:?}");
    opened.until("the prompt", || {
        acp_requests(&log, "session/prompt")
            .iter()
            .any(|request| request["params"]["prompt"][0]["text"] == "while resuming")
    });
    assert_eq!(acp_requests(&log, "session/resume").len(), 1);
}

/// A session the workspace terminates while its resume is still under way
/// is not left held by its extension: once the resume answers, the agent is
/// asked to close the session.
#[test]
fn a_session_terminated_while_its_resume_is_under_way_is_closed_at_its_agent() {
    use horizon_workspace::SessionKind;
    let session = horizon_workspace::SessionId::new();
    let id = session.as_uuid().to_string();
    let scratch = support::scratch();
    let log = scratch.path().join("requests.jsonl");
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = vec![
        "--session".to_string(),
        id.clone(),
        "--request-log".to_string(),
        log.to_string_lossy().into_owned(),
        "--slow-resume".to_string(),
        "500".to_string(),
    ];
    let mut model = Workspace::mvp();
    model.register_detached_session(SessionKind::hosted("agent"), session);
    model.close_active_tab();
    let mut opened = open_shell_with(agents, model);
    opened._scratch.push(scratch);
    opened.until("the resume asked", || {
        acp_requests(&log, "session/resume").len() == 1
    });
    let answer = opened.answered("terminate-session", serde_json::json!({ "session_id": id }));
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the session closed at its agent", || {
        acp_requests(&log, "session/close").len() == 1
    });
    opened.settle();
    assert!(!opened.shell.keeps_hosted(session));
    let asked = asked_of_the_agent(&log);
    let resume = (asked.iter())
        .position(|method| method == "session/resume")
        .expect("the resume");
    let close = (asked.iter())
        .position(|method| method == "session/close")
        .expect("the close");
    assert!(resume < close, "{asked:?}");
}

fn open_logging_agent(session: horizon_workspace::SessionId) -> (Opened, PathBuf) {
    let scratch = support::scratch();
    let log = scratch.path().join("requests.jsonl");
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = vec![
        "--session".to_string(),
        session.as_uuid().to_string(),
        "--request-log".to_string(),
        log.to_str().unwrap().to_string(),
    ];
    let mut workspace = Workspace::mvp();
    workspace.close_active_tab();
    let mut opened = open_shell_with(agents, workspace);
    opened._scratch.push(scratch);
    (opened, log)
}

/// The requests the agent logged, in order.
fn acp_log(log: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .collect()
}

fn acp_requests(log: &Path, method: &str) -> Vec<serde_json::Value> {
    (acp_log(log).into_iter())
        .filter(|request| request["method"] == method)
        .collect()
}

fn skips_first_prompt(prompt: &str) {
    let (mut opened, log) = open_logging_agent(horizon_workspace::SessionId::new());
    opened.session = named(opened.answered(
        "new",
        serde_json::json!({
            "plugin": "agent", "directory": "/tmp", "activate": true,
            "named": { "prompt": prompt },
        }),
    ));
    opened.send("first real prompt");
    opened.until("the answer to the real prompt", || {
        opened.text().contains("answer to: first real prompt")
    });
    let prompts = acp_requests(&log, "session/prompt");
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert_eq!(
        prompts[0]["params"]["prompt"][0]["text"],
        "first real prompt"
    );
}

#[test]
fn an_empty_first_prompt_is_not_sent() {
    skips_first_prompt("");
}

#[test]
fn a_blank_first_prompt_is_not_sent() {
    skips_first_prompt(" \t\n");
}

/// An agent session the workspace kept from its last run is resumed from
/// the agent once the extensions are read: the session list shows what
/// it is about.
#[test]
fn a_kept_agent_session_is_resumed_from_the_agent() {
    use horizon_workspace::{SessionId, SessionKind};
    let session = SessionId::new();
    unsafe {
        std::env::set_var("HORIZON_SCRIPTED_HISTORY", "2");
        std::env::set_var("HORIZON_SCRIPTED_SESSION", session.as_uuid().to_string());
    }
    let mut model = Workspace::mvp();
    model.register_detached_session(SessionKind::hosted("agent"), session);
    let opened = open_shell(scripted(), model);
    opened.until("the session's title", || {
        opened.shell.model.with_untracked(|model| {
            (model.session_summaries().into_iter())
                .any(|summary| summary.id == session && summary.title == "question 1")
        })
    });
    assert!(opened.shell.keeps_hosted(session));
}

#[test]
fn a_restored_agent_pane_and_workspace_follow_the_same_session() {
    use horizon_workspace::{SessionId, SessionKind};

    let session = SessionId::new();
    let id = session.as_uuid().to_string();
    let scratch = support::scratch();
    let log = scratch.path().join("requests.jsonl");
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = vec![
        "--session".into(),
        id.clone(),
        "--history".into(),
        "1".into(),
        "--title".into(),
        "Restored title".into(),
        "--request-log".into(),
        log.to_str().unwrap().into(),
    ];
    let mut model = Workspace::mvp();
    model.close_active_tab();
    model.register_detached_session(SessionKind::hosted("agent"), session);
    model
        .attach_existing_session_to_split_activated(session, true)
        .unwrap();
    model.set_session_derived_title(session, Some("Saved title"));
    let saved = model.to_persisted_json().unwrap();
    let model = Workspace::from_persisted_json(&saved).unwrap();
    let mut opened = open_shell_with(agents, model);
    opened._scratch.push(scratch);
    opened.session = id;

    opened.until("the restored transcript", || {
        opened.text().contains("answer 1")
    });
    opened.until("the restored title", || {
        opened.text().contains("Restored title")
    });
    let status = |expected: &str| {
        opened.model(|model| {
            model
                .session_activity(session)
                .is_some_and(|activity| activity.state() == expected)
        })
    };
    opened.until("the restored status", || status("completed"));
    opened.send("ask");
    opened.until("the approval in the restored pane", || {
        !opened.all("approval").is_empty()
    });
    opened.until("the resumed turn's status", || status("running"));
    assert!(opened.shell.execute_plugin("approve-tool-call"));
    opened.until("the approval's answer in the restored pane", || {
        opened.text().contains("approved")
    });
    opened.until("the resumed turn completed", || status("completed"));
    assert_eq!(acp_requests(&log, "session/resume").len(), 1);
}

/// Horizon's own agent, the scripted agent, and a configuration whose
/// agent extension's settings name another, `other`, the scripted agent
/// too: the other names its session `session` and begins its answers
/// `other: `.
fn two_agents(
    session: &str,
) -> (
    horizon::agent_program::AgentProgram,
    horizon_config::RawConfig,
) {
    let mut config = horizon_config::RawConfig::default();
    name_other(&mut config, session);
    let agents = horizon::agent_program::AgentProgram::own(scripted());
    (agents, config)
}

/// Names `other` in the agent extension's settings of `config`
/// ([`two_agents`]).
fn name_other(config: &mut horizon_config::RawConfig, session: &str) {
    let command = [
        scripted().to_string_lossy().into_owned(),
        "--name".to_string(),
        "other".to_string(),
        "--session".to_string(),
        session.to_string(),
    ];
    let entry = toml::to_string(&toml::Table::from_iter([(
        "command".to_string(),
        toml::Value::from(command.to_vec()),
    )]))
    .unwrap();
    support::name_agent(config, "other", &entry);
}

/// The session a `new` request answered is named.
fn named(answer: EnvelopeBody) -> String {
    let EnvelopeBody::Ok {
        session_id: Some(session),
    } = answer
    else {
        panic!("{answer:?}");
    };
    session
}

/// With several agents, a new agent session asks which it is of, over the
/// workspace, and is of the one picked. The other agent names its session
/// by what is not a UUID: the workspace knows it by a UUID made from it,
/// and reaches it by that.
#[test]
fn a_new_session_asks_which_agent_it_is_of_when_there_are_several() {
    use horizon::workspace::Modal;
    let (agents, config) = two_agents("other-session");
    let mut opened = open_shell_in(agents, Workspace::mvp(), config);
    // (Answered once the session is named: after the pick.)
    let (answer, answers) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
    });
    (opened.shell).control_answering(&request, move |body| _ = answer.send(body));
    opened.until("the agents to pick among", || {
        matches!(opened.shell.modal(), Some(Modal::Extension(_))) && opened.text().contains("other")
    });
    opened.settle();
    assert!(opened.text().contains("rad"), "{}", opened.text());
    // Horizon's own is first; the other is the next.
    opened.press(NamedKey::ArrowDown, Code::ArrowDown, false);
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the picker left", || opened.shell.modal().is_none());
    let answer = std::cell::RefCell::new(None);
    opened.until("the session named", || {
        let mut answer = answer.borrow_mut();
        if answer.is_none() {
            *answer = answers.try_recv().ok();
        }
        answer.is_some()
    });
    let session = named(answer.into_inner().unwrap());
    assert_ne!(session, "other-session");
    assert!(uuid::Uuid::parse_str(&session).is_ok(), "{session}");
    opened.session = session;
    opened.until("the view", || !opened.all("composer").is_empty());
    opened.send("hi");
    opened.until("the other agent's answer", || {
        opened.text().contains("other: answer to: hi")
    });
}

#[test]
fn both_names_start_the_same_overridden_bundled_agent() {
    for (configured, requested) in [("horizon", "rad-agent"), ("rad-agent", "horizon")] {
        let agents = horizon::agent_program::AgentProgram::own(scripted());
        let mut config = horizon_config::RawConfig::default();
        let entry = format!("command = [{:?}, '--name', 'override']", scripted());
        support::name_agent(&mut config, configured, &entry);
        let mut opened = open_shell_in(agents, Workspace::mvp(), config);
        opened.session = named(opened.answered(
            "new",
            serde_json::json!({
                "plugin": "agent", "directory": "/tmp", "activate": true,
                "arguments": [requested],
            }),
        ));
        opened.until("the view", || !opened.all("composer").is_empty());
        opened.send("hi");
        opened.until("the configured agent's answer", || {
            opened.text().contains("override: answer to: hi")
        });
        let id = horizon_workspace::SessionId::from_uuid(opened.session.parse().unwrap());
        opened.until("the bundled agent's short name", || {
            opened.model(|model| {
                matches!(
                    model.session_activity(id).map(|activity| &activity.doing),
                    Some(horizon_workspace::types::Doing::Hosted(hosted))
                        if hosted.app.as_deref() == Some("rad")
                )
            })
        });
    }
}

/// An agent named for a new session is not asked about; Escape on the
/// question starts no session, and the workspace keeps nothing of it.
#[test]
fn a_new_session_of_the_agent_named_is_not_asked_about() {
    use horizon::workspace::Modal;
    let (agents, config) = two_agents("other-session");
    let mut opened = open_shell_in(agents, Workspace::mvp(), config);
    let session = named(opened.answered(
        "new",
        serde_json::json!({
            "plugin": "agent", "directory": "/tmp", "activate": true,
            "arguments": ["other"],
        }),
    ));
    assert!(opened.shell.modal().is_none());
    opened.session = session;
    opened.until("the view", || !opened.all("composer").is_empty());
    opened.send("hi");
    opened.until("the other agent's answer", || {
        opened.text().contains("other: answer to: hi")
    });

    let (answer, answers) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
    });
    let sessions = || (opened.shell.model).with_untracked(|model| model.session_summaries().len());
    let before = sessions();
    (opened.shell).control_answering(&request, move |body| _ = answer.send(body));
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Extension(_)))
    });
    assert_eq!(sessions(), before + 1, "the session to be started");
    opened.settle();
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the question left", || opened.shell.modal().is_none());
    let answer = std::cell::RefCell::new(None);
    opened.until("the refusal", || {
        let mut answer = answer.borrow_mut();
        if answer.is_none() {
            *answer = answers.try_recv().ok();
        }
        answer.is_some()
    });
    std::assert_matches!(answer.into_inner(), Some(EnvelopeBody::Error(_)));
    opened.until("the session gone", || sessions() == before);
}

/// A `new` request for a session of the other agent, and where its
/// answer comes.
fn ask_for_the_other(opened: &Opened) -> std::sync::mpsc::Receiver<EnvelopeBody> {
    let (answer, answers) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({
            "plugin": "agent", "directory": "/tmp", "activate": true,
            "arguments": ["other"],
        }),
    });
    (opened.shell).control_answering(&request, move |body| _ = answer.send(body));
    answers
}

/// What `answers` brings, waited for.
fn the_answer(opened: &Opened, answers: &std::sync::mpsc::Receiver<EnvelopeBody>) -> EnvelopeBody {
    let answer = std::cell::RefCell::new(None);
    opened.until("the answer", || {
        let mut answer = answer.borrow_mut();
        if answer.is_none() {
            *answer = answers.try_recv().ok();
        }
        answer.is_some()
    });
    answer.into_inner().unwrap()
}

/// Another maker's agent is started once the extension's person permits
/// its program: asked over the workspace with the command whole, and what
/// is permitted is written to the configuration and not asked again.
#[test]
fn another_agents_program_is_started_once_its_person_permits_it() {
    use horizon::workspace::Modal;
    let scratch = support::scratch();
    let file = scratch.path().join("config.toml");
    let permits = horizon::permits::Permits::new(&Default::default(), Some(file.clone()));
    // (A picture for a person is in this machine's theme.)
    let dump = std::env::var_os("HORIZON_TEST_DUMP");
    let mut config = match &dump {
        Some(_) => horizon_config::RawConfig {
            theme: horizon_config::load().theme.clone(),
            ..Default::default()
        },
        None => Default::default(),
    };
    name_other(&mut config, "other-session");
    let mut opened = open_shell_opening(
        &[],
        Opening {
            agent_program: Some(Arc::new(two_agents("other-session").0)),
            starter: Some(Arc::new(horizon::process::Starter::default())),
            permits: Some(Arc::new(permits)),
            config,
            ..Opening::default()
        },
    );
    opened._scratch.push(scratch);
    let program = scripted().to_string_lossy().into_owned();
    let answers = ask_for_the_other(&opened);
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    opened.settle();
    let text = opened.text();
    assert!(text.contains("Let “Agent” start"), "{text}");
    if let Some(path) = dump {
        horizon_ui::testing::paint(&opened.app).write_ppm(path);
    }
    assert!(text.contains(&format!("{program} --name other")), "{text}");
    opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        key: Key::Character("y".into()),
        code: Code::KeyY,
        modifiers: Modifiers::default(),
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
        text: Some("y".into()),
    }));
    opened.app.resolve();
    opened.until("the question left", || opened.shell.modal().is_none());
    opened.session = named(the_answer(&opened, &answers));
    opened.until("the view", || !opened.all("composer").is_empty());
    opened.send("hi");
    opened.until("the other agent's answer", || {
        opened.text().contains("other: answer to: hi")
    });

    let written = std::fs::read_to_string(&file).unwrap();
    let config = horizon_config::parse(&written).unwrap();
    assert_eq!(config.grants.extension["agent"].start, [program]);
    // (Not asked again: the answer comes with nothing over the workspace.)
    let answers = ask_for_the_other(&opened);
    named(the_answer(&opened, &answers));
    assert!(opened.shell.modal().is_none());
}

/// Refused, the program is not started and the session does not start;
/// the refusal is not kept, and the next start asks again.
#[test]
fn another_agents_program_refused_is_not_started_and_is_asked_for_again() {
    use horizon::workspace::Modal;
    let permits = horizon::permits::Permits::new(&Default::default(), None);
    let (agents, config) = two_agents("other-session");
    let opened = open_shell_opening(
        &[],
        Opening {
            agent_program: Some(Arc::new(agents)),
            starter: Some(Arc::new(horizon::process::Starter::default())),
            permits: Some(Arc::new(permits)),
            config,
            ..Opening::default()
        },
    );
    let sessions = || (opened.shell.model).with_untracked(|model| model.session_summaries().len());
    let before = sessions();
    let answers = ask_for_the_other(&opened);
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    opened.settle();
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the question left", || opened.shell.modal().is_none());
    let answer = the_answer(&opened, &answers);
    let EnvelopeBody::Error(error) = &answer else {
        panic!("{answer:?}");
    };
    assert!(format!("{error:?}").contains("was refused"), "{error:?}");
    opened.until("the session gone", || sessions() == before);

    let _answers = ask_for_the_other(&opened);
    opened.until("the question again", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
}

/// Sessions of an agent asked for at once are of its one start: refused,
/// its person is asked once, and each is told so.
#[test]
fn sessions_of_an_agent_asked_for_at_once_are_refused_together() {
    use horizon::workspace::Modal;
    let permits = horizon::permits::Permits::new(&Default::default(), None);
    let (agents, config) = two_agents("other-session");
    let opened = open_shell_opening(
        &[],
        Opening {
            agent_program: Some(Arc::new(agents)),
            starter: Some(Arc::new(horizon::process::Starter::default())),
            permits: Some(Arc::new(permits)),
            config,
            ..Opening::default()
        },
    );
    let asked = [ask_for_the_other(&opened), ask_for_the_other(&opened)];
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    opened.settle();
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the question left", || opened.shell.modal().is_none());
    for answers in &asked {
        let answer = the_answer(&opened, answers);
        let EnvelopeBody::Error(error) = &answer else {
            panic!("{answer:?}");
        };
        assert!(format!("{error:?}").contains("was refused"), "{error:?}");
    }
    opened.settle();
    assert!(opened.shell.modal().is_none());
}

/// A shell whose configuration names an agent `other` by the ACP
/// registry's id `scripted-acp`, whose requests are answered by the test:
/// the registry's index lists the scripted agent as a binary for this
/// machine, with `digest` (the binary's own where none is given), and the
/// binary is the scripted agent's file. Its person has permitted the
/// fetches; the shell, and the data home the registry is kept in.
fn with_an_agent_of_the_registry(digest: Option<&str>) -> (Opened, PathBuf) {
    let (opened, data, _) = with_an_agent_of_the_registry_counted(digest);
    (opened, data)
}

/// [`with_an_agent_of_the_registry`], and how many times the binary was
/// asked for.
fn with_an_agent_of_the_registry_counted(
    digest: Option<&str>,
) -> (Opened, PathBuf, Arc<std::sync::atomic::AtomicUsize>) {
    let registry = with_a_registry(digest, &["other"]);
    (registry.opened, registry.data, registry.downloads)
}

/// A shell over a registry the test serves.
struct Registry {
    opened: Opened,
    /// The data home the registry is kept in.
    data: PathBuf,
    /// How many times the binary was asked for.
    downloads: Arc<std::sync::atomic::AtomicUsize>,
    /// The version the index names of its agent, as it is fetched next.
    version: Arc<std::sync::Mutex<String>>,
    /// Whether the index names the binary in a tarball, as it is fetched
    /// next: one whose first entry is its root, `./`.
    tarball: Arc<std::sync::atomic::AtomicBool>,
    /// The file the extension's settings are written to.
    settings: PathBuf,
}

/// [`with_an_agent_of_the_registry`], the configuration naming the agent
/// by each of `named`.
fn with_a_registry(digest: Option<&str>, named: &[&str]) -> Registry {
    let downloads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let downloaded = downloads.clone();
    let version = Arc::new(std::sync::Mutex::new("1.0.0".to_string()));
    let served = version.clone();
    let tarball = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let in_tarball = tarball.clone();
    use sha2::Digest;
    let binary = std::fs::read(scripted()).unwrap();
    let packed = tarball_of(&binary);
    let digest_of = |bytes: &[u8]| -> String {
        (sha2::Sha256::digest(bytes).iter())
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    let own = digest_of(&binary);
    let digest = digest.unwrap_or(&own).to_string();
    let packed_digest = digest_of(&packed);
    let index = move || {
        let (archive, digest) = match in_tarball.load(std::sync::atomic::Ordering::SeqCst) {
            true => ("https://dl.example/scripted-agent.tar.bz2", &packed_digest),
            false => ("https://dl.example/scripted-agent", &digest),
        };
        let index = serde_json::json!({
            "version": "1.0.0",
            "agents": [{
                "id": "scripted-acp",
                "name": "Scripted",
                "version": *served.lock().unwrap(),
                "description": "An agent the test scripts",
                "icon": "https://cdn.agentclientprotocol.com/registry/v1/latest/scripted-acp.svg",
                "distribution": { "binary": { horizon::agent_program::platform(): {
                    "archive": archive,
                    "cmd": "./scripted-agent",
                    "args": ["--name", "other", "--session", "other-session"],
                    "sha256": digest,
                } } },
            }],
        });
        serde_json::to_vec(&index).unwrap()
    };
    let icon = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#.to_vec();
    let fetcher: horizon::fetch::Fetcher = Arc::new(move |request| {
        let index = index();
        let url = request.uri().to_string();
        let body = match url.as_str() {
            "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json" => &index,
            "https://cdn.agentclientprotocol.com/registry/v1/latest/scripted-acp.svg" => &icon,
            "https://dl.example/scripted-agent" => {
                downloaded.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                &binary
            }
            "https://dl.example/scripted-agent.tar.bz2" => {
                downloaded.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                &packed
            }
            _ => return Err(format!("{url}: not there")),
        };
        let (sent, given) = tokio::sync::mpsc::unbounded_channel();
        for piece in body.chunks(256 * 1024) {
            sent.send(piece.to_vec()).unwrap();
        }
        Ok(http::Response::new(given))
    });
    let agents = horizon::agent_program::AgentProgram::own(scripted());
    let mut config = support::permitting("agent", &agents);
    for name in named {
        support::name_agent(&mut config, name, "registry = \"scripted-acp\"");
    }
    let grant = config.grants.extension.get_mut("agent").unwrap();
    grant.fetch = ["cdn.agentclientprotocol.com", "dl.example"]
        .map(String::from)
        .to_vec();
    let scratch = support::scratch();
    let settings = scratch.path().join("config.toml");
    let mut opened = open_shell_opening(
        &[],
        Opening {
            agent_program: Some(Arc::new(agents)),
            starter: Some(Arc::new(horizon::process::Starter::default())),
            fetcher: Some(fetcher),
            config,
            settings_file: Some(settings.clone()),
            ..Opening::default()
        },
    );
    opened._scratch.push(scratch);
    let data = PathBuf::from(std::env::var_os("HORIZON_DATA_HOME").unwrap());
    let _ = std::fs::remove_dir_all(data.join("horizon/agent/registry"));
    Registry {
        opened,
        data,
        downloads,
        version,
        tarball,
        settings,
    }
}

/// `binary` as `scripted-agent` in a tarball compressed with bzip2, its
/// entries named as `tar -C dir .` names them: first `./`, then
/// `./scripted-agent`.
fn tarball_of(binary: &[u8]) -> Vec<u8> {
    let header = |name: &str, kind: tar::EntryType, mode: u32, size: usize| {
        let mut header = tar::Header::new_gnu();
        header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(mode);
        header.set_size(size as u64);
        header.set_cksum();
        header
    };
    let mut packed = tar::Builder::new(Vec::new());
    (packed.append(&header("./", tar::EntryType::Directory, 0o755, 0), &[][..])).unwrap();
    let program = header(
        "./scripted-agent",
        tar::EntryType::Regular,
        0o755,
        binary.len(),
    );
    packed.append(&program, binary).unwrap();
    let tar = packed.into_inner().unwrap();
    let mut compressed = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    std::io::Write::write_all(&mut compressed, &tar).unwrap();
    compressed.finish().unwrap()
}

impl Registry {
    /// A pane of the list of agents, with the keys.
    fn list(&self) {
        let answer = self.opened.shell.control(&ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({ "plugin": "agent.agents", "directory": "/", "activate": true }),
        }));
        std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
        self.opened
            .until("the list", || self.opened.text().contains("Agent Settings"));
    }

    /// A key, to the list.
    fn key(&self, key: &str, shift: bool) {
        let modifiers = match shift {
            true => keyboard_types::Modifiers::SHIFT,
            false => keyboard_types::Modifiers::empty(),
        };
        let key = match key {
            "enter" => keyboard_types::Key::Named(NamedKey::Enter),
            key => keyboard_types::Key::Character(key.into()),
        };
        horizon_ui::testing::key_with(&self.opened.app, key, modifiers);
    }

    /// Waits until the list says `text`.
    fn says(&self, text: &str) {
        self.opened
            .until(text, || self.opened.text().contains(text));
    }

    /// Where the agent's binary is unpacked.
    fn unpacked(&self) -> PathBuf {
        self.data.join("horizon/agent/registry/scripted-acp")
    }
}

/// The list of agents has the registry's index fetched where none is
/// kept, installs the chosen agent of it -- named in the settings by its
/// id, its binary unpacked -- and removes it: its entry and what was
/// unpacked taken away.
#[test]
fn an_agent_of_the_registry_is_installed_and_removed_from_the_list() {
    let registry = with_a_registry(None, &[]);
    registry.list();
    registry.says("The ACP registry's index has not been fetched.");
    registry.key("u", false);
    registry.says("An agent the test scripts");
    assert!(registry.opened.text().contains("Install"));
    // (Horizon's own is first: the registry's is under it.)
    registry.key("j", false);
    registry.key("enter", false);
    registry.says("Installed scripted-acp");
    assert!(registry.opened.text().contains("Remove"));
    assert!(registry.unpacked().join("scripted-agent").is_file());
    let written = || std::fs::read_to_string(&registry.settings).unwrap_or_default();
    assert_eq!(
        written(),
        "[extension.agent.agents.scripted-acp]\nregistry = \"scripted-acp\"\n"
    );

    registry.key("x", false);
    registry.says("Removed scripted-acp");
    assert!(!written().contains("scripted-acp"), "{}", written());
    assert!(!registry.unpacked().exists());
    assert!(registry.opened.text().contains("Install"));
}

/// An agent of the registry whose binary is in a tarball naming its root,
/// `./`, as its first entry is unpacked there and installed.
#[test]
fn an_agent_in_a_tarball_naming_its_root_is_installed() {
    use std::os::unix::fs::PermissionsExt;
    let registry = with_a_registry(None, &[]);
    (registry.tarball).store(true, std::sync::atomic::Ordering::SeqCst);
    registry.list();
    registry.key("u", false);
    registry.says("An agent the test scripts");
    registry.key("j", false);
    registry.key("enter", false);
    registry.says("Installed scripted-acp");
    let program = registry.unpacked().join("scripted-agent");
    let mode = std::fs::metadata(&program).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "{mode:o}");
}

/// An agent of the registry that cannot be made ready stays named in the
/// settings, its row saying why and offering to try again or to remove
/// it; removed, the settings name it no more.
#[test]
fn an_agent_that_fails_to_install_says_why_and_is_removed_when_asked() {
    let registry = with_a_registry(Some(&"0".repeat(64)), &[]);
    registry.list();
    registry.key("u", false);
    registry.says("An agent the test scripts");
    registry.key("j", false);
    registry.key("enter", false);
    registry.says("Retry");
    let text = registry.opened.text();
    assert!(text.contains("its digest is not the registry's"), "{text}");
    assert!(!text.contains("An agent the test scripts"), "{text}");
    let written = || std::fs::read_to_string(&registry.settings).unwrap_or_default();
    assert!(written().contains("scripted-acp"), "{}", written());
    assert!(!registry.unpacked().exists());

    registry.key("x", false);
    registry.says("Removed scripted-acp");
    assert!(!written().contains("scripted-acp"), "{}", written());
    let text = registry.opened.text();
    assert!(
        text.contains("Install") && !text.contains("Retry"),
        "{text}"
    );
}

/// The registry's files follow the settings: an agent they name is made
/// ready with nobody asking for it, the index fetched for it, and what is
/// unpacked of an agent they do not name is taken away.
#[test]
fn the_registrys_files_follow_the_settings() {
    let registry = with_a_registry(None, &["other"]);
    let stray = registry.data.join("horizon/agent/registry/stray-acp");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join(".version"), "1.0.0").unwrap();
    registry.list();
    registry.says("An agent the test scripts");
    let program = registry.unpacked().join("scripted-agent");
    (registry.opened).until("the agent, unpacked", || program.is_file());
    registry.says("Remove");
    (registry.opened).until("the stray agent, gone", || !stray.exists());
    let downloads = registry.downloads.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(downloads, 1);
}

/// An entry of the registry the settings name twice is listed under each
/// name.
#[test]
fn an_agent_named_twice_is_listed_twice() {
    let registry = with_a_registry(None, &["other", "another"]);
    registry.list();
    registry.key("u", false);
    let both = || {
        let text = registry.opened.text();
        text.matches("An agent the test scripts").count() == 2
            && text.contains("as other")
            && text.contains("as another")
    };
    registry.opened.until("both rows", both);
    // (Each row is chosen by itself.)
    for _ in 0..2 {
        registry.key("j", false);
        registry.opened.settle();
        assert_eq!(registry.opened.all("selected").len(), 1);
    }
}

/// A search in the list of agents chooses the first row it finds when the
/// chosen one is hidden; taken back, the row chosen before is chosen
/// again.
#[test]
fn a_search_in_the_list_of_agents_chooses_the_first_found() {
    let agents = horizon::agent_program::AgentProgram::own(scripted());
    let mut config = horizon_config::RawConfig::default();
    for (name, command) in [("alpha", "zzone"), ("beta", "zztwo"), ("gamma", "three")] {
        support::name_agent(&mut config, name, &format!("command = [{command:?}]"));
    }
    let opened = open_shell_in(agents, Workspace::mvp(), config);
    let answer = opened.shell.control(&ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({ "plugin": "agent.agents", "directory": "/", "activate": true }),
    }));
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the list", || opened.text().contains("Agent Settings"));
    let rows = || {
        (opened.all("row").into_iter())
            .map(|row| opened.text_of(row))
            .collect::<Vec<_>>()
    };
    opened.until("the rows", || rows().len() == 4);
    for _ in 0..3 {
        opened.character("j");
    }
    let selected = || {
        let row = *opened.all("selected").first()?;
        Some(opened.text_of(row))
    };
    assert!(
        selected().is_some_and(|row| row.starts_with("gamma")),
        "{:?}",
        selected()
    );
    opened.character("/");
    opened.commit("zz");
    opened.until("the rows found", || rows().len() == 2);
    assert!(
        selected().is_some_and(|row| row.starts_with("alpha")),
        "{:?}",
        selected()
    );
    opened.key(Key::Named(NamedKey::Escape));
    opened.until("all of them", || rows().len() == 4);
    assert!(
        selected().is_some_and(|row| row.starts_with("gamma")),
        "{:?}",
        selected()
    );
}

/// The index fetched to look at leaves the one kept, and what was
/// unpacked, as they are, and says the version an installed agent would
/// come to; updating keeps it, and unpacks the agent again as it says.
#[test]
fn the_list_says_what_an_update_brings_and_takes_it_when_asked() {
    let registry = with_a_registry(None, &["other"]);
    registry.list();
    registry.key("u", false);
    registry.says("v1.0.0");
    registry.key("j", false);
    // (Unpacked once started, or made ready: here by an update of no
    // newer index.)
    registry.key("u", true);
    registry.says("Updated");
    let version = || std::fs::read_to_string(registry.unpacked().join(".version")).unwrap();
    assert_eq!(version(), "1.0.0");
    let downloads = || registry.downloads.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(downloads(), 1);

    *registry.version.lock().unwrap() = "1.1.0".to_string();
    registry.key("u", false);
    registry.says("1 of the installed");
    assert!(registry.opened.text().contains("→ v1.1.0"));
    assert_eq!((version().as_str(), downloads()), ("1.0.0", 1));

    registry.key("u", true);
    registry.says("Updated");
    assert_eq!((version().as_str(), downloads()), ("1.1.0", 2));
    assert!(!registry.opened.text().contains("→"));
}

/// An index looked at that changes none of the installed is kept there
/// and then: the list says the version an agent would be installed as,
/// and offers no update.
#[test]
fn an_index_that_changes_none_of_the_installed_is_kept_as_it_is_looked_at() {
    let registry = with_a_registry(None, &[]);
    registry.list();
    registry.key("u", false);
    registry.says("v1.0.0");
    *registry.version.lock().unwrap() = "1.1.0".to_string();
    registry.key("u", false);
    registry.says("none of the installed");
    registry.says("v1.1.0");
    let text = registry.opened.text();
    assert!(!text.contains("→") && !text.contains("Update 0"), "{text}");
    let kept = registry.data.join("horizon/agent/registry/registry.json");
    assert!(std::fs::read_to_string(kept).unwrap().contains("1.1.0"));
}

/// Sessions of an agent of the registry asked for at once, as a workspace
/// restored asks for its sessions, are of one process: the agent is
/// downloaded once, its person asked once, and each session answered.
#[test]
fn sessions_of_an_agent_of_the_registry_asked_for_at_once_share_one_start() {
    use horizon::workspace::Modal;
    let (opened, _data, downloads) = with_an_agent_of_the_registry_counted(None);
    let asked = [ask_for_the_other(&opened), ask_for_the_other(&opened)];
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    opened.settle();
    opened.permit();
    for answers in &asked {
        named(the_answer(&opened, answers));
    }
    assert!(opened.shell.modal().is_none());
    assert_eq!(downloads.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        agents_of(&_data.join("horizon/agent/registry/scripted-acp/scripted-agent")).len(),
        1
    );
}

/// An agent the configuration names by the ACP registry's id is downloaded
/// as the registry's index says, checked, made a program that can run, and
/// started once its person permits that program: a session of it is
/// answered by it, and shown by its entry's name and icon.
#[test]
fn an_agent_of_the_registry_is_downloaded_and_started_once_permitted() {
    use horizon::workspace::Modal;
    use std::os::unix::fs::PermissionsExt;
    let (mut opened, data) = with_an_agent_of_the_registry(None);
    let answers = ask_for_the_other(&opened);
    opened.until("the question", || {
        matches!(opened.shell.modal(), Some(Modal::Permit(_)))
    });
    opened.settle();
    let text = opened.text();
    assert!(text.contains("Let “Agent” start scripted-agent?"), "{text}");
    let kept = data.join("horizon/agent/registry");
    let program = kept.join("scripted-acp/scripted-agent");
    let mode = std::fs::metadata(&program).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "{mode:o}");
    assert!(kept.join("registry.json").is_file());
    assert_eq!(
        std::fs::read_to_string(kept.join("scripted-acp/.version")).unwrap(),
        "1.0.0"
    );
    opened.permit();
    opened.session = named(the_answer(&opened, &answers));
    opened.until("the view", || !opened.all("composer").is_empty());
    opened.send("hi");
    opened.until("the other agent's answer", || {
        opened.text().contains("other: answer to: hi")
    });
    let session = horizon_workspace::SessionId::from_uuid(opened.session.parse().unwrap());
    let shown = opened.model(|model| {
        let activity = model.session_activity(session).cloned();
        match activity.map(|activity| activity.doing) {
            Some(horizon_workspace::types::Doing::Hosted(hosted)) => {
                Some((hosted.app, hosted.icon))
            }
            _ => None,
        }
    });
    let (app, icon) = shown.expect("the session's activity");
    assert_eq!(app.as_deref(), Some("Scripted"));
    assert!(icon.is_some_and(|icon| icon.contains("<circle")));
}

/// A binary whose digest is not the registry's is not unpacked, and its
/// session does not start.
#[test]
fn an_agent_of_the_registry_whose_digest_differs_is_not_started() {
    let (opened, data) = with_an_agent_of_the_registry(Some(&"0".repeat(64)));
    let answers = ask_for_the_other(&opened);
    let answer = the_answer(&opened, &answers);
    let EnvelopeBody::Error(error) = &answer else {
        panic!("{answer:?}");
    };
    assert!(
        format!("{error:?}").contains("its digest is not the registry's"),
        "{error:?}"
    );
    assert!(!data.join("horizon/agent/registry/scripted-acp").exists());
    assert!(opened.shell.modal().is_none());
}

/// A kept session is resumed from the agent that lists it: here not
/// Horizon's own, which is asked first, but the other.
#[test]
fn a_kept_session_is_resumed_from_the_agent_that_has_it() {
    use horizon_workspace::{SessionId, SessionKind};
    let session = SessionId::new();
    unsafe { std::env::set_var("HORIZON_SCRIPTED_HISTORY", "2") };
    let mut model = Workspace::mvp();
    model.register_detached_session(SessionKind::hosted("agent"), session);
    let id = session.as_uuid().to_string();
    let (agents, config) = two_agents(&id);
    let opened = open_shell_in(agents, model, config);
    opened.until("the session's title", || {
        opened.shell.model.with_untracked(|model| {
            (model.session_summaries().into_iter())
                .any(|summary| summary.id == session && summary.title == "question 1")
        })
    });
    assert!(opened.shell.keeps_hosted(session));
}

/// The test's agent processes: this process's children run from `program`.
fn agents_of(program: &Path) -> Vec<u32> {
    let own = std::process::id();
    let listed = std::process::Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=", "-o", "ppid=", "-o", "args="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid: u32 = words.next()?.parse().ok()?;
            let parent: u32 = words.next()?.parse().ok()?;
            let command = words.collect::<Vec<_>>().join(" ");
            (parent == own && command.contains(&*program.to_string_lossy())).then_some(pid)
        })
        .collect()
}

/// A rebuilt agent's program takes the new sessions, and the older process
/// is let go of once nothing holds a session on it (the agent extension's
/// processes, `docs/agent-as-extension-design.md`).
#[test]
fn a_rebuilt_agent_takes_the_new_sessions_and_the_older_one_ends() {
    let scratch = support::scratch();
    let dir = scratch.path().to_path_buf();
    let program = dir.join("agent");
    let install = || {
        let fresh = dir.join("agent.new");
        std::fs::copy(scripted(), &fresh).unwrap();
        std::fs::rename(&fresh, &program).unwrap();
    };
    install();
    let mut opened = open_shell(program.clone(), Workspace::mvp());
    opened._scratch.push(scratch);
    let new = || {
        let answer = opened.answered(
            "new",
            serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
        );
        let EnvelopeBody::Ok {
            session_id: Some(session),
        } = answer
        else {
            panic!("{answer:?}");
        };
        session
    };
    let older = new();
    opened.until("one agent", || agents_of(&program).len() == 1);
    let older_agent = agents_of(&program)[0];

    install();
    let _newer = new();
    opened.until("an agent per build", || agents_of(&program).len() == 2);

    // The older session ends: nothing holds a session on the older
    // process, which is let go of.
    let answer = opened.shell.control(&ControlRequest::Invoke(Invoke {
        command: "terminate-session".to_string(),
        args: serde_json::json!({ "session_id": older }),
    }));
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the older agent to end", || {
        !agents_of(&program).contains(&older_agent)
    });
    assert_eq!(agents_of(&program).len(), 1, "the newer agent goes on");
}

/// The agent extension read again -- used from a file of its own
/// (`horizon extension use`), that file built again, and the shell's own
/// again (`horizon extension reset`) -- while its sessions are open: the
/// instance they were started in is let go of, its agent's process with
/// it, and a session started after is started in the instance that shows
/// it, and answers there. (The scripted agent lists only the session of
/// its own process: a view in another instance than the one that started
/// the session would not find it.)
struct ReadAgain {
    opened: Opened,
    program: PathBuf,
    dir: tempfile::TempDir,
    tried: PathBuf,
}

impl ReadAgain {
    /// A session that answered, over the scripted agent, one process of it.
    fn start() -> Self {
        let opened = open(0);
        let program = scripted();
        opened.send("first");
        opened.until("the first answer", || {
            opened.text().contains("answer to: first")
        });
        opened.until("one agent", || agents_of(&program).len() == 1);
        let dir = support::scratch();
        let tried = dir.path().join("agent.wasm");
        Self {
            opened,
            program,
            dir,
            tried,
        }
    }

    fn agents(&self) -> Vec<u32> {
        agents_of(&self.program)
    }

    /// The agent's processes there were `before` end, as the instance that
    /// started them is let go of.
    fn ended(&self, label: &str, before: Vec<u32>) {
        assert!(!before.is_empty());
        (self.opened).until(label, || {
            before.iter().all(|agent| !self.agents().contains(agent))
        });
    }

    /// A new session, sent `text`, answers it in its pane.
    fn answers(&self, text: &str) {
        let opened = &self.opened;
        let answer = opened.answered(
            "new",
            serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
        );
        let EnvelopeBody::Ok {
            session_id: Some(session),
        } = answer
        else {
            panic!("{answer:?}");
        };
        let answer = opened.answered(
            "plugin-command",
            serde_json::json!({
                "extension": "agent", "name": "send",
                "arguments": [format!("\"{session}\""), format!("\"{text}\"")],
            }),
        );
        std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
        let answered = format!("answer to: {text}");
        opened.until("the answer", || opened.text().contains(&answered));
        let shown = opened.text();
        assert!(
            shown.contains(&answered) && !shown.contains("no agent has the session"),
            "{shown}"
        );
    }

    /// The agent's extension used from a file, a copy of its build.
    fn use_from_a_file(&self) {
        std::fs::copy(agent_built(), &self.tried).unwrap();
        let answer = self.opened.answered(
            "extension-use",
            serde_json::json!({ "file": self.tried.to_string_lossy() }),
        );
        std::assert_matches!(answer, EnvelopeBody::Extensions(_), "{answer:?}");
    }
}

fn agent_built() -> PathBuf {
    support::extension("agent")
}

#[test]
fn a_session_started_after_the_agent_extension_is_used_from_a_file_answers() {
    let read_again = ReadAgain::start();
    let before = read_again.agents();
    read_again.use_from_a_file();
    read_again.ended("the agent before the use to end", before);
    read_again.answers("second");
}

/// That file built again: read again by itself.
#[test]
fn a_session_started_after_the_agent_extensions_file_is_built_again_answers() {
    let read_again = ReadAgain::start();
    read_again.use_from_a_file();
    read_again.answers("second");
    let before = read_again.agents();
    let fresh = read_again.dir.path().join("agent.wasm.new");
    std::fs::copy(agent_built(), &fresh).unwrap();
    std::fs::rename(&fresh, &read_again.tried).unwrap();
    read_again.ended("the agent before the build to end", before);
    read_again.answers("third");
}

/// The shell's own again.
#[test]
fn a_session_started_after_the_agent_extension_is_reset_answers() {
    let read_again = ReadAgain::start();
    read_again.use_from_a_file();
    read_again.answers("second");
    let before = read_again.agents();
    let answer =
        (read_again.opened).answered("extension-reset", serde_json::json!({ "name": "agent" }));
    std::assert_matches!(answer, EnvelopeBody::Extensions(_), "{answer:?}");
    read_again.ended("the agent before the reset to end", before);
    read_again.answers("fourth");
}

/// While an approval waits with nothing typed, the bar says that Enter
/// approves and Escape denies; once something is typed, that Enter sends
/// it and Escape leaves the field.
#[test]
fn the_bar_says_what_enter_and_escape_do_while_an_approval_waits() {
    let opened = open(1);
    opened.send("ask");
    opened.until("the approval", || !opened.all("approval").is_empty());
    opened.click(opened.field());
    // (The bar's text runs each key into what it does.)
    opened.until("the approval's keys", || {
        let text = opened.text();
        text.contains("enterapprove") && text.contains("escdeny")
    });
    opened.commit("a reason");
    opened.until("the field's keys", || {
        let text = opened.text();
        text.contains("entersend") && text.contains("escleave") && !text.contains("enterapprove")
    });
}

/// Paints an agent session's conversation -- the owner's messages, the
/// turns, the calls of one -- in this machine's theme, to `alone.ppm`, its
/// pane alone, and `beside.ppm`, beside a pane that has the focus, in the
/// directory `HORIZON_AGENT_OUT` names; with `HORIZON_AGENT_BUILT_IN` set,
/// in the built-in theme. Pictures for a person to look at; run by hand.
#[test]
#[ignore = "writes pictures for a person: set HORIZON_AGENT_OUT"]
fn paint_the_conversation() {
    let out = PathBuf::from(std::env::var("HORIZON_AGENT_OUT").expect("HORIZON_AGENT_OUT"));
    let opened = a_conversation(painted_config("HORIZON_AGENT_BUILT_IN"));
    std::fs::create_dir_all(&out).unwrap();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("alone.ppm"));
    opened.a_terminal_beside();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("beside.ppm"));
}

/// The plan the agent keeps is a line above the composer, opened by a
/// click; the context and cost it reports are said at the composer's
/// right.
#[test]
fn the_plan_is_kept_above_the_composer_and_the_usage_at_its_right() {
    let opened = open(0);
    opened.send("plan");
    opened.until("the plan", || !opened.all("plan-line").is_empty());
    let line = opened.text_of(opened.all("plan-line")[0]);
    assert!(
        line.contains("Keep the rows the cursor did not touch"),
        "{line}"
    );
    assert!(line.contains("3 left"), "{line}");
    assert!(opened.all("plan-items").is_empty());
    let usage = opened.text_of(opened.all("usage")[0]);
    assert!(usage.contains("84.2k/200k (42%) · $0.42"), "{usage}");

    opened.click(opened.all("plan-line")[0]);
    opened.until("its steps", || !opened.all("plan-items").is_empty());
    let steps = opened.text_of(opened.all("plan-items")[0]);
    assert!(steps.contains("Measure a full screen's frame"), "{steps}");
}

/// Paints the plan an agent keeps, and the context and cost it reports,
/// below a conversation in this machine's theme, to the directory
/// `HORIZON_AGENT_OUT` names: `plan-closed.ppm` with the plan's line alone,
/// `plan-open.ppm` with its steps open, and `plan-text-open.ppm` with a
/// Markdown plan open. Pictures for a person to look at; run by hand.
#[test]
#[ignore = "writes pictures for a person: set HORIZON_AGENT_OUT"]
fn paint_the_plan() {
    let out = PathBuf::from(std::env::var("HORIZON_AGENT_OUT").expect("HORIZON_AGENT_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let opened = a_conversation(painted_config("HORIZON_AGENT_BUILT_IN"));
    opened.send("plan");
    opened.until("the plan", || !opened.all("plan-line").is_empty());
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("plan-closed.ppm"));
    opened.click(opened.all("plan-line")[0]);
    opened.until("its steps", || !opened.all("plan-items").is_empty());
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("plan-open.ppm"));
    opened.send("plan text");
    opened.until("the Markdown plan", || {
        opened.text().contains("Paint only the rows that changed")
    });
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("plan-text-open.ppm"));
}

/// What is attached to a prompt and to a message sent, the files after an
/// `@`, and where a link goes, in this machine's theme. Pictures for a
/// person to look at; run by hand.
#[test]
#[ignore = "writes pictures for a person: set HORIZON_AGENT_OUT"]
fn paint_what_a_prompt_carries() {
    let out = PathBuf::from(std::env::var("HORIZON_AGENT_OUT").expect("HORIZON_AGENT_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let shot = std::fs::read(std::env::var("HORIZON_AGENT_SHOT").expect("HORIZON_AGENT_SHOT"))
        .expect("the picture to paste");
    let paste = |opened: &Opened| {
        let field = focused(opened).expect("the focus");
        assert!(horizon_ui::image_paste::paste(
            field,
            "image/png",
            shot.clone()
        ));
        opened.app.resolve();
    };
    let opened = open_given(0, painted_config("HORIZON_AGENT_BUILT_IN"), &["--images"]);
    let session = SessionId::from_uuid(opened.session.parse().unwrap());
    let here = std::env::current_dir().unwrap();
    (opened.shell.set_model).update(|model| model.set_session_start_directory(session, here));
    let composer = opened.all("composer")[0];
    opened.click(opened.field());
    for name in ["hosted.rs", "plugin.wit"] {
        opened.commit(&format!("@{name}"));
        opened.until("the file", || !commands_offered(&opened).is_empty());
        opened.press(NamedKey::Enter, Code::Enter, false);
        opened.until("the files put away", || {
            commands_offered(&opened).is_empty()
        });
    }
    paste(&opened);
    opened.until("three attached", || attached(&opened, composer).len() == 3);
    opened.commit("why does a new tab start here?");
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || opened.text().contains("answer to:"));
    opened.send("links x");
    opened.until("the reply", || opened.text().contains("Local file"));
    opened.commit("compare with @work");
    opened.until("the files", || !commands_offered(&opened).is_empty());
    paste(&opened);
    opened.settle();
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("1-attached.ppm"));
    opened.press(NamedKey::Escape, Code::Escape, false);
    let label = opened.all("link")[0];
    let (x, y) = horizon_ui::testing::middle(&opened.app, label);
    horizon_ui::testing::move_to(&opened.app, x, y);
    opened.until("the link's target", || {
        !opened.all("link-target").is_empty()
    });
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("2-link-target.ppm"));
}

/// The config a picture is painted in: this machine's, or the built-in one
/// when the variable `built_in` is set.
fn painted_config(built_in: &str) -> horizon_config::RawConfig {
    if std::env::var_os(built_in).is_some() {
        horizon_config::RawConfig::default()
    } else {
        horizon_config::load().clone()
    }
}

/// An agent session in front, shown in `config`'s theme, with a
/// conversation: two of the owner's messages answered, and a turn's calls.
fn a_conversation(config: horizon_config::RawConfig) -> Opened {
    let opened = open_in(0, config);
    opened.send(
        "Why does the terminal pane redraw everything when only the cursor moves? \
         I would like to know where the frames are built and what decides how much of \
         the grid is painted again.",
    );
    opened.until("the first answer", || {
        opened.text().contains("answer to: Why")
    });
    opened.send("tools 3");
    opened.until("the calls", || opened.text().contains("read 3 files"));
    opened.send(
        "Then keep the rows that did not change, and paint again only those the cursor \
         left and entered. A frame of a full screen of text should cost a few rows, \
         not the whole grid, and the scrollback should stay where it is.",
    );
    opened.until("the last answer", || {
        opened.text().contains("answer to: Then")
    });
    opened.settle();
    opened
}

impl Opened {
    /// A terminal split off beside the cursor's pane, which takes the
    /// focus.
    fn a_terminal_beside(&self) {
        let pane = self.model(|model| model.cursor_pane_id());
        self.shell
            .execute(horizon_workspace::commands::CommandId::SplitRight);
        self.settle();
        // The view chooser over the new pane: a terminal, its first.
        self.press(NamedKey::Enter, Code::Enter, false);
        self.until("the pane beside", || {
            self.model(|model| model.cursor_pane_id()) != pane && self.all("choices").is_empty()
        });
        self.settle();
    }
}

/// Paints a split of an agent's conversation and a terminal, the focus on
/// the terminal and then on the agent's pane, in this machine's theme, at
/// each of the display's scales 1, 1.5 and 2, to the files
/// `<terminal|agent>@<scale>.ppm` in the directory `HORIZON_FOCUS_OUT`
/// names; with `HORIZON_FOCUS_BUILT_IN` set, in the built-in theme.
/// Pictures for a person to look at; run by hand.
#[test]
#[ignore = "writes pictures for a person: set HORIZON_FOCUS_OUT"]
fn paint_the_focus() {
    use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};
    let out = PathBuf::from(std::env::var("HORIZON_FOCUS_OUT").expect("HORIZON_FOCUS_OUT"));
    let opened = a_conversation(painted_config("HORIZON_FOCUS_BUILT_IN"));
    let agent = opened.model(|model| model.cursor_pane_id());
    opened.a_terminal_beside();
    let document = opened.app.document();
    let at_scale = |scale: f64| {
        (document.borrow_mut()).set_viewport(Viewport::new(
            (900. * scale) as u32,
            (700. * scale) as u32,
            scale as f32,
            ColorScheme::Light,
        ));
        opened.app.resolve();
        opened.settle();
    };
    std::fs::create_dir_all(&out).unwrap();
    for focused in ["terminal", "agent"] {
        if focused == "agent" {
            at_scale(1.);
            let pane = (agent.and_then(|pane| opened.shell.pane_element(pane)))
                .expect("the agent's pane, drawn");
            opened.click(pane);
            // (Off the panes, where it shows nothing of its own.)
            move_to(&opened.app, 450., 695.);
            opened.settle();
            assert_eq!(opened.model(|model| model.cursor_pane_id()), agent);
        }
        for scale in [1., 1.5, 2.] {
            at_scale(scale);
            horizon_ui::testing::paint(&opened.app)
                .write_ppm(out.join(format!("{focused}@{scale}.ppm")));
        }
    }
}

/// An image the agent says is drawn small in its turn, and one a tool
/// call produced with what the call produced, once its row is opened; a
/// press on one opens it over the workspace.
#[test]
fn an_agents_images_are_drawn_small_and_a_press_opens_one() {
    use horizon::workspace::Modal;
    let (opened, directory) = among_files(&[]);
    let picture = directory.join("shot.png");
    std::fs::write(&picture, PNG).unwrap();
    opened.send(&format!("picture {}", picture.display()));
    opened.until("the reply", || opened.text().contains("The tab bar"));
    let turn = opened.all("turn")[0];
    // Only what the agent says: what the call produced is with the call.
    opened.until("the image said", || attached(&opened, turn) == ["image"]);
    opened.click(opened.all("receipt-line")[0]);
    let row = (opened.all("call-row").into_iter())
        .find(|row| opened.text_of(*row).contains("screenshot"))
        .expect("the call");
    opened.click(row);
    opened.until("the image produced", || {
        attached(&opened, turn) == ["image", "image"]
    });
    assert!(opened.text().contains("Saved to /tmp/shot.png"));
    let thumbs = horizon_ui::testing::find(&opened.app, turn, "thumb");
    opened.click(thumbs[0]);
    opened.until("the image over the workspace", || {
        matches!(opened.shell.modal(), Some(Modal::Extension(_)))
    });
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the image put away", || opened.shell.modal().is_none());
}

/// An image the agent's Markdown names is drawn small where it is a file
/// under the session's directory, and is a chip of its name where it is
/// one elsewhere, which is not read until it is opened; one on the web is
/// a link, and not fetched. A press on either, or on a link to a file,
/// opens the file with the extension that opens it.
#[test]
fn an_image_the_agents_markdown_names_is_drawn_or_named_and_a_press_opens_it() {
    use horizon::workspace::Modal;
    let mut opened = open_reading(0, horizon_config::RawConfig::default(), &[], &["image"]);
    // (The session works where the control plane's `new` was asked from:
    // `/tmp`.)
    let under = tempfile::Builder::new()
        .prefix("hz-agent-view-")
        .tempdir_in("/tmp")
        .unwrap();
    let target = std::env::current_dir().unwrap().join("target");
    std::fs::create_dir_all(&target).unwrap();
    let elsewhere = tempfile::Builder::new()
        .prefix("hz-agent-view-")
        .tempdir_in(&target)
        .unwrap();
    let name = under
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let under_file = under.path().join("drawn.png");
    let elsewhere_file = elsewhere.path().join("named.png");
    std::fs::write(&under_file, PNG).unwrap();
    std::fs::write(&elsewhere_file, PNG).unwrap();
    opened._scratch.push(under);
    opened._scratch.push(elsewhere);
    opened.send(&format!(
        "![under]({name}/drawn.png) ![elsewhere]({}) [the file]({}) \
         ![web](https://example.test/a.png)",
        elsewhere_file.display(),
        elsewhere_file.display(),
    ));
    opened.until("the reply", || opened.text().contains("the file"));
    let turn = opened.all("turn")[0];
    opened.until("the image drawn and the one named", || {
        attached(&opened, turn) == ["named.png", "image"]
    });
    let links: Vec<_> = (horizon_ui::testing::find(&opened.app, turn, "link").into_iter())
        .map(|link| opened.text_of(link))
        .collect();
    assert_eq!(links, ["the file", "web"]);
    let opens = |what: &str, node: NodeId| {
        opened.click(node);
        opened.until(what, || {
            matches!(opened.shell.modal(), Some(Modal::Extension(_)))
        });
        opened.press(NamedKey::Escape, Code::Escape, false);
        opened.until("the image put away", || opened.shell.modal().is_none());
    };
    opens(
        "the image drawn, opened",
        horizon_ui::testing::find(&opened.app, turn, "thumb")[0],
    );
    opens(
        "the image named, opened",
        horizon_ui::testing::find(&opened.app, turn, "attachment")[0],
    );
    opens(
        "the file linked, opened",
        horizon_ui::testing::find(&opened.app, turn, "link")[0],
    );
    assert!(opened.opened_urls.borrow().is_empty());
}

/// An image a tool produced and one the agent says, in this machine's
/// theme. Pictures for a person to look at; run by hand.
#[test]
#[ignore = "writes pictures for a person: set HORIZON_AGENT_OUT"]
fn paint_the_images_an_agent_sends() {
    let out = PathBuf::from(std::env::var("HORIZON_AGENT_OUT").expect("HORIZON_AGENT_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let shot = std::env::var("HORIZON_AGENT_SHOT").expect("HORIZON_AGENT_SHOT");
    let mut opened = open_given(0, painted_config("HORIZON_AGENT_BUILT_IN"), &[]);
    opened.send(&format!("picture {shot}"));
    opened.until("the reply", || opened.text().contains("The tab bar"));
    opened.settle();
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("closed.ppm"));
    opened.click(opened.all("receipt-line")[0]);
    opened.settle();
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("rows.ppm"));
    let row = (opened.all("call-row").into_iter())
        .find(|row| opened.text_of(*row).contains("screenshot"))
        .expect("the call");
    opened.click(row);
    opened.settle();
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("opened.ppm"));
    opened.click(opened.all("thumb")[0]);
    opened.until("the image over the workspace", || {
        opened.shell.modal().is_some()
    });
    opened.settle();
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("over.ppm"));
    opened.press(NamedKey::Escape, Code::Escape, false);
    opened.until("the image put away", || opened.shell.modal().is_none());
    // What the agent's Markdown names: a file under the session's
    // directory, one elsewhere, and an image on the web.
    let scratch = support::scratch();
    let under = scratch.path().join("painted.png");
    std::fs::copy(&shot, &under).unwrap();
    opened._scratch.push(scratch);
    opened.send(&format!(
        "The pane now: ![now]({}) and before: ![before]({shot}). \
         Compare with ![the design](https://example.test/design.png) and [the file]({shot}).",
        under.display(),
    ));
    opened.until("the reply", || opened.text().contains("the design"));
    opened.settle();
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("markdown.ppm"));
}

/// A shell whose agent is the scripted one given `arguments`, which logs
/// the requests it is sent to a file of the test's own, and a pane of an
/// agent session opened as its person opens one: a new tab, and the agent
/// chosen for it.
fn a_pane_opened(arguments: &[&str]) -> (Opened, PathBuf) {
    a_pane_opened_in(arguments, horizon_config::RawConfig::default())
}

/// [`a_pane_opened`], the shell read from `config`.
fn a_pane_opened_in(arguments: &[&str], config: horizon_config::RawConfig) -> (Opened, PathBuf) {
    let (opened, log) = a_pane_asked_for_in(arguments, config);
    // The agent's own, the first of those asked among.
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the pane", || opened.text().contains("A message starts"));
    (opened, log)
}

/// [`a_pane_opened_in`], as far as the agents its session is asked
/// among.
fn a_pane_asked_for_in(arguments: &[&str], config: horizon_config::RawConfig) -> (Opened, PathBuf) {
    let scratch = support::scratch();
    let log = scratch.path().join("requests.jsonl");
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = vec![
        "--request-log".to_string(),
        log.to_string_lossy().into_owned(),
    ];
    args_of(&mut agents).extend(arguments.iter().map(|argument| argument.to_string()));
    let mut opened = open_shell_in(agents, Workspace::mvp(), config);
    opened._scratch.push(scratch);
    (opened.shell).execute(horizon_workspace::commands::CommandId::NewTab);
    opened.until("the chooser", || opened.shell.modal().is_some());
    opened.commit("agent");
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the agents to pick among", || {
        matches!(
            opened.shell.modal(),
            Some(horizon::workspace::Modal::Extension(_))
        ) && opened.text().contains("Agent Settings…")
    });
    opened.settle();
    (opened, log)
}

/// A pane opened for an agent session asks which agent it is of though
/// there is one, and the agents' settings picked there are shown in a new
/// tab in place of a session: the pane asked for is gone.
#[test]
fn the_agents_asked_among_lead_to_their_settings() {
    let config = horizon_config::RawConfig::default();
    let (opened, _log) = a_pane_asked_for_in(&[], config);
    opened.press(NamedKey::ArrowDown, Code::ArrowDown, false);
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the agents' settings", || {
        opened.shell.modal().is_none() && opened.text().contains("In the Settings")
    });
    opened.settle();
    assert!(
        !opened.text().contains("A message starts"),
        "{}",
        opened.text()
    );
    let panes = opened.model(|model| model.tab_panes(model.cursor_pane_id().unwrap()).len());
    assert_eq!(panes, 1);
}

/// The view chooser lists the agents' settings beside the agent's
/// session, and opens them.
#[test]
fn the_view_chooser_opens_the_agents_settings() {
    let agents = horizon::agent_program::AgentProgram::own(scripted());
    let config = horizon_config::RawConfig::default();
    let opened = open_shell_in(agents, Workspace::mvp(), config);
    (opened.shell).execute(horizon_workspace::commands::CommandId::NewTab);
    opened.until("the chooser", || opened.shell.modal().is_some());
    opened.commit("agent settings");
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the agents' settings", || {
        opened.shell.modal().is_none() && opened.text().contains("In the Settings")
    });
}

/// The methods the scripted agent was asked, as it logged them.
fn asked_of_the_agent(log: &Path) -> Vec<String> {
    let log = std::fs::read_to_string(log).unwrap_or_default();
    (log.lines())
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|request| Some(request.get("method")?.as_str()?.to_string()))
        .collect()
}

/// Whether the session of the pane the cursor is on is one not started.
fn unstarted(opened: &Opened) -> bool {
    opened.shell.model.with_untracked(|model| {
        (model.active_session_id()).is_some_and(|session| model.session_is_unstarted(session))
    })
}

/// A pane opened for an agent session starts none: it shows what a
/// session would start with, a model is chosen for it there, and the first
/// prompt starts the session, on that model.
#[test]
fn a_pane_opened_starts_its_session_at_the_first_prompt_with_what_was_chosen() {
    use horizon::workspace::Modal;
    let (opened, log) = a_pane_opened(&[]);
    opened.until("the model", || opened.text().contains("alpha-1"));
    assert!(opened.text().contains("Open a past session"));
    assert!(unstarted(&opened));

    assert!(opened.shell.execute_plugin("switch-model"));
    opened.until("the picker", || {
        matches!(opened.shell.modal(), Some(Modal::Extension(_))) && opened.text().contains("Beta")
    });
    opened.commit("alp");
    opened.until("the rows narrowed", || !opened.text().contains("Beta"));
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the group's models", || opened.text().contains("alpha-2"));
    opened.press(NamedKey::ArrowDown, Code::ArrowDown, false);
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the model chosen", || {
        opened.shell.modal().is_none()
            && opened.text().contains("alpha-2")
            && !opened.text().contains("alpha-1")
    });
    let asked = asked_of_the_agent(&log);
    assert!(asked.contains(&"session/options".to_string()), "{asked:?}");
    assert!(!asked.contains(&"session/new".to_string()), "{asked:?}");

    opened.click(opened.field());
    opened.commit("hello");
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || opened.text().contains("answer to: hello"));
    assert!(!unstarted(&opened));
    assert!(!opened.text().contains("A message starts"));
    assert!(
        opened.text().contains("alpha-2") && !opened.text().contains("alpha-1"),
        "{}",
        opened.text()
    );
    let asked = asked_of_the_agent(&log);
    let started = asked.iter().filter(|method| *method == "session/new");
    assert_eq!(started.count(), 1, "{asked:?}");
}

/// A pane closed before anything was asked in it leaves no session: none
/// was started, and the workspace keeps none to attach.
#[test]
fn a_pane_closed_before_it_is_asked_anything_leaves_no_session() {
    let (opened, log) = a_pane_opened(&[]);
    (opened.shell).execute(horizon_workspace::commands::CommandId::CloseActiveTab);
    opened.settle();
    let hosted = opened.shell.model.with_untracked(|model| {
        (model.session_summaries().into_iter())
            .filter(|session| session.kind != horizon_workspace::SessionKind::Terminal)
            .count()
    });
    assert_eq!(hosted, 0);
    let asked = asked_of_the_agent(&log);
    assert!(!asked.contains(&"session/new".to_string()), "{asked:?}");
}

/// A session of before, of those the agent lists in the directory, is
/// opened in the place of one not started: the pane is that session's,
/// its history shown, and no session was started for it.
#[test]
fn a_past_session_is_opened_in_place_of_one_not_started() {
    use horizon::workspace::Modal;
    // (Where the pane's session would work is in this repository: its
    // sessions of before are those at the repository's root.)
    let here = std::env::current_dir().unwrap();
    let here = horizon_project::project_root(&here).unwrap_or(here);
    let here = here.to_string_lossy();
    let arguments = ["--history", "2", "--title", "Earlier work", "--cwd", &here];
    let (opened, log) = a_pane_opened(&arguments);
    assert!(opened.shell.execute_plugin("open-past-session"));
    opened.until("the sessions of before", || {
        matches!(opened.shell.modal(), Some(Modal::Extension(_)))
            && opened.text().contains("Earlier work")
    });
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("its history", || opened.text().contains("answer 2"));
    assert!(opened.shell.modal().is_none());
    assert!(!unstarted(&opened));
    let asked = asked_of_the_agent(&log);
    assert!(asked.contains(&"session/resume".to_string()), "{asked:?}");
    assert!(!asked.contains(&"session/new".to_string()), "{asked:?}");
}

/// A session not started, and the sessions of before over it, in this
/// machine's theme. Pictures for a person to look at; run by hand.
#[test]
#[ignore = "writes pictures for a person: set HORIZON_AGENT_OUT"]
fn paint_a_session_not_started() {
    let out = PathBuf::from(std::env::var("HORIZON_AGENT_OUT").expect("HORIZON_AGENT_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    // (Where the pane's session would work is in this repository: its
    // sessions of before are those at the repository's root.)
    let here = std::env::current_dir().unwrap();
    let here = horizon_project::project_root(&here).unwrap_or(here);
    let here = here.to_string_lossy();
    let arguments = ["--title", "Earlier work", "--cwd", &here];
    let config = painted_config("HORIZON_AGENT_BUILT_IN");
    let (opened, _) = a_pane_opened_in(&arguments, config);
    opened.until("the model", || opened.text().contains("alpha-1"));
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("unstarted.ppm"));
    assert!(opened.shell.execute_plugin("open-past-session"));
    opened.until("the sessions of before", || {
        opened.text().contains("Earlier work")
    });
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out.join("past.ppm"));
}

/// Paints the list of agents in this machine's theme,
/// to the file `HORIZON_AGENTS_OUT` names (a PPM), over the registry's
/// index, icons and index to look at that the directory
/// `HORIZON_AGENTS_REGISTRY` holds: a picture for a person to look at.
/// Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_AGENTS_OUT and HORIZON_AGENTS_REGISTRY"]
fn paint_the_list_of_agents() {
    let out = std::env::var_os("HORIZON_AGENTS_OUT").expect("HORIZON_AGENTS_OUT");
    let from = PathBuf::from(std::env::var_os("HORIZON_AGENTS_REGISTRY").expect("a registry"));
    let agents = horizon::agent_program::AgentProgram::own(scripted());
    let mut config = support::permitting("agent", &agents);
    config.theme = horizon_config::load().theme.clone();
    support::name_agent(&mut config, "claude", "registry = \"claude-acp\"");
    support::name_agent(&mut config, "codex", "registry = \"codex-acp\"");
    support::name_agent(
        &mut config,
        "local",
        "command = [\"~/bin/my-agent\", \"--acp\"]",
    );
    let opened = open_shell_opening(
        &[],
        Opening {
            agent_program: Some(Arc::new(agents)),
            starter: Some(Arc::new(horizon::process::Starter::default())),
            config,
            ..Opening::default()
        },
    );
    let data = PathBuf::from(std::env::var_os("HORIZON_DATA_HOME").unwrap());
    let kept = data.join("horizon/agent/registry");
    let _ = std::fs::remove_dir_all(&kept);
    std::fs::create_dir_all(kept.join("icons")).unwrap();
    for file in ["registry.json", "registry.json.next"] {
        std::fs::copy(from.join(file), kept.join(file)).unwrap();
    }
    for icon in std::fs::read_dir(from.join("icons")).unwrap() {
        let icon = icon.unwrap();
        std::fs::copy(icon.path(), kept.join("icons").join(icon.file_name())).unwrap();
    }
    let answer = opened.shell.control(&ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({ "plugin": "agent.agents", "directory": "/", "activate": true }),
    }));
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the list", || opened.text().contains("ACP Registry"));
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}

/// `calls` of the `ui` server's tools, in a file for the scripted agent.
fn calls_in(directory: &Path, calls: serde_json::Value) -> String {
    let path = directory.join(format!("calls-{}.json", uuid::Uuid::new_v4()));
    std::fs::write(&path, calls.to_string()).unwrap();
    path.to_string_lossy().into_owned()
}

/// A call that shows a form named `form` at `place`: a check box, what the
/// data says, and a button that says `says` as the person's message.
fn a_form(place: &str, says: &str) -> serde_json::Value {
    serde_json::json!({ "tool": "show_ui", "arguments": {
        "surface": "form", "title": "The form", "place": place,
        "components": [
            { "id": "root", "component": "Column", "children": ["dry", "said", "go"] },
            { "id": "dry", "component": "CheckBox", "label": "Dry run",
              "value": { "@path": "/dry" } },
            { "id": "said", "component": "Text", "text": { "@path": "/said" } },
            { "id": "go", "component": "Button", "child": "go-label", "action": {
                "event": { "name": "go", "userMessage": says,
                           "context": { "dry": { "@path": "/dry" } } } } },
            { "id": "go-label", "component": "Text", "text": "Go on" },
        ],
        "data": { "dry": false, "said": "first said" },
    } })
}

impl Opened {
    /// The innermost elements that say `text` and nothing else.
    fn saying(&self, text: &str) -> Vec<NodeId> {
        let document = self.app.document();
        let document = document.borrow();
        let mut found = Vec::new();
        let mut into = vec![document.root_element().id];
        while let Some(id) = into.pop() {
            let Some(node) = document.get_node(id) else {
                continue;
            };
            let says = |id: NodeId| {
                (document.get_node(id))
                    .is_some_and(|node| node.is_element() && node.text_content().trim() == text)
            };
            if says(id) && !node.children.iter().any(|child| says(*child)) {
                found.push(id);
            }
            into.extend(node.children.iter().rev().copied());
        }
        found
    }

    fn panes_in_the_tab(&self) -> usize {
        self.shell
            .model
            .with_untracked(|model| model.tab_panes(model.cursor_pane_id().unwrap()).len())
    }
}

/// What an agent shows is in its turn, outside the calls' line; what a
/// person puts in goes with the press, as a message that does not show
/// what it is to the agent; and an update changes it where it is.
#[test]
fn a_surface_is_in_its_turn_and_a_press_of_it_is_sent_as_a_message() {
    let scratch = tempfile::tempdir().unwrap();
    let log = scratch.path().join("requests");
    let opened = open_given(
        0,
        horizon_config::RawConfig::default(),
        &["--request-log", log.to_str().unwrap()],
    );
    let calls = serde_json::json!([a_form("conversation", "Go on with it")]);
    opened.send(&format!("ui {}", calls_in(scratch.path(), calls)));
    opened.until("the form", || opened.text().contains("first said"));
    assert!(opened.text().contains("The form"));
    assert!(opened.all("receipt").is_empty());
    assert_eq!(opened.panes_in_the_tab(), 1);

    opened.click(opened.saying("Dry run")[0]);
    opened.settle();
    opened.click(opened.saying("Go on")[0]);
    opened.until("the message", || opened.text().contains("Go on with it"));
    let messages = opened.all("user");
    let message = {
        let document = opened.app.document();
        let document = document.borrow();
        let last = document.get_node(*messages.last().unwrap()).unwrap();
        last.text_content()
    };
    assert_eq!(message, "Go on with it\ndry: true");
    let prompts = acp_requests(&log, "session/prompt");
    let sent = prompts.last().unwrap().to_string();
    assert!(sent.contains("a2ui-action"), "{sent}");
    assert!(sent.contains("sourceComponentId"), "{sent}");

    let update = serde_json::json!([{ "tool": "update_ui", "arguments": {
        "surface": "form", "data": [{ "path": "/said", "value": "then said" }] } }]);
    opened.send(&format!("ui {}", calls_in(scratch.path(), update)));
    opened.until("the change", || opened.text().contains("then said"));
    assert!(!opened.text().contains("first said"));
}

/// A press is not sent again until the turn it began is over.
#[test]
fn a_press_waits_for_its_answer() {
    let scratch = tempfile::tempdir().unwrap();
    let opened = open(0);
    let calls = serde_json::json!([a_form("conversation", "ask")]);
    opened.send(&format!("ui {}", calls_in(scratch.path(), calls)));
    opened.until("the form", || opened.text().contains("first said"));
    opened.click(opened.saying("Go on")[0]);
    opened.until("the approval", || opened.text().contains("Approval needed"));
    assert!(opened.text().contains("· sent"), "{}", opened.text());
    opened.click(opened.field());
    opened.press(NamedKey::Enter, Code::Enter, false);
    opened.until("the answer", || !opened.text().contains("· sent"));
}

/// One the agent asks a pane for is beside its session, the keys staying
/// there; the two are one surface; and shown again under its name, it is
/// in the same pane, the one before left as a line.
#[test]
fn a_surface_for_a_pane_opens_beside_and_is_the_one_in_the_conversation() {
    let scratch = tempfile::tempdir().unwrap();
    let opened = open(0);
    let session = opened.shell.model.with_untracked(Workspace::cursor_pane_id);
    let calls = serde_json::json!([a_form("pane", "Go on with it")]);
    opened.send(&format!("ui {}", calls_in(scratch.path(), calls)));
    opened.until("both", || opened.saying("first said").len() == 2);
    assert_eq!(opened.panes_in_the_tab(), 2);
    assert_eq!(
        opened.shell.model.with_untracked(Workspace::cursor_pane_id),
        session
    );
    // What is put in one is in the other.
    let marks = || horizon_ui::testing::find(&opened.app, root(&opened), "on").len();
    assert_eq!(marks(), 0);
    opened.click(opened.saying("Dry run")[1]);
    opened.until("both marked", || marks() == 2);

    let calls = serde_json::json!([a_form("pane", "Go on with it")]);
    opened.send(&format!("ui {}", calls_in(scratch.path(), calls)));
    opened.until("the one before replaced", || {
        opened.text().contains("shown again below")
    });
    opened.settle();
    assert_eq!(opened.saying("first said").len(), 2);
    assert_eq!(opened.panes_in_the_tab(), 2);
    assert_eq!(marks(), 0);
}

fn root(opened: &Opened) -> NodeId {
    opened.app.document().borrow().root_element().id
}

/// A session resumed has what its agent showed, and opens no pane for it;
/// its command does.
#[test]
fn a_resumed_session_shows_its_surfaces_and_opens_no_pane() {
    let scratch = tempfile::tempdir().unwrap();
    let update = serde_json::json!({ "tool": "update_ui", "arguments": {
        "surface": "form", "data": [{ "path": "/said", "value": "then said" }] } });
    let calls = calls_in(
        scratch.path(),
        serde_json::json!([a_form("pane", "Go on with it"), update]),
    );
    let session = SessionId::new();
    let mut agents = horizon::agent_program::AgentProgram::own(scripted());
    *args_of(&mut agents) = [
        "--session",
        &session.as_uuid().to_string(),
        "--shown",
        &calls,
    ]
    .map(String::from)
    .to_vec();
    let mut model = Workspace::mvp();
    model.register_detached_session(horizon_workspace::SessionKind::hosted("agent"), session);
    model.show_session(session);
    let opened = open_shell_with(agents, model);
    opened.until("the surface", || opened.text().contains("then said"));
    opened.settle();
    let panes = opened.panes_in_the_tab();
    assert_eq!(opened.saying("then said").len(), 1);
    opened.until("the command", || {
        opened.shell.execute_plugin("open-surface")
    });
    opened.until("the pane", || opened.saying("then said").len() == 2);
    assert_eq!(opened.panes_in_the_tab(), panes + 1);
}

/// Paints a surface in its turn and in a pane beside it, in this machine's
/// theme, to the file `HORIZON_SURFACE_OUT` names (a PPM); with
/// `HORIZON_SURFACE_CALLS`, those calls' in place of the form. Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_SURFACE_OUT"]
fn paint_a_surface() {
    let out = std::env::var_os("HORIZON_SURFACE_OUT").expect("HORIZON_SURFACE_OUT");
    let scratch = tempfile::tempdir().unwrap();
    let calls = std::env::var("HORIZON_SURFACE_CALLS").unwrap_or_else(|_| {
        calls_in(
            scratch.path(),
            serde_json::json!([a_form("pane", "Go on with it")]),
        )
    });
    let config = horizon_config::RawConfig {
        theme: horizon_config::load().theme.clone(),
        ..Default::default()
    };
    let opened = open_in(0, config);
    opened.send(&format!("ui {calls}"));
    opened.until("the pane", || opened.panes_in_the_tab() == 2);
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}
