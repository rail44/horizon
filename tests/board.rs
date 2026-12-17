//! The board, an extension (`plugins/board`), in panes of the shell over a
//! project's store on disk: the task list and a task's thread, what the
//! keys and the pointer do in them, what they write, what another writer
//! writes arriving, and the thread shown beside the list.
//!
//! The component is built before these run (`scripts/gate.sh`):
//! `scripts/extensions.sh build`.

use horizon_ui::testing::Driven;
use std::path::PathBuf;

use horizon::workspace::{Opening, Shell};
use horizon_board::{BoardEvent, Comment, Item, Position, Store, sample_envelopes};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::testing::{Pointer, click_at, pointer};
use horizon_workspace::{PaneId, Workspace};
use keyboard_types::{Key, NamedKey};

mod support;
use support::OnTheShell;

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

/// A task with a body and three posts (the agent's long enough to fold),
/// and a second task with nothing.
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
            ..Item::default()
        },
        item(8, "another", "b", None, ""),
    ]
}

/// A shell `width` wide with the board, the one extension these use, over a project
/// (a repository) whose board holds `items`.
fn open(name: &str, items: Vec<Item>, width: u32) -> Opened {
    open_in(name, items, width, horizon_config::RawConfig::default())
}

/// [`open`], the shell read from `config`.
fn open_in(name: &str, items: Vec<Item>, width: u32, config: horizon_config::RawConfig) -> Opened {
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

    let (app, shell, _) = support::open_shell(
        width,
        600,
        Opening {
            extensions: vec![
                support::package_dir().join("target/wasm32-wasip3/debug/horizon_board_plugin.wasm"),
            ],
            config,
            ..Opening::default()
        },
    );
    let opened = Opened {
        _scratch: scratch,
        project,
        store: Store::own(events),
        app,
        shell,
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
    thread_of_items(name, thread(), task, width)
}

/// [`thread_of`], the project's board holding `items`.
fn thread_of_items(name: &str, items: Vec<Item>, task: u64, width: u32) -> Opened {
    let opened = open(name, items, width);
    let answer = opened.new_pane(&["board.thread", &task.to_string()]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    // (The task is read after the thread is built: its title is empty
    // until it comes.)
    opened.until("the page", || {
        opened.texts("title").iter().any(|title| !title.is_empty())
            || !opened.all("missing").is_empty()
    });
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
        self.settle();
        answer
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

    fn click(&self, node: NodeId) {
        let (x, y) = self.middle(node);
        click_at(&self.app, x, y);
        self.settle();
    }

    fn named(&self, key: NamedKey) {
        self.key_with(Key::Named(key), keyboard_types::Modifiers::default());
    }

    /// Runs the command `name` the cursor's pane's view declares, once it
    /// is read from its document.
    fn run(&self, name: &str) {
        self.until(name, || self.shell.execute_plugin(name));
        self.settle();
    }

    /// The board's tasks in the order the store keeps them.
    fn stored(&self) -> Vec<String> {
        let stored = self.store.list(None, true).unwrap().items;
        (horizon_board::tree_order(&stored, false).into_iter())
            .map(|(item, _)| item.title.clone())
            .collect()
    }
}

/// The tasks are the tree in rank order, the first row selected, in a view
/// of the extension's whose name says which.
#[test]
fn the_tasks_are_the_tree_in_rank_order() {
    let opened = list("tree", tasks());
    assert_eq!(
        opened.titles(),
        ["first", "child one", "child two", "second"]
    );
    assert_eq!(opened.selected().as_deref(), Some("first"));
    assert_eq!(opened.kept(opened.cursor()).0, "board.list");
}

/// The post nobody has read marks its row.
#[test]
fn a_post_nobody_has_read_marks_its_row() {
    let opened = list("unread", tasks());
    assert_eq!(opened.all("unread"), vec![opened.all("row")[0]]);
    assert_eq!(opened.all("unread-dot").len(), 1);
}

/// A status is a chip, and a task without one a dot.
#[test]
fn a_tasks_status_is_a_chip() {
    let opened = list("status", tasks());
    assert_eq!(opened.texts("chip"), ["doing", "review"]);
}

/// A row's age is how long ago its last post was, in the board's form.
#[test]
fn a_rows_age_is_shown_as_it_was_written() {
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |since| since.as_millis() as u64);
    let mut items = tasks();
    items[0].comments[0].at = Some(now - 5 * 60_000 - 30_000);
    let opened = list("row-age", items);
    assert_eq!(opened.texts("meta")[0], "5m ago · 1 post");
}

/// The finished task is behind the band, which `o` opens and shuts.
#[test]
fn the_finished_tasks_are_behind_one_row_that_o_opens_and_shuts() {
    let opened = list("finished", tasks());
    let band = opened.texts("band");
    assert_eq!(band.len(), 1);
    assert!(band[0].contains('1'), "{band:?}");
    opened.character("o");
    assert_eq!(opened.titles().last().map(String::as_str), Some("finished"));
    opened.character("o");
    assert_eq!(opened.titles().len(), 4);
}

#[test]
fn the_keys_move_the_lists_selection() {
    let opened = list("keys", tasks());
    opened.character("j");
    assert_eq!(opened.selected().as_deref(), Some("child one"));
    opened.key(Key::Named(NamedKey::ArrowDown));
    assert_eq!(opened.selected().as_deref(), Some("child two"));
    opened.character("k");
    assert_eq!(opened.selected().as_deref(), Some("child one"));
}

/// A task finished by another writer goes into the folded band, and the
/// selection goes to the row that took its place; reopened, it is
/// selected again.
#[test]
fn a_task_finished_elsewhere_keeps_the_selection_on_what_took_its_place() {
    let opened = list("finished-elsewhere", tasks());
    // (A finished child stays under its parent, so the top-level task is
    // the one that leaves the rows when it is finished.)
    opened.click(opened.all("row")[3]);
    assert_eq!(opened.selected().as_deref(), Some("second"));
    futures::executor::block_on(opened.store.set_status(4, "done")).unwrap();
    opened.until("the task finished", || {
        opened.titles() == ["first", "child one", "child two"]
    });
    assert_eq!(opened.selected().as_deref(), Some("child two"));
    futures::executor::block_on(opened.store.set_status(4, "")).unwrap();
    opened.until("the task reopened", || {
        opened.titles() == ["first", "child one", "child two", "second"]
    });
    assert_eq!(opened.selected().as_deref(), Some("second"));
}

/// `h` on a leaf selects its parent; again, it folds the parent, and the
/// children's rows go. `l` unfolds it.
#[test]
fn h_selects_a_leafs_parent_and_folds_it_and_l_unfolds_it() {
    let opened = list("fold", tasks());
    opened.character("j");
    opened.character("h");
    assert_eq!(opened.selected().as_deref(), Some("first"));
    opened.character("h");
    assert_eq!(opened.titles(), ["first", "second"]);
    opened.character("j");
    assert_eq!(opened.selected().as_deref(), Some("second"));
    opened.character("k");
    opened.character("l");
    assert_eq!(opened.titles().len(), 4);
}

/// A click selects a row, and the fold's own triangle folds.
#[test]
fn a_click_selects_a_row_and_the_triangle_folds() {
    let opened = list("click", tasks());
    opened.click(opened.all("row")[3]);
    assert_eq!(opened.selected().as_deref(), Some("second"));
    opened.click(opened.all("disclosure")[0]);
    assert_eq!(opened.titles(), ["first", "second"]);
    assert_eq!(opened.selected().as_deref(), Some("second"));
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
    opened.settle();
    assert_eq!(opened.all("carried"), vec![rows[3]]);
    assert_eq!(opened.all("ghost").len(), 1);
    assert_eq!(opened.all("above").len(), 1);
    // Over a row that is not its sibling there is nowhere to land.
    let (x, y) = opened.middle(rows[1]);
    pointer(&opened.app, x, y, Pointer::Drag);
    opened.settle();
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

/// A title typed into the list's field and Enter: the task is in the
/// store, and so in the list.
#[test]
fn a_task_added_in_the_list_is_written() {
    let opened = list("written", vec![item(1, "first task", "m", None, "")]);
    opened.click(opened.all("add")[0]);
    opened.commit("second task");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the task added", || {
        opened.titles() == ["first task", "second task"]
    });
    assert_eq!(opened.stored(), ["first task", "second task"]);
}

/// A task written by another writer reaches the list by the file.
#[test]
fn a_task_written_elsewhere_reaches_the_list() {
    let opened = list("elsewhere", vec![item(1, "first task", "m", None, "")]);
    let added = opened.store.add("second task", "", None, Position::Bottom);
    futures::executor::block_on(added).unwrap();
    opened.until("the task written elsewhere", || {
        opened.titles() == ["first task", "second task"]
    });
}

/// Moved up among its siblings by the list's command, a task is written
/// where it went.
#[test]
fn a_task_moved_up_by_the_lists_command_is_written_where_it_went() {
    let opened = list(
        "moved",
        vec![
            item(1, "first task", "m", None, ""),
            item(2, "second task", "n", None, ""),
        ],
    );
    opened.character("j");
    opened.run("move-board-task-up");
    opened.until("the task moved", || {
        opened.titles() == ["second task", "first task"]
    });
    assert_eq!(opened.stored(), ["second task", "first task"]);
}

/// The list, and the second task's thread opened from it by Enter: the
/// shell, the list's pane, the thread's, and the list's state as text
/// without its closing brace.
fn a_thread_beside_the_list(name: &str) -> (Opened, PaneId, PaneId, String) {
    let opened = list(name, tasks());
    let list_pane = opened.cursor();
    let project = opened.kept(list_pane).1;
    let in_list = project.as_str().unwrap().trim_end_matches('}').to_string();
    opened.character("j");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the thread", || opened.cursor() != list_pane);
    let thread_pane = opened.cursor();
    opened.until("the task", || opened.all("actions").len() == 1);
    (opened, list_pane, thread_pane, in_list)
}

/// Enter on a task: its thread, beside the list, with the keys.
#[test]
fn a_tasks_thread_opens_beside_the_list() {
    let (opened, list_pane, thread_pane, in_list) = a_thread_beside_the_list("beside");
    let (name, state) = opened.kept(thread_pane);
    assert_eq!(name, "board.thread");
    assert_eq!(
        state.as_str(),
        Some(format!("{in_list}, task: 2}}").as_str())
    );
    assert_eq!(opened.model(|model| model.tab_panes(list_pane).len()), 2);
}

/// The palette lists the commands of the view the cursor's pane shows, and
/// not another view's.
#[test]
fn the_palette_lists_the_commands_of_the_view_the_cursor_is_on() {
    let (opened, ..) = a_thread_beside_the_list("palette");
    opened.chord();
    opened.character(":");
    opened.commit("add board task");
    assert_eq!(opened.all("item").len(), 0);
}

/// Back to the list from a thread: the list as it was, its selection
/// kept.
#[test]
fn the_list_is_come_back_to_from_a_thread_as_it_was() {
    let (opened, list_pane, ..) = a_thread_beside_the_list("back");
    opened.run("back-board-list");
    assert_eq!(opened.cursor(), list_pane);
    assert_eq!(opened.selected().as_deref(), Some("child one"));
}

/// The next task's thread takes the same pane.
#[test]
fn the_next_tasks_thread_takes_the_same_pane() {
    let (opened, list_pane, thread_pane, in_list) = a_thread_beside_the_list("next");
    opened.run("back-board-list");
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

/// A task's thread is its band (its title, its actions, its status as a
/// chip), its body and its posts with their authors.
#[test]
fn a_task_is_its_band_its_body_and_its_posts() {
    let opened = thread_of("thread", 7, 700);
    assert_eq!(opened.texts("title"), ["the task"]);
    assert_eq!(opened.texts("author"), ["Owner", "Agent", "System"]);
    assert_eq!(opened.texts("button"), ["Reply", "Close"]);
    assert!(
        opened
            .text_of(opened.all("column")[0])
            .contains("what it is about")
    );
    assert!(opened.texts("chip").contains(&"review".to_string()));
}

/// Posts come up unread; one that has been in view is read, and a long one
/// that is read folds to its opening lines.
#[test]
fn what_is_shown_of_a_thread_is_read_and_a_long_post_read_folds() {
    let opened = thread_of("read", 7, 700);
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
}

/// A post's age is how long ago it was written, in the board's form, and
/// the band says when the task last moved.
#[test]
fn a_posts_age_is_shown_as_it_was_written() {
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |since| since.as_millis() as u64);
    let at = now - 5 * 60_000 - 30_000;
    let mut items = thread();
    items[0].comments[0].at = Some(at);
    items[0].comments[2].at = Some(at);
    let opened = thread_of_items("age", items, 7, 700);
    assert_eq!(opened.texts("time"), ["5m ago", "5m ago"]);
    assert_eq!(opened.texts("updated"), ["Updated 5m ago"]);
}

/// Task 7's thread, its long post folded once read.
fn the_thread_of_task_7(name: &str) -> Opened {
    let opened = thread_of(name, 7, 700);
    opened.until("the long post folded", || !opened.all("more").is_empty());
    opened
}

impl Opened {
    /// Which post the thread's cursor is on.
    fn current(&self) -> Option<usize> {
        let posts = self.all("post");
        let current = self.all("current");
        current
            .first()
            .and_then(|current| posts.iter().position(|post| post == current))
    }
}

#[test]
fn j_and_k_move_the_post_cursor() {
    let opened = the_thread_of_task_7("cursor");
    assert_eq!(opened.current(), Some(0));
    opened.character("j");
    assert_eq!(opened.current(), Some(1));
    opened.character("k");
    assert_eq!(opened.current(), Some(0));
}

/// `e` opens the folded post under the cursor, and shuts it again.
#[test]
fn e_opens_the_folded_post_under_the_cursor_and_shuts_it() {
    let opened = the_thread_of_task_7("fold");
    opened.character("j");
    opened.character("e");
    opened.until("the post in full", || opened.all("more").is_empty());
    assert!(opened.text_of(opened.all("post")[1]).contains("line 60"));
    opened.character("e");
    opened.until("the post folded", || !opened.all("more").is_empty());
}

/// Enter goes to the reply field; what is sent from it is the owner's
/// post. Escape goes back to the posts.
#[test]
fn enter_goes_to_the_reply_field_and_what_is_sent_is_the_owners_post() {
    let opened = the_thread_of_task_7("reply");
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
    assert_eq!(opened.current(), Some(1));
}

/// A press in the reply field takes the keys there too, and Escape takes
/// them back to the posts; the band's Reply puts them in the field again.
#[test]
fn a_press_in_the_reply_field_or_on_reply_takes_the_keys_there() {
    let opened = the_thread_of_task_7("field");
    let field = horizon_ui::testing::find(&opened.app, opened.all("composer")[0], "input")[0];
    opened.click(field);
    opened.key(Key::Named(NamedKey::Escape));
    opened.character("j");
    assert_eq!(opened.current(), Some(1));
    let reply = opened.all("actions")[0];
    let reply = horizon_ui::testing::find(&opened.app, reply, "button")[0];
    opened.click(reply);
    opened.commit("x");
    opened.character("j");
    assert_eq!(opened.current(), Some(1), "typed, not moved");
}

/// A press on the band takes the keys back to the thread, and Enter puts
/// them in the field again.
#[test]
fn a_press_on_the_band_takes_the_keys_back_to_the_thread() {
    let opened = the_thread_of_task_7("band");
    opened.key(Key::Named(NamedKey::Enter));
    opened.click(opened.all("title")[0]);
    opened.character("j");
    assert_eq!(opened.current(), Some(1));
    opened.key(Key::Named(NamedKey::Enter));
    opened.character("k");
    assert_eq!(opened.current(), Some(1), "typed, not moved");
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
    opened.settle();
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
    let opened = thread_of("narrow", 7, 365);
    opened.until("the band stacked", || {
        let (title, actions) = (bounds(&opened, "title"), bounds(&opened, "actions"));
        actions.1 >= title.1 + title.3
    });
    opened.settle();
    let (title, actions) = (bounds(&opened, "title"), bounds(&opened, "actions"));
    assert!(actions.1 >= title.1 + title.3, "{title:?} {actions:?}");
    let status = bounds(&opened, "status");
    assert!(actions.0 >= status.0 + status.2, "{status:?} {actions:?}");
    assert!(title.2 > 300., "the title has the row: {title:?}");
    assert_eq!(opened.all("actions").len(), 1);
    assert_eq!(opened.texts("button"), ["Reply", "Close"]);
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
    opened.settle();

    // And back: the thread is shown as it was.
    opened.named(NamedKey::Tab);
    assert_eq!(opened.model(Workspace::active_tab_index), tab);
    assert_eq!(opened.all("actions").len(), 1);
}

/// Paints a task's thread -- the owner's post, an agent's, the system's --
/// in this machine's theme, to the file `HORIZON_BOARD_OUT` names (a PPM).
/// A picture for a person to look at; run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_BOARD_OUT"]
fn paint_a_thread() {
    let out = std::env::var("HORIZON_BOARD_OUT").expect("HORIZON_BOARD_OUT");
    let opened = open_in("paint", thread(), 700, horizon_config::load().clone());
    let answer = opened.new_pane(&["board.thread", "7"]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the posts", || opened.all("post").len() == 3);
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}
