//! The board, an extension (`plugins/board`), in panes of the shell over a
//! project's store on disk: the task list and a task's thread, what the
//! keys and the pointer do in them, what they write, what another writer
//! writes arriving, and the thread shown beside the list.
//!
//! The component is built before these run (`scripts/gate.sh`):
//! `scripts/extensions.sh build`.

use horizon_ui::testing::Driven;
use std::path::{Path, PathBuf};

use horizon::workspace::{Opening, Shell, Spawn, css, view};
use horizon_board::{BoardEvent, Comment, Item, Position, Store, sample_envelopes};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_terminal_core::TerminalSize;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{BlitzImeEvent, UiEvent};
use horizon_ui::testing::{Pointer, click_at, pointer};
use horizon_workspace::{PaneId, Workspace};
use keyboard_types::{Key, NamedKey};

mod support;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Opened {
    _scratch: Scratch,
    project: PathBuf,
    /// The project's store, as another writer writes it.
    store: Store,
    app: App,
    shell: Shell,
}

fn item(id: u64, title: &str, rank: &str, parent: Option<u64>, status: &str) -> Item {
    Item {
        id,
        title: title.to_string(),
        rank: rank.to_string(),
        parent,
        status: status.to_string(),
        ..Item::default()
    }
}

fn post(id: &str, author: &str, text: &str) -> Comment {
    Comment {
        id: id.to_string(),
        author: author.to_string(),
        text: text.to_string(),
        at: None,
        source: None,
    }
}

/// Two open tasks, the first with two children and a post nobody has
/// read, and one finished task.
fn tasks() -> Vec<Item> {
    // (Ranks with room before and between them: a task moved is ranked
    // there.)
    let mut first = item(1, "first", "m", None, "doing");
    first.comments.push(post("c1", "agent", "a post"));
    vec![
        first,
        item(2, "child one", "m", Some(1), ""),
        item(3, "child two", "p", Some(1), "review"),
        item(4, "second", "p", None, ""),
        item(5, "finished", "s", None, "done"),
    ]
}

/// A task with a body, three posts (the agent's long enough to fold) and
/// a bound session nothing has reported on, and a second task with
/// nothing.
fn thread() -> Vec<Item> {
    let long: String = (1..=60).map(|line| format!("line {line}\n\n")).collect();
    vec![
        Item {
            id: 7,
            title: "the task".to_string(),
            body: "what it is about".to_string(),
            status: "review".to_string(),
            rank: "a".to_string(),
            comments: vec![
                post("c1", "owner", "a question"),
                post("c2", "agent", &long),
                post("c3", "system", "a note"),
            ],
            session_id: Some("a-session-the-workspace-has-not".to_string()),
            ..Item::default()
        },
        item(8, "another", "b", None, ""),
    ]
}

/// A shell `width` wide with the extensions it comes with, over a project
/// (a repository) whose board holds `items`.
fn open(name: &str, items: Vec<Item>, width: u32) -> Opened {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("hzb-board-{name}-{}", std::process::id())));
    let project = scratch.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // (Git's own variables, set where the tests run from a hook of git's,
    // would name another repository than the one made here.)
    // SAFETY: nextest runs each test in a process of its own.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            unsafe { std::env::remove_var(name) };
        }
    }
    // A data home of the test's own: the shell lends the extension the
    // boards in it, and tells it where that is.
    let data = scratch.0.join("data");
    unsafe { std::env::set_var("HORIZON_DATA_HOME", &data) };
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status()
        .unwrap();
    assert!(made.success());
    let root = horizon_project::project_root(&project).expect("the project");
    let events = horizon_board::events_path_in(&data, &root);
    std::fs::create_dir_all(events.parent().unwrap()).unwrap();
    let written: String = (sample_envelopes(
        (items.into_iter()).map(|item| BoardEvent::ItemStored { id: item.id, item }),
    ))
    .iter()
    .map(|envelope| serde_json::to_string(envelope).unwrap() + "\n")
    .collect();
    std::fs::write(&events, written).unwrap();

    let extensions =
        horizon::extension::own_in(&Path::new(env!("CARGO_MANIFEST_DIR")).join("target/debug"));
    let mut shell = None;
    let app = App::new(width, 600, "Test", css(), || {
        let spawn: Spawn = Box::new(|_| support::shell("sh", TerminalSize::new(80, 24)));
        let (root, built) = view(
            spawn,
            Opening {
                extensions,
                ..Opening::default()
            },
        );
        shell = Some(built);
        root
    });
    app.resolve();
    let opened = Opened {
        _scratch: scratch,
        project,
        store: Store::own(events),
        app,
        shell: shell.unwrap(),
    };
    // (The extensions are read once the shell is drawn.)
    opened.until("the extensions", || opened.shell.extensions_read());
    opened
}

/// [`open`], with the list in a pane of its own.
fn list(name: &str, items: Vec<Item>) -> Opened {
    let opened = open(name, items, 600);
    let answer = opened.new_pane(&["board.list"]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the tasks", || !opened.titles().is_empty());
    opened
}

/// [`open`] `width` wide, with the thread of `task` in a pane of its own.
fn thread_of(name: &str, task: u64, width: u32) -> Opened {
    let opened = open(name, thread(), width);
    let answer = opened.new_pane(&["board.thread", &task.to_string()]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the page", || {
        !opened.all("title").is_empty() || !opened.all("missing").is_empty()
    });
    opened
}

impl horizon_ui::testing::Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }
}

impl Opened {
    /// `horizon new <plugin> <arguments>`, from the project.
    fn new_pane(&self, given: &[&str]) -> EnvelopeBody {
        let answer = self.shell.control(&ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({
                "plugin": given[0],
                "arguments": &given[1..],
                "directory": self.project,
                "activate": true,
            }),
        }));
        self.app.run_effects();
        self.app.resolve();
        answer
    }

    /// Asks the shell as the command line does for what is answered once
    /// an extension has answered, and waits for the answer.
    fn answered(&self, command: &str, args: serde_json::Value) -> EnvelopeBody {
        let (answer, answers) = std::sync::mpsc::channel();
        let request = ControlRequest::Invoke(Invoke {
            command: command.to_string(),
            args,
        });
        (self.shell).control_answering(&request, move |body| _ = answer.send(body));
        let body = std::cell::RefCell::new(None);
        self.until(command, || {
            let mut body = body.borrow_mut();
            if body.is_none() {
                *body = answers.try_recv().ok();
            }
            body.is_some()
        });
        body.into_inner().expect("an answer")
    }

    fn model<R>(&self, read: impl FnOnce(&Workspace) -> R) -> R {
        self.shell.model.with_untracked(read)
    }

    fn cursor(&self) -> PaneId {
        self.model(Workspace::cursor_pane_id).expect("a pane")
    }

    /// The plugin a pane shows, and its state, as the workspace keeps it.
    fn kept(&self, pane: PaneId) -> (String, serde_json::Value) {
        self.model(|model| {
            let plugin = model.pane_plugin(pane).expect("the pane's plugin");
            (plugin.name.clone(), plugin.state.clone())
        })
    }

    /// The elements of a class in the cursor's pane, in document order.
    fn all(&self, class: &str) -> Vec<NodeId> {
        let pane = self
            .shell
            .pane_element(self.cursor())
            .expect("the cursor's pane, drawn");
        horizon_ui::testing::find(&self.app, pane, class)
    }

    fn texts(&self, class: &str) -> Vec<String> {
        (self.all(class).into_iter())
            .map(|node| self.text_of(node))
            .collect()
    }

    /// The titles of the list's rows on the page, in order.
    fn titles(&self) -> Vec<String> {
        self.texts("title")
    }

    /// The title of the list's selected row.
    fn selected(&self) -> Option<String> {
        let selected = self.all("selected");
        let row = selected.first()?;
        let title = horizon_ui::testing::find(&self.app, *row, "title");
        Some(self.text_of(*title.first()?))
    }

    fn middle(&self, node: NodeId) -> (f32, f32) {
        let document = self.app.document();
        let document = document.borrow();
        let bounds = document.get_client_bounding_rect(node).expect("a box");
        (
            (bounds.x + bounds.width / 2.) as f32,
            (bounds.y + bounds.height / 2.) as f32,
        )
    }

    fn click(&self, node: NodeId) {
        let (x, y) = self.middle(node);
        click_at(&self.app, x, y);
        self.app.resolve();
    }

    fn named(&self, key: NamedKey) {
        self.key_with(Key::Named(key), keyboard_types::Modifiers::default());
    }

    /// The chord that turns workspace mode on and off.
    fn chord(&self) {
        self.key_with(
            Key::Character("'".into()),
            keyboard_types::Modifiers::CONTROL,
        );
    }

    /// Text as an input method commits it into the focused field.
    fn commit(&self, text: &str) {
        self.app
            .dispatch(UiEvent::Ime(BlitzImeEvent::Commit(text.to_string())));
        self.app.resolve();
    }

    /// Runs the command `name` the cursor's pane's view declares, once it
    /// is read from its document.
    fn run(&self, name: &str) {
        self.until(name, || self.shell.execute_plugin(name));
        self.app.run_effects();
        self.app.resolve();
    }

    /// The board's tasks in the order the store keeps them.
    fn stored(&self) -> Vec<String> {
        let stored = self.store.list(None, true).unwrap().items;
        (horizon_board::tree_order(&stored, false).into_iter())
            .map(|(item, _)| item.title.clone())
            .collect()
    }
}

#[test]
fn the_tasks_are_the_tree_in_rank_order_with_the_finished_behind_one_row() {
    let opened = list("tree", tasks());
    assert_eq!(
        opened.titles(),
        ["first", "child one", "child two", "second"]
    );
    // The first row is the selected one.
    assert_eq!(opened.selected().as_deref(), Some("first"));
    // The post nobody has read marks its row.
    assert_eq!(opened.all("unread"), vec![opened.all("row")[0]]);
    assert_eq!(opened.all("unread-dot").len(), 1);
    // A status is a chip, and a task without one a dot.
    assert_eq!(opened.texts("chip"), ["doing", "review"]);

    // The finished task is behind the band, which `o` opens and shuts.
    let band = opened.texts("band");
    assert_eq!(band.len(), 1);
    assert!(band[0].contains('1'), "{band:?}");
    opened.character("o");
    assert_eq!(opened.titles().last().map(String::as_str), Some("finished"));
    opened.character("o");
    assert_eq!(opened.titles().len(), 4);

    // A view of the extension's: its name says which.
    assert_eq!(opened.kept(opened.cursor()).0, "board.list");
}

#[test]
fn the_keys_move_the_selection_and_fold_a_parent_and_a_click_selects() {
    let opened = list("keys", tasks());
    let selected = || opened.selected();
    opened.character("j");
    assert_eq!(selected().as_deref(), Some("child one"));
    opened.key(Key::Named(NamedKey::ArrowDown));
    assert_eq!(selected().as_deref(), Some("child two"));
    opened.character("k");
    assert_eq!(selected().as_deref(), Some("child one"));

    // `h` on a leaf selects its parent; again, it folds the parent, and
    // the children's rows go.
    opened.character("h");
    assert_eq!(selected().as_deref(), Some("first"));
    opened.character("h");
    assert_eq!(opened.titles(), ["first", "second"]);
    opened.character("j");
    assert_eq!(selected().as_deref(), Some("second"));
    opened.character("k");
    opened.character("l");
    assert_eq!(opened.titles().len(), 4);

    // A click selects, and the fold's own triangle folds.
    opened.click(opened.all("row")[3]);
    assert_eq!(selected().as_deref(), Some("second"));
    opened.click(opened.all("disclosure")[0]);
    assert_eq!(opened.titles(), ["first", "second"]);
    assert_eq!(selected().as_deref(), Some("second"));
}

#[test]
fn a_dragged_row_shows_where_it_would_land_and_is_written_there() {
    let opened = list("drag", tasks());
    let rows = opened.all("row");
    // The second top-level task, carried over the top half of the first.
    let (from_x, from_y) = opened.middle(rows[3]);
    let (to_x, to_y) = opened.middle(rows[0]);
    pointer(&opened.app, from_x, from_y, Pointer::Move);
    pointer(&opened.app, from_x, from_y, Pointer::Down);
    pointer(&opened.app, from_x, from_y - 10., Pointer::Drag);
    pointer(&opened.app, to_x, to_y - 8., Pointer::Drag);
    opened.app.resolve();
    assert_eq!(opened.all("carried"), vec![rows[3]]);
    assert_eq!(opened.all("ghost").len(), 1);
    assert_eq!(opened.all("above").len(), 1);
    // Over a row that is not its sibling there is nowhere to land.
    let (x, y) = opened.middle(rows[1]);
    pointer(&opened.app, x, y, Pointer::Drag);
    opened.app.resolve();
    assert!(opened.all("line").is_empty());

    // Dropped where it can land, the move is written, and the list read
    // again shows it there.
    pointer(&opened.app, to_x, to_y - 8., Pointer::Drag);
    pointer(&opened.app, to_x, to_y - 8., Pointer::Up);
    opened.until("the task moved", || {
        opened.titles().first().map(String::as_str) == Some("second")
    });
    assert!(opened.all("carried").is_empty());
    assert_eq!(opened.selected().as_deref(), Some("second"));
    assert_eq!(
        opened.stored(),
        ["second", "first", "child one", "child two", "finished"]
    );
}

#[test]
fn a_task_added_in_the_list_is_written_and_one_written_elsewhere_arrives() {
    let opened = list("written", vec![item(1, "first task", "m", None, "")]);

    // A title typed into the field and Enter: the task is in the store,
    // and so in the list.
    opened.click(opened.all("add")[0]);
    opened.commit("second task");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the task added", || {
        opened.titles() == ["first task", "second task"]
    });
    assert_eq!(opened.stored(), ["first task", "second task"]);

    // A task written by another writer reaches the list by the file.
    let added = opened.store.add("third task", "", None, Position::Bottom);
    futures::executor::block_on(added).unwrap();
    opened.until("the task written elsewhere", || {
        opened.titles() == ["first task", "second task", "third task"]
    });

    // Moved up among its siblings by the list's command, it is written
    // where it went.
    opened.key(Key::Named(NamedKey::Escape));
    opened.character("j");
    opened.run("move-board-task-up");
    opened.until("the task moved", || {
        opened.titles() == ["second task", "first task", "third task"]
    });
    assert_eq!(opened.stored(), ["second task", "first task", "third task"]);
}

/// A bound session the workspace has said nothing of is being found.
#[test]
fn a_task_bound_to_a_session_nothing_reports_on_says_it_is_being_found() {
    let mut items = tasks();
    items[3].session_id = Some("a-session-the-workspace-has-not".to_string());
    let opened = list("bound", items);
    assert_eq!(opened.texts("activity"), ["Loading"]);
    // The chip is in the task's own row.
    let row = opened.all("row")[3];
    assert_eq!(
        horizon_ui::testing::find(&opened.app, row, "activity").len(),
        1
    );
}

#[test]
fn a_tasks_thread_opens_beside_the_list_and_the_list_is_come_back_to_as_it_was() {
    let opened = list("beside", tasks());
    let list_pane = opened.cursor();
    let project = opened.kept(list_pane).1;

    // Enter on a task: its thread, beside the list, with the keys.
    opened.character("j");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the thread", || opened.cursor() != list_pane);
    let thread_pane = opened.cursor();
    let (name, state) = opened.kept(thread_pane);
    assert_eq!(name, "board.thread");
    let in_list = project.as_str().unwrap().trim_end_matches('}');
    assert_eq!(
        state.as_str(),
        Some(format!("{in_list}, task: 2}}").as_str())
    );
    assert_eq!(opened.model(|model| model.tab_panes(list_pane).len()), 2);
    opened.until("the task", || opened.all("actions").len() == 1);

    // The palette lists the commands of the view the cursor's pane shows,
    // and not another view's.
    opened.chord();
    opened.character(":");
    opened.commit("add board task");
    assert_eq!(opened.all("item").len(), 0);
    opened.named(NamedKey::Escape);
    opened.named(NamedKey::Escape);

    // Back to the list from it: the list as it was, its selection kept.
    opened.run("back-board-list");
    assert_eq!(opened.cursor(), list_pane);
    assert_eq!(opened.selected().as_deref(), Some("child one"));

    // The next task's thread takes the same pane.
    opened.character("j");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the next thread", || opened.cursor() == thread_pane);
    let (_, state) = opened.kept(thread_pane);
    assert_eq!(
        state.as_str(),
        Some(format!("{in_list}, task: 3}}").as_str())
    );
    assert_eq!(opened.model(|model| model.tab_panes(list_pane).len()), 2);
    opened.until("the thread, made again", || {
        opened.texts("title") == ["child two"]
    });
}

#[test]
fn a_task_is_its_band_its_body_and_its_posts_and_what_is_shown_is_read() {
    let opened = thread_of("thread", 7, 700);
    assert_eq!(opened.texts("title"), ["the task"]);
    assert_eq!(opened.texts("author"), ["Owner", "Agent", "System"]);
    assert_eq!(opened.texts("button"), ["Reply", "Close", "Session"]);
    assert!(
        opened
            .text_of(opened.all("column")[0])
            .contains("what it is about")
    );
    // The status is a chip in the band.
    assert!(opened.texts("chip").contains(&"review".to_string()));

    // Posts come up unread; one that has been in view is read, and a long
    // one that is read folds to its opening lines.
    opened.until("the first post read", || {
        (opened.texts("chip").iter())
            .filter(|chip| *chip == "Unread")
            .count()
            < 3
    });
    opened.until("the long post folded", || !opened.all("more").is_empty());
    let folded = opened.text_of(opened.all("post")[1]);
    assert!(
        folded.contains("line 1") && !folded.contains("line 60"),
        "{folded}"
    );

    // The session's button asks for the bound session, which the
    // workspace has not: it says so.
    opened.click(opened.all("button")[2]);
    opened.until("what went wrong", || !opened.all("notice").is_empty());
    assert!(opened.texts("notice")[0].contains("no such session"));
}

#[test]
fn the_keys_move_the_post_cursor_fold_a_post_and_reach_the_fields() {
    let opened = thread_of("cursor", 7, 700);
    opened.until("the long post folded", || !opened.all("more").is_empty());
    let current = || {
        let posts = opened.all("post");
        let current = opened.all("current");
        current
            .first()
            .and_then(|current| posts.iter().position(|post| post == current))
    };
    assert_eq!(current(), Some(0));
    opened.character("j");
    assert_eq!(current(), Some(1));
    // `e` opens the folded post under the cursor, and shuts it again.
    opened.character("e");
    opened.until("the post in full", || opened.all("more").is_empty());
    assert!(opened.text_of(opened.all("post")[1]).contains("line 60"));
    opened.character("e");
    opened.until("the post folded", || !opened.all("more").is_empty());
    opened.character("k");
    assert_eq!(current(), Some(0));

    // Enter goes to the reply field; what is sent from it is the owner's
    // post. Escape goes back to the posts.
    opened.key(Key::Named(NamedKey::Enter));
    opened.commit("an answer");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the reply posted", || opened.all("post").len() == 4);
    assert!(opened.text_of(opened.all("post")[3]).contains("an answer"));
    let stored = opened.store.show(7).unwrap().expect("the task");
    assert_eq!(
        stored.comments.last().map(|post| post.author.as_str()),
        Some("owner")
    );
    opened.key(Key::Named(NamedKey::Escape));
    opened.character("j");
    assert_eq!(current(), Some(1));

    // A press in the reply field takes the keys there too, and Escape
    // takes them back to the posts; the band's Reply puts them in the
    // field again.
    let field = horizon_ui::testing::find(&opened.app, opened.all("composer")[0], "input")[0];
    opened.click(field);
    opened.key(Key::Named(NamedKey::Escape));
    opened.character("k");
    assert_eq!(current(), Some(0));
    let reply = opened.all("actions")[0];
    let reply = horizon_ui::testing::find(&opened.app, reply, "button")[0];
    opened.click(reply);
    opened.commit("x");
    opened.character("j");
    assert_eq!(current(), Some(0), "typed, not moved");
    // A press on the band takes the keys back to the thread, and Enter
    // puts them in the field again.
    opened.click(opened.all("title")[0]);
    opened.character("j");
    assert_eq!(current(), Some(1));
    opened.key(Key::Named(NamedKey::Enter));
    opened.character("k");
    assert_eq!(current(), Some(1), "typed, not moved");
}

#[test]
fn a_task_that_is_not_there_says_so() {
    let opened = thread_of("missing", 99, 700);
    assert_eq!(opened.all("missing").len(), 1);
    assert!(opened.all("post").is_empty());
}

#[test]
fn the_actions_are_beside_the_title_or_in_a_narrow_band_under_it() {
    let bounds = |opened: &Opened, class: &str| {
        let node = opened.all(class)[0];
        let document = opened.app.document();
        let document = document.borrow();
        let bounds = document.get_client_bounding_rect(node).expect("a box");
        (bounds.x, bounds.y, bounds.width, bounds.height)
    };
    // Wide enough for both: the actions at the title's right, level with
    // it, and the field for a status at the end of the line under them.
    let opened = thread_of("wide", 7, 700);
    opened.app.resolve();
    let (title, actions) = (bounds(&opened, "title"), bounds(&opened, "actions"));
    assert!(actions.0 >= title.0 + title.2, "{title:?} {actions:?}");
    assert!((actions.1 - title.1).abs() < 2., "{title:?} {actions:?}");
    let (chips, status) = (bounds(&opened, "chips"), bounds(&opened, "status"));
    assert!(status.0 > chips.0 + chips.2, "{chips:?} {status:?}");
    assert!(chips.1 >= title.1 + title.3, "{title:?} {chips:?}");
    assert_eq!(opened.all("actions").len(), 1);
    drop(opened);

    // Too narrow: the title has the row, and the actions are at the end
    // of the line under it, after the field.
    let opened = thread_of("narrow", 7, 420);
    opened.until("the band stacked", || {
        let (title, actions) = (bounds(&opened, "title"), bounds(&opened, "actions"));
        actions.1 >= title.1 + title.3
    });
    opened.app.resolve();
    let (title, actions) = (bounds(&opened, "title"), bounds(&opened, "actions"));
    assert!(actions.1 >= title.1 + title.3, "{title:?} {actions:?}");
    let status = bounds(&opened, "status");
    assert!(actions.0 >= status.0 + status.2, "{status:?} {actions:?}");
    assert!(title.2 > 300., "the title has the row: {title:?}");
    assert_eq!(opened.all("actions").len(), 1);
    assert_eq!(opened.texts("button"), ["Reply", "Close", "Session"]);
}

/// Another process's write is handed to the board's one writer, the
/// extension's instance, which writes it and answers; the list shows it.
#[test]
fn a_write_from_another_process_is_written_by_the_boards_instance() {
    let opened = list("through", vec![item(1, "first task", "m", None, "")]);
    let root = horizon_project::project_root(&opened.project).unwrap();
    let write = |request: &horizon_board::write::Request| {
        let text = serde_json::to_string(request).unwrap();
        let wave = |text: &str| format!("{text:?}");
        opened.answered(
            "plugin-command",
            serde_json::json!({
                "extension": "board", "name": "write",
                "arguments": [wave(&root.to_string_lossy()), wave(&text)],
            }),
        )
    };
    let answer = write(&horizon_board::write::Request::Add {
        title: "from elsewhere".to_string(),
        body: String::new(),
        parent: None,
        position: Position::Bottom,
    });
    let EnvelopeBody::Answered { text } = answer else {
        panic!("{answer:?}");
    };
    let reply: horizon_board::write::Reply = serde_json::from_str(&text).unwrap();
    std::assert_matches!(reply, horizon_board::write::Reply::Item(item) if item.id == 2);
    opened.until("the task written", || {
        opened.titles() == ["first task", "from elsewhere"]
    });
    assert_eq!(opened.stored(), ["first task", "from elsewhere"]);

    // One the board cannot make is refused, in its words.
    let answer = write(&horizon_board::write::Request::Comment {
        id: 99,
        author: "owner".to_string(),
        text: "to nothing".to_string(),
    });
    let EnvelopeBody::Error(refused) = answer else {
        panic!("{answer:?}");
    };
    assert!(refused.message.contains("99"), "{refused:?}");
}

#[test]
fn a_tab_with_a_tasks_thread_open_is_left_and_come_back_to() {
    let opened = list("tabs", tasks());
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the task", || opened.all("actions").len() == 1);
    let tab = opened.model(Workspace::active_tab_index);

    // Away from it: the thread, off the page in a split whose boxes are
    // gone, goes on being laid out after.
    opened.chord();
    opened.named(NamedKey::Tab);
    assert_ne!(opened.model(Workspace::active_tab_index), tab);
    opened.app.resolve();

    // And back: the thread is shown as it was.
    opened.named(NamedKey::Tab);
    assert_eq!(opened.model(Workspace::active_tab_index), tab);
    assert_eq!(opened.all("actions").len(), 1);
}
