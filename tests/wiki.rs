//! The wiki view, an extension (`plugins/wiki`), in a pane of the shell
//! over a project's wiki on disk: a page drawn, a passage selected and
//! commented on, the thread it starts read and replied in, and what the
//! answering side writes arriving by the files.
//!
//! The component is built before these run (`scripts/gate.sh`):
//! `scripts/extensions.sh build`.

use horizon_ui::testing::Driven;
use std::path::PathBuf;

use horizon::workspace::{Opening, Shell};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_ui::blitz_dom::{LocalName, NodeId};
use horizon_ui::testing::{click_at, select};
use horizon_ui::{App, El};
use horizon_wiki::Store;
use horizon_workspace::Workspace;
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
    store: Store,
    app: App,
    shell: Shell,
}

const PAGE: &str = "---\ntitle: Sandbox\nstatus: draft\n---\n\
The **helper** runs `nono` first.\n\n\
Then the agent, see [the other page](other.md).\n\n\
- one item\n- another item\n";

fn open(name: &str) -> Opened {
    open_at(name, 900)
}

fn open_at(name: &str, width: u32) -> Opened {
    open_with(name, width, None)
}

/// A shell `width` wide with the wiki and the agent's extension, over a project
/// (a repository) with a wiki of two pages, and a wiki pane on the page
/// `sandbox`: 900 has room for a margin beside the text, 500 has not.
/// With `agent`, the agent extension's sessions are that program's.
fn open_with(name: &str, width: u32, agent: Option<PathBuf>) -> Opened {
    open_in(name, width, agent, horizon_config::RawConfig::default())
}

/// [`open_with`], the shell read from `config`.
fn open_in(
    name: &str,
    width: u32,
    agent: Option<PathBuf>,
    config: horizon_config::RawConfig,
) -> Opened {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("hzb-wiki-{name}-{}", std::process::id())));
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
    // wiki in it, and tells it where that is.
    unsafe { std::env::set_var("HORIZON_DATA_HOME", scratch.0.join("data")) };
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status()
        .unwrap();
    assert!(made.success());
    let store = Store::for_dir(&project).expect("the project's wiki");
    store.write_page("sandbox", PAGE).unwrap();
    store
        .write_page("other", "---\ntitle: Other\n---\nAnother page.\n")
        .unwrap();
    store
        .write_page("index", "---\ntitle: Overview\n---\nWhat the project is.\n")
        .unwrap();

    // Only the extensions these use, as each one read takes a while: the
    // wiki, and the agent's, which provides the wiki its sessions
    // (`horizon-ext:agent/sessions`).
    let built = support::package_dir().join("target/wasm32-wasip3/debug");
    let extensions = vec![
        built.join("horizon_wiki_plugin.wasm"),
        built.join("horizon_agent_plugin.wasm"),
    ];
    let agent = agent.map(horizon::agent_program::AgentProgram::own);
    // (The test's person has permitted its agent.)
    let mut config = config;
    if let Some(agent) = &agent {
        let permitted = support::permitting("agent", agent).grants.extension;
        config.grants.extension.extend(permitted);
    }
    let starter = agent
        .as_ref()
        .map(|_| std::sync::Arc::new(horizon::process::Starter::default()));
    let (app, shell, _) = support::open_shell(
        width,
        700,
        Opening {
            extensions,
            agent_program: agent.map(std::sync::Arc::new),
            starter,
            config,
            ..Opening::default()
        },
    );
    let opened = Opened {
        _scratch: scratch,
        project,
        store,
        app,
        shell,
    };
    // (The extensions are read once the shell is drawn.)
    opened.until("the extensions", || opened.shell.extensions_read());
    let answer = opened.new_wiki(&["sandbox"]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the page", || opened.text().contains("runs"));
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
    /// `horizon new wiki <arguments>`, from the project.
    fn new_wiki(&self, arguments: &[&str]) -> EnvelopeBody {
        let answer = self.shell.control(&ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({
                "plugin": "wiki",
                "arguments": arguments,
                "directory": self.project,
                "activate": true,
            }),
        }));
        self.app.run_effects();
        self.app.resolve();
        answer
    }

    /// What the cursor's pane keeps: its title and its state.
    fn kept(&self) -> (String, String) {
        self.model(|model| {
            let plugin = (model.cursor_pane_id())
                .and_then(|pane| model.pane_plugin(pane))
                .expect("the pane's plugin");
            (
                plugin.title.clone(),
                plugin.state.as_str().unwrap_or_default().to_string(),
            )
        })
    }

    fn text(&self) -> String {
        horizon_ui::testing::text(&self.app)
    }

    /// The elements of a class in the cursor's pane, the wiki's, in
    /// document order.
    fn all(&self, class: &str) -> Vec<NodeId> {
        let pane = (self.model(Workspace::cursor_pane_id))
            .and_then(|pane| self.shell.pane_element(pane))
            .expect("the cursor's pane, drawn");
        horizon_ui::testing::find(&self.app, pane, class)
    }

    fn texts(&self, class: &str) -> Vec<String> {
        (self.all(class).into_iter())
            .map(|node| self.text_of(node))
            .collect()
    }

    /// The element a block's own text is in: its first child.
    fn text_root(&self, block: usize) -> El {
        let block = self.all("block")[block];
        let document = self.app.document();
        let document = document.borrow();
        El(document.get_node(block).unwrap().children[0])
    }

    /// A node's box: its left, top, width and height.
    fn bounds(&self, node: NodeId) -> (f64, f64, f64, f64) {
        let document = self.app.document();
        let document = document.borrow();
        let bounds = document.get_client_bounding_rect(node).expect("a box");
        (bounds.x, bounds.y, bounds.width, bounds.height)
    }

    /// Selects `passage` in the first block and sends `comment` on it.
    fn comment_on(&self, passage: &str, comment: &str) {
        let threads = self.all("thread").len();
        let root = self.text_root(0);
        let at = (self.text_of(self.all("block")[0]).find(passage)).expect("the passage");
        select(&self.app, (root, at), (root, at + passage.len()));
        self.until("the offer", || !self.all("offer").is_empty());
        self.key(Key::Character("c".into()));
        // (Beside the text, or in the dialog.)
        self.until("the field", || {
            !self.all("new").is_empty() || !self.all("dialog").is_empty()
        });
        self.commit(comment);
        self.key(Key::Named(NamedKey::Enter));
        self.until("the thread", || self.all("thread").len() > threads);
    }

    fn click(&self, node: NodeId) {
        let (x, y, width, height) = self.bounds(node);
        click_at(&self.app, (x + width / 2.) as f32, (y + height / 2.) as f32);
        self.app.run_effects();
        self.app.resolve();
    }

    /// The dialog's `Close`. (A tab's button to close it has the class
    /// too.)
    fn close_of_the_dialog(&self) -> NodeId {
        horizon_ui::testing::find(&self.app, self.all("dialog")[0], "close")[0]
    }

    /// The threads on the page `sandbox`, as the log on disk has them.
    fn threads(&self) -> Vec<horizon_wiki::thread::Thread> {
        let page = horizon_wiki::page::page_id(&self.store.read_page("sandbox").unwrap()).unwrap();
        self.store.threads(page).unwrap()
    }

    /// Runs the command `name` the cursor's pane's view declares, once it
    /// is read from its document.
    fn run(&self, name: &str) {
        self.until(name, || self.shell.execute_plugin(name));
        self.settle();
    }
}

#[test]
fn a_page_is_asked_for_by_its_name_from_its_project() {
    let opened = open("asked");
    let tabs = |opened: &Opened| opened.model(Workspace::tab_count);
    assert_eq!(tabs(&opened), 2);
    // The tab is named for the page's file, which is what the pane keeps.
    opened.until("the title", || opened.kept().0 == "sandbox.md");
    let page = opened.store.page_path("sandbox").unwrap();
    assert!(
        opened.kept().1.contains(&*page.to_string_lossy()),
        "{:?}",
        opened.kept()
    );

    // A page there is not is refused, with the extension's own words.
    let missing = opened.new_wiki(&["no-such-page"]);
    let EnvelopeBody::Error(error) = &missing else {
        panic!("{missing:?}");
    };
    assert!(format!("{error:?}").contains("no page"), "{error:?}");
    // With no page named, the overview, in a pane of its own.
    let answer = opened.new_wiki(&[]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the overview", || {
        opened.text().contains("What the project is.")
    });
    assert_eq!(tabs(&opened), 3);
    // Asked for a page a pane shows already, that pane is the one.
    let answer = opened.new_wiki(&["sandbox"]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    assert_eq!(tabs(&opened), 3);
}

#[test]
fn a_page_is_its_header_and_its_blocks() {
    let opened = open("page");
    assert_eq!(opened.text_of(opened.all("heading")[0]), "Sandbox");
    // The front matter's other fields, as chips.
    assert_eq!(opened.text_of(opened.all("fields")[0]), "status draft");
    // A paragraph, a paragraph, and each item of the list on its own.
    let blocks: Vec<String> = (opened.all("block").into_iter())
        .map(|block| opened.text_of(block))
        .collect();
    assert_eq!(
        blocks,
        [
            "The helper runs nono first.",
            "Then the agent, see the other page.",
            "one item",
            "another item"
        ]
    );

    // A link to another page of the wiki is followed in place: the pane
    // keeps the page it went to, and goes back from it.
    opened.click(opened.all("link")[0]);
    opened.until("the other page", || opened.text().contains("Another page."));
    opened.until("the page kept", || opened.kept().1.contains("other.md"));
    opened.key(Key::Character("h".into()));
    opened.until("the first page", || opened.text().contains("runs"));
    opened.until("the page kept again", || {
        opened.kept().1.contains("sandbox.md")
    });
}

/// The extension's command, by the name its manifest gives, carried out
/// on the cursor's pane: `back` goes back as the key does.
#[test]
fn the_pages_command_by_its_name_goes_back_as_the_key_does() {
    let opened = open("back-command");
    opened.click(opened.all("link")[0]);
    opened.until("the other page", || opened.text().contains("Another page."));
    opened.until("the page kept", || opened.kept().1.contains("other.md"));
    opened.run("back");
    opened.until("the first page", || opened.text().contains("runs"));
    opened.until("the page kept again", || {
        opened.kept().1.contains("sandbox.md")
    });
}

/// A post's age is how long ago it was written, in the board's form; a
/// time that cannot be read is shown as it is stored.
#[test]
fn a_posts_age_is_shown_as_it_was_written() {
    use horizon_wiki::annotation::{Agent, Annotation, format_utc, markdown_body};

    let opened = open("age");
    opened.a_thread_on_helper();
    let page = horizon_wiki::page::page_id(&opened.store.read_page("sandbox").unwrap()).unwrap();
    let root = opened.threads()[0].root.id.clone();
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |since| since.as_millis() as u64);
    let mut reply = Annotation::reply(
        &root,
        Agent::session(uuid::Uuid::new_v4()),
        markdown_body("An answer."),
    );
    reply.created = format_utc((now - 5 * 60_000 - 30_000) / 1_000);
    opened.store.append_annotation(page, &reply).unwrap();
    let mut unknown = Annotation::reply(
        &root,
        Agent::session(uuid::Uuid::new_v4()),
        markdown_body("Another answer."),
    );
    unknown.created = "yesterday".to_string();
    opened.store.append_annotation(page, &unknown).unwrap();
    opened.until("the replies", || opened.all("post").len() == 3);
    assert_eq!(opened.texts("when"), ["just now", "5m ago", "yesterday"]);
}

impl Opened {
    /// "helper", selected in the first block's text, and `c`: the field to
    /// comment on it in.
    fn commenting(&self) {
        let root = self.text_root(0);
        select(&self.app, (root, 4), (root, 10));
        self.until("the offer", || self.all("offer").len() == 1);
        self.key(Key::Character("c".into()));
        self.until("the field", || self.all("new").len() == 1);
    }

    /// A thread started on "helper" by a comment sent.
    fn a_thread_on_helper(&self) {
        self.commenting();
        self.commit("Which helper?");
        self.key(Key::Named(NamedKey::Enter));
        self.until("the thread", || !self.all("thread").is_empty());
    }

    /// The first thread's head pressed twice, shut and open again, with
    /// its field.
    fn thread_opened_again(&self) {
        self.click(self.all("head")[0]);
        self.until("the thread shut", || self.all("post").is_empty());
        self.click(self.all("head")[0]);
        self.until("the thread open", || self.all("composer").len() == 1);
    }
}

/// A passage selected in a block's text: the offer to comment is set
/// after the block, and `c` takes it, with the passage quoted.
#[test]
fn a_selected_passage_is_offered_a_comment() {
    let opened = open("offer");
    opened.commenting();
    assert!(opened.text_of(opened.all("new")[0]).contains("“helper”"));
}

/// What is typed and sent starts a thread on the passage: written to the
/// page's log, marked in the page, and open beside its block; the page
/// still reads as it did around the mark.
#[test]
fn a_comment_sent_starts_a_thread_on_the_passage() {
    let opened = open("thread");
    opened.a_thread_on_helper();
    assert!(opened.all("new").is_empty());
    assert_eq!(opened.threads().len(), 1);
    assert_eq!(opened.text_of(opened.all("mark")[0]), "helper");
    let thread = opened.all("thread")[0];
    assert!(opened.text_of(thread).contains("1 comment"));
    assert!(opened.text_of(thread).contains("Which helper?"));
    assert_eq!(
        opened.text_of(opened.all("block")[0]),
        "The helper runs nono first."
    );
}

/// Enter pressed twice before the comment it sends is written writes it
/// once.
#[test]
fn a_comment_sent_twice_at_once_is_written_once() {
    use horizon_ui::blitz_traits::events::{BlitzKeyEvent, KeyState, UiEventData};

    let opened = open("twice");
    opened.commenting();
    opened.commit("Which helper?");
    for _ in 0..2 {
        opened.app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
            text: None,
            key: Key::Named(NamedKey::Enter),
            code: keyboard_types::Code::Enter,
            modifiers: keyboard_types::Modifiers::default(),
            location: keyboard_types::Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
        }));
    }
    opened.until("the thread", || !opened.all("thread").is_empty());
    opened.settle();
    assert_eq!(opened.threads().len(), 1);
}

/// The pane has room for a margin: the thread is beside the text, level
/// with the block its passage is in.
#[test]
fn a_thread_is_beside_its_block_where_the_pane_has_a_margin() {
    let opened = open("beside");
    opened.a_thread_on_helper();
    opened.until("the thread beside its block", || {
        let (block, card) = (
            opened.bounds(opened.all("block")[0]),
            opened.bounds(opened.all("thread")[0]),
        );
        card.0 >= block.0 + block.2 && (card.1 - block.1).abs() < 1.
    });
}

/// The head shuts the thread and opens it; opened, it has the field, and
/// what is sent from it is a reply.
#[test]
fn a_threads_head_shuts_and_opens_it_and_what_is_sent_from_it_is_a_reply() {
    let opened = open("reply");
    opened.a_thread_on_helper();
    opened.thread_opened_again();
    opened.commit("The supervised one.");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the reply", || opened.all("post").len() == 2);
    assert!(
        opened
            .text_of(opened.all("thread")[0])
            .contains("2 comments")
    );
    let threads = opened.threads();
    assert_eq!(threads[0].replies[0].body.value, "The supervised one.");
}

/// The answering side lists the comment it is answering beside the log,
/// which the view sees by the file.
#[test]
fn a_comment_being_answered_is_shown_so() {
    let opened = open("replying");
    opened.a_thread_on_helper();
    let id = opened.threads()[0].root.id.clone();
    opened.store.write_replying(&[id].into()).unwrap();
    opened.until("the answer on its way", || {
        !opened.all("replying").is_empty()
    });
}

/// Escape leaves a thread's field.
#[test]
fn escape_leaves_a_threads_field() {
    let opened = open("escape");
    opened.a_thread_on_helper();
    opened.thread_opened_again();
    opened.key(Key::Named(NamedKey::Escape));
    opened.until("the field left", || opened.all("composer").is_empty());
}

/// What a selection covers is read as the page's text, across the
/// elements a paragraph's text is in (bold, code) and in a list's item.
#[test]
fn a_selection_is_read_as_the_text_it_covers_across_bold_and_code() {
    let opened = open("across");
    // "helper runs no": from inside the bold to inside the code.
    let root = opened.text_root(0);
    select(&opened.app, (root, 4), (root, 18));
    opened.until("the offer", || opened.all("offer").len() == 1);
    opened.key(Key::Character("c".into()));
    opened.until("the field", || opened.all("new").len() == 1);
    assert!(
        opened
            .text_of(opened.all("new")[0])
            .contains("“helper runs no”"),
        "{}",
        opened.text_of(opened.all("new")[0])
    );
}

#[test]
fn a_selection_in_a_lists_item_is_read_as_its_text() {
    let opened = open("item");
    // The element the second item's text is laid out in.
    let item = {
        let block = opened.all("block")[3];
        let document = opened.app.document();
        let document = document.borrow();
        let mut next = vec![block];
        let mut found = None;
        while let Some(id) = next.pop() {
            let node = document.get_node(id).unwrap();
            if (node.element_data())
                .is_some_and(|element| element.attr(LocalName::from("data-source")).is_some())
            {
                found = Some(El(id));
                break;
            }
            next.extend(node.children.iter().rev());
        }
        found.expect("the item's text")
    };
    select(&opened.app, (item, 0), (item, 7));
    opened.until("the offer", || opened.all("offer").len() == 1);
    opened.key(Key::Character("c".into()));
    opened.until("the field", || opened.all("new").len() == 1);
    assert!(
        opened.text_of(opened.all("new")[0]).contains("“another”"),
        "{}",
        opened.text_of(opened.all("new")[0])
    );
}

#[test]
fn a_comment_is_answered_by_the_threads_agent_session() {
    let program = support::package_dir().join("target/debug/horizon-scripted-agent");
    assert!(
        program.is_file(),
        "no {}: run `cargo build --workspace` first",
        program.display()
    );
    let opened = open_with("answered", 900, Some(program));
    opened.comment_on("helper", "Which helper?");

    // The thread's session is started through the agent extension, and
    // its answer is written to the thread as the session's reply.
    opened.until("the reply", || {
        opened
            .threads()
            .first()
            .is_some_and(|thread| !thread.replies.is_empty())
    });
    let thread = &opened.threads()[0];
    let reply = &thread.replies[0];
    assert!(
        reply.body.value.starts_with("answer to: "),
        "{:?}",
        reply.body.value
    );
    assert!(
        reply.body.value.contains("Which helper?"),
        "{:?}",
        reply.body.value
    );
    let session = opened
        .store
        .thread_session(&thread.root.id)
        .expect("the thread's session");
    assert!(reply.creator.id.contains(&session), "{:?}", reply.creator);
    // The view shows it, and nothing is awaited any longer.
    opened.until("the reply shown", || opened.all("post").len() == 2);
    opened.until("nothing awaited", || opened.all("replying").is_empty());
}

#[test]
fn threads_in_the_margin_do_not_cover_each_other() {
    let opened = open("margin");
    // Two threads on the same block.
    opened.comment_on("helper", "Which helper?");
    opened.comment_on("nono", "Why first?");
    opened.until("the second below the first", || {
        let threads = opened.all("thread");
        let (first, second) = (opened.bounds(threads[0]), opened.bounds(threads[1]));
        second.1 >= first.1 + first.3
    });
    // Both open, the margin runs past the end of the text, and the page
    // scrolls to the end of it.
    assert_eq!(opened.all("post").len(), 2);
    let last = opened.bounds(opened.all("thread")[1]);
    let row = opened.bounds(opened.all("row")[0]);
    let text = opened.bounds(opened.all("text")[0]);
    assert!(last.1 + last.3 > text.1 + text.3, "{last:?} {text:?}");
    assert!(row.1 + row.3 >= last.1 + last.3 - 1., "{row:?} {last:?}");
}

#[test]
fn a_narrow_pane_has_its_threads_in_the_text() {
    let opened = open_at("narrow", 500);
    opened.comment_on("helper", "Which helper?");
    assert!(opened.all("aside").is_empty());
    let (block, card) = (
        opened.bounds(opened.all("block")[0]),
        opened.bounds(opened.all("thread")[0]),
    );
    assert!(card.1 >= block.1 + block.3, "{block:?} {card:?}");
    assert!((card.0 - block.0).abs() < 1., "{block:?} {card:?}");
}

impl Opened {
    /// The header's button pressed: the other layout of the comments.
    fn other_layout(&self, now: &str) {
        self.click(self.all("layout")[0]);
        self.until("the other layout", || {
            self.text_of(self.all("layout")[0]) == now
        });
    }
}

/// The wiki with its comments in a dialog.
fn in_the_dialog_layout(name: &str) -> Opened {
    let opened = open(name);
    opened.other_layout("Comments in the margin");
    opened
}

/// The header's button goes to the other layout, and says the way back.
#[test]
fn the_headers_button_goes_to_the_other_layout_and_says_the_way_back() {
    let opened = open("layout");
    assert_eq!(
        opened.text_of(opened.all("layout")[0]),
        "Comments in a dialog"
    );
    opened.other_layout("Comments in the margin");
}

/// A new comment is written in the dialog, which stays open on the thread
/// it starts; in the page the thread is its head line alone, in the text
/// and not beside it.
#[test]
fn the_dialog_keeps_a_new_thread_open() {
    let opened = in_the_dialog_layout("dialog");
    opened.comment_on("helper", "Which helper?");
    opened.until("the dialog", || opened.all("dialog").len() == 1);
    let dialog = opened.all("dialog");
    assert!(opened.text_of(dialog[0]).contains("“helper”"));
    assert!(opened.text_of(dialog[0]).contains("Which helper?"));
    let thread = opened.all("thread")[0];
    assert!(!opened.text_of(thread).contains("Which helper?"));
    let (block, card) = (opened.bounds(opened.all("block")[0]), opened.bounds(thread));
    assert!(card.1 >= block.1 + block.3, "{block:?} {card:?}");
}

impl Opened {
    /// A thread on "helper" started in the dialog, and replied to there.
    fn replied_in_the_dialog(&self) {
        self.comment_on("helper", "Which helper?");
        self.until("the dialog", || self.all("dialog").len() == 1);
        self.commit("And why?");
        self.key(Key::Named(NamedKey::Enter));
        self.until("the reply", || self.all("post").len() == 2);
    }
}

/// A reply goes to the thread, and shows in the dialog.
#[test]
fn a_reply_in_the_dialog_goes_to_the_thread() {
    let opened = in_the_dialog_layout("dialog-reply");
    opened.replied_in_the_dialog();
    assert_eq!(opened.threads()[0].replies[0].body.value, "And why?");
}

/// `Close` leaves nothing open, and the thread's head opens it again.
#[test]
fn close_leaves_nothing_open_and_a_threads_head_opens_the_dialog_again() {
    let opened = in_the_dialog_layout("dialog-close");
    opened.comment_on("helper", "Which helper?");
    opened.until("the dialog", || opened.all("dialog").len() == 1);
    opened.click(opened.close_of_the_dialog());
    opened.until("the dialog closed", || opened.all("dialog").is_empty());
    opened.click(opened.all("head")[0]);
    opened.until("the dialog again", || opened.all("dialog").len() == 1);
    opened.click(opened.close_of_the_dialog());
    opened.until("the dialog closed again", || {
        opened.all("dialog").is_empty()
    });
}

/// Back in the margin, a thread is open there as it was left, and its
/// head shuts it and opens it on its field.
#[test]
fn back_in_the_margin_a_thread_is_open_as_it_was_left() {
    let opened = in_the_dialog_layout("dialog-back");
    opened.replied_in_the_dialog();
    opened.click(opened.close_of_the_dialog());
    opened.until("the dialog closed", || opened.all("dialog").is_empty());
    opened.other_layout("Comments in a dialog");
    opened.until("the thread open in the margin", || {
        opened.all("aside").len() == 1 && opened.all("post").len() == 2
    });
    assert!(opened.all("dialog").is_empty());
    opened.click(opened.all("head")[0]);
    opened.until("the thread shut", || opened.all("post").is_empty());
    opened.click(opened.all("head")[0]);
    opened.until("the thread open on its field", || {
        opened.all("post").len() == 2 && opened.all("composer").len() == 1
    });
}

#[test]
fn threads_move_between_the_margin_and_the_text_as_the_pane_is_resized() {
    use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};

    let opened = open("resized");
    opened.comment_on("helper", "Which helper?");
    opened.comment_on("nono", "Why first?");
    let resize = |width: u32| {
        let document = opened.app.document();
        (document.borrow_mut()).set_viewport(Viewport::new(width, 700, 1., ColorScheme::Light));
    };
    // Narrower, wider, and again: the margin is not displayed while there
    // is none, and its threads are made again each time it is.
    for _ in 0..3 {
        resize(500);
        opened.until("no margin", || opened.all("aside").is_empty());
        assert_eq!(opened.all("thread").len(), 2);
        resize(900);
        opened.until("a margin", || opened.all("aside").len() == 2);
        assert_eq!(opened.all("thread").len(), 2);
    }
    // A thread opened and shut in the margin after that.
    opened.click(opened.all("head")[0]);
    opened.click(opened.all("head")[0]);
    assert_eq!(opened.all("thread").len(), 2);
}

#[test]
fn a_thread_gone_to_by_its_key_has_its_passage_brought_into_view() {
    let opened = open("reveal");
    let filler: String = (1..=40)
        .map(|number| format!("Paragraph {number} of what follows.\n\n"))
        .collect();
    let page = format!("---\ntitle: Long\n---\nThe **helper** runs first.\n\n{filler}");
    opened.store.write_page("long", &page).unwrap();
    let answer = opened.new_wiki(&["long"]);
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("the long page", || opened.text().contains("Paragraph 1 "));
    opened.comment_on("helper", "Which helper?");
    // Scrolled away from the passage, and back to it by the key for the
    // next thread.
    let shown = |opened: &Opened| {
        let (_, y, _, height) = opened.bounds(opened.all("block")[0]);
        y + height > 0. && y < 700.
    };
    for _ in 0..4 {
        opened.key(Key::Character(" ".into()));
    }
    opened.until("the passage scrolled away", || !shown(&opened));
    opened.key(Key::Character("n".into()));
    opened.until("the passage in view", || shown(&opened));
}

/// Paints a thread beside its passage, open, with the owner's comment, an
/// agent session's answer and the owner's reply, in this machine's theme,
/// to the file `HORIZON_WIKI_OUT` names (a PPM). A picture for a person to
/// look at; run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_WIKI_OUT"]
fn paint_a_thread() {
    use horizon_wiki::annotation::{Agent, Annotation, markdown_body};
    let out = std::env::var("HORIZON_WIKI_OUT").expect("HORIZON_WIKI_OUT");
    let opened = open_in("paint", 900, None, horizon_config::load().clone());
    opened.a_thread_on_helper();
    let page = horizon_wiki::page::page_id(&opened.store.read_page("sandbox").unwrap()).unwrap();
    let root = opened.threads()[0].root.id.clone();
    let answer = Annotation::reply(
        &root,
        Agent::session(uuid::Uuid::new_v4()),
        markdown_body("The one in `src/helper.rs`, which reads the store."),
    );
    opened.store.append_annotation(page, &answer).unwrap();
    opened.thread_opened_again();
    opened.until("the answer", || opened.all("post").len() == 2);
    opened.commit("Then it should be named for what it reads.");
    opened.key(Key::Named(NamedKey::Enter));
    opened.until("the reply", || opened.all("post").len() == 3);
    opened.settle();
    horizon_ui::testing::paint(&opened.app).write_ppm(out);
}
