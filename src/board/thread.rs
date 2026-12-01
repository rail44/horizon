//! One board task's thread: its title, state and actions in a band, its
//! body and posts in a column that marks what has been shown as read,
//! and a field to reply in.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::board::chrome;
use crate::board::model::{
    self, THREAD_KEYS, ThreadCommand, Voice, fold_preview, read_through, status_text, step_post,
    task_session_id, unread_count, voice,
};
use horizon_board::{Comment, Item, read_position_advances};
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::{Accessor, Keyed, memo, untrack};
use horizon_ui::{
    Callback, Component, El, OneOf, dispatched, each_layout, el, prevent_default, relayout,
    stop_propagation,
};
use horizon_ui::{Setter, Stored, effect, on_cleanup, signal};
use horizon_workspace::SessionId;

use super::activity::task_session_state;
use keyboard_types::{Key, NamedKey};

use super::{Activity, Job, Sessions, Source, activity_chip, follow, run, tone, write_refusal};
use crate::background::Background;
use horizon_components::markdown::{Headings, render};
use horizon_components::{Button, ButtonKind, Chip, Field, Notice, NoticeTone, Prompt, Tone};

/// How many cells wide a post is taken to be when deciding whether to
/// fold it: an owner's is narrower by its indent.
const MEASURE_CELLS: usize = 72;
const OWNER_MEASURE_CELLS: usize = 60;
/// The reply field's rows.
const COMPOSER_MIN_ROWS: usize = 2;
const COMPOSER_MAX_ROWS: usize = 8;

mod styles {
    horizon_ui::css_module! {"
    .board-thread { display: flex; flex-direction: column; height: 100%; min-width: 240px;
                    outline: none; background: var(--background); color: var(--text);
                    font-family: var(--font-family); font-size: var(--body-size);
                    line-height: var(--body-line);
        /* Not `display: none`: what is inside these changes while there is
           no task, and blitz-dom lays out a box whose children changed
           while it was not displayed from the children it had. */
        &.none > .band, &.none > .column, &.none > .composer {
            visibility: hidden; flex: none; height: 0; min-height: 0; padding: 0;
            border: none; overflow: hidden; }
        .missing { padding: var(--u16); font-size: var(--meta-size);
                   line-height: var(--meta-line); color: var(--text-muted); }
        .band { position: relative; flex: none; display: flex; flex-direction: column;
                gap: var(--u8); padding: var(--u16); background: var(--band);
                border-bottom: var(--line) solid var(--border); }
        .top { display: flex; align-items: flex-start; gap: var(--u16); }
        .title { flex: 1; min-width: 0; overflow: hidden;
                 max-height: calc(var(--t1-line) * 2);
                 font-size: var(--t1-size); line-height: var(--t1-line); font-weight: 600; }
        .floor { position: absolute; visibility: hidden; height: 0;
                 width: calc(var(--t1-size) * 12 + var(--u16)); }
        .chips { display: flex; flex-wrap: wrap; align-items: center; gap: var(--u8);
                 min-width: 0; }
        .actions { flex: none; display: flex; align-items: center; gap: var(--u4); }
        .state { display: flex; align-items: center; gap: var(--u8); }
        .updated, .time, .hint, .more, .on-hover { font-size: var(--meta-size);
                                                   line-height: var(--meta-line);
                                                   color: var(--text-muted); }
        .spacer { flex: 1; min-width: 0; }
        .status { flex: none; width: calc(var(--u28) * 4);
                  font-size: var(--meta-size); line-height: var(--meta-line); }
        .notice { flex: none; padding: var(--u4) var(--u24) 0 var(--u24); }
        .column { flex: 1; min-height: 0; overflow-y: scroll; display: flex;
                  flex-direction: column; gap: var(--u8);
                  padding: var(--u24) var(--u24) var(--u32) var(--u24); }
        .post { position: relative; flex: none; padding: var(--u8) var(--u16);
                border: var(--line) solid var(--border); border-radius: var(--radius); }
        .post.owner { margin-left: var(--u24); border-color: transparent;
                      background: var(--band); }
        .post .bar { position: absolute; left: 0; top: 0; bottom: 0; width: var(--line-strong); }
        .post.current .bar { background: var(--accent); }
        .post .head { display: flex; align-items: baseline; gap: var(--u4); }
        .author { font-weight: 600; }
        .on-hover { display: flex; gap: var(--u4); opacity: 0; cursor: pointer; }
        .post:hover .on-hover { opacity: 1; }
        .text { margin-top: var(--u4); }
        .text.plain { white-space: pre-wrap; }
        .post.system .text { color: var(--text-muted); }
        .more { margin-top: var(--u4); color: var(--accent); cursor: pointer; }
        .composer { flex: none; display: flex; flex-direction: column; gap: var(--u2);
                    padding: var(--u8) var(--u24); border-top: var(--line) solid var(--border); }
        .send { display: flex; align-items: center; justify-content: flex-end; gap: var(--u2); }
        .key { padding: 0 var(--u4); border: var(--line) solid var(--border); border-radius: 3px;
               font-size: var(--micro-size); line-height: var(--micro-line);
               color: var(--text-muted); }
        .hint { font-size: var(--micro-size); line-height: var(--micro-line); }
    }
"}
}

/// What the thread asks of whatever holds it.
#[derive(Clone, Debug)]
pub enum Asked {
    /// The agent session bound to the task, in a pane. `failed` is told
    /// what went wrong.
    OpenSession {
        session: SessionId,
        failed: Callback<String>,
    },
    /// `text` to the task's session, `session` when it has one, else a new
    /// one; its answer goes to the task's thread (board #117).
    Consult {
        task: u64,
        session: Option<SessionId>,
        text: String,
        failed: Callback<String>,
    },
}

/// (What is asked is the same whoever is to be told of a failure.)
impl PartialEq for Asked {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::OpenSession { session, .. }, Self::OpenSession { session: other, .. }) => {
                session == other
            }
            (
                Self::Consult {
                    task,
                    session,
                    text,
                    ..
                },
                Self::Consult {
                    task: other_task,
                    session: other_session,
                    text: other_text,
                    ..
                },
            ) => task == other_task && session == other_session && text == other_text,
            _ => false,
        }
    }
}

/// What the thread keeps that is not a signal.
struct Held {
    source: Source,
    background: Background,
    ask: Box<dyn Fn(Asked)>,
}

/// A task's thread as a pane keeps it: the task read from the store,
/// the post the keyboard is on and the posts opened, what is typed, and
/// where the keys are. Its commands change it; the view
/// ([`BoardThreadView`]) is given it and follows it.
#[derive(Clone, Copy)]
pub struct BoardThread {
    pub task: Accessor<u64>,
    set_task: Setter<u64>,
    item: Accessor<Option<Item>>,
    set_item: Setter<Option<Item>>,
    positions: Accessor<HashMap<u64, String>>,
    set_positions: Setter<HashMap<u64, String>>,
    /// The post the keyboard is on.
    pub cursor: Accessor<Option<usize>>,
    set_cursor: Setter<Option<usize>>,
    /// The long posts opened in full.
    expanded: Accessor<HashSet<String>>,
    set_expanded: Setter<HashSet<String>>,
    pub notice: Accessor<Option<String>>,
    set_notice: Setter<Option<String>>,
    /// What the sessions the task is bound to are doing.
    pub activity: Activity,
    typed: Accessor<String>,
    set_typed: Setter<String>,
    status_typed: Accessor<String>,
    set_status_typed: Setter<String>,
    /// The post to bring into view: the view does, and takes it.
    reveal: Accessor<Option<usize>>,
    set_reveal: Setter<Option<usize>>,
    /// Whether the keys are in the reply's field: the view puts them
    /// there or back in the thread as this changes, and tells it where
    /// they went.
    composing: Accessor<bool>,
    set_composing: Setter<bool>,
    held: Stored<Rc<Held>>,
}

type Read = (Option<Item>, HashMap<u64, String>);

impl BoardThread {
    fn held(&self) -> Rc<Held> {
        self.held.with(Rc::clone)
    }

    /// Says what went wrong with something asked for, on the notice line.
    fn failed(&self) -> Callback<String> {
        let notice = self.set_notice;
        Callback::new(move |error| notice.set(Some(error)))
    }

    /// Reads the task again.
    pub fn load(&self) {
        let (this, held) = (*self, self.held());
        let id = self.task.get_untracked();
        let read = move |store: horizon_board::Store| -> Job<Read> {
            Box::pin(async move { Ok((store.show(id)?, store.read_positions("owner")?)) })
        };
        run(&held.background, held.source.clone(), read, move |read| {
            match read {
                Ok((item, positions)) => {
                    // (A task shown since the read began is not this one.)
                    if this.task.get_untracked() != id {
                        return;
                    }
                    let posts = item.as_ref().map_or(0, |item| item.comments.len());
                    this.set_item.set(item);
                    this.set_positions.set(positions);
                    let cursor = match (this.cursor.get_untracked(), posts) {
                        (_, 0) => None,
                        (Some(index), posts) => Some(index.min(posts - 1)),
                        (None, _) => Some(0),
                    };
                    this.set_cursor.set(cursor);
                }
                Err(error) => this.set_notice.set(Some(error.to_string())),
            }
        });
    }

    fn mutate(&self, job: impl FnOnce(horizon_board::Store) -> Job<()> + Send + 'static) {
        let (this, held) = (*self, self.held());
        run(
            &held.background,
            held.source.clone(),
            job,
            move |wrote| match wrote {
                Ok(()) => {
                    this.set_notice.set(None);
                    this.load();
                }
                Err(error) => this.set_notice.set(Some(write_refusal(&error))),
            },
        );
    }

    /// Shows another task in the same view.
    fn show_task(&self, task: u64) {
        if self.task.get_untracked() == task {
            return;
        }
        self.set_task.set(task);
        self.set_item.set(None);
        self.set_cursor.set(None);
        self.set_expanded.set(HashSet::new());
        self.set_notice.set(None);
        self.load();
    }

    /// The agent session bound to the task.
    pub fn task_session(&self) -> Option<SessionId> {
        self.item
            .with_untracked(|item| item.as_ref().and_then(task_session_id))
    }

    fn posts(&self) -> usize {
        (self.item).with_untracked(|item| item.as_ref().map_or(0, |item| item.comments.len()))
    }

    /// A post shown is a post read: the owner's read position moves to it
    /// if it is further on.
    fn mark_displayed(&self, message: String) {
        let advanced = self.item.with_untracked(|item| {
            let item = item.as_ref()?;
            let current = self
                .positions
                .with_untracked(|positions| positions.get(&item.id).cloned());
            read_position_advances(item, current.as_deref(), &message).then_some(item.id)
        });
        let Some(id) = advanced else {
            return;
        };
        self.set_positions.update(|positions| {
            positions.insert(id, message.clone());
        });
        let held = self.held();
        let mark = move |store: horizon_board::Store| -> Job<()> {
            Box::pin(async move { store.mark_read(id, "owner", &message).await })
        };
        run(&held.background, held.source.clone(), mark, |_| {});
    }

    pub fn execute(&self, command: ThreadCommand) {
        match command {
            ThreadCommand::NextPost | ThreadCommand::PreviousPost => {
                let forward = command == ThreadCommand::NextPost;
                let cursor = self.cursor.get_untracked();
                let next = step_post(self.posts(), cursor, forward);
                if next != cursor {
                    self.set_cursor.set(next);
                    self.set_reveal.set(next);
                }
            }
            ThreadCommand::ToggleCurrentPost => {
                let id = self.item.with_untracked(|item| {
                    let index = self.cursor.get_untracked()?;
                    Some(item.as_ref()?.comments.get(index)?.id.clone())
                });
                if let Some(id) = id {
                    self.execute(ThreadCommand::TogglePost(id));
                }
            }
            ThreadCommand::TogglePost(id) => self.set_expanded.update(|expanded| {
                if !expanded.remove(&id) {
                    expanded.insert(id);
                }
            }),
            ThreadCommand::SelectPost(index) => {
                if index < self.posts() {
                    self.set_cursor.set(Some(index));
                    self.set_composing.set(false);
                }
            }
            ThreadCommand::FocusComposer => self.set_composing.set(true),
            ThreadCommand::Type(typed) => self.set_typed.set(typed),
            ThreadCommand::TypeStatus(typed) => self.set_status_typed.set(typed),
            ThreadCommand::LeaveComposer => self.set_composing.set(false),
            ThreadCommand::ToggleClosed => {
                let state = (self.item)
                    .with_untracked(|item| item.as_ref().map(|item| (item.id, !item.is_closed)));
                if let Some((id, closed)) = state {
                    self.mutate(move |store| {
                        Box::pin(async move { store.set_closed(id, closed, None).await })
                    });
                }
            }
            ThreadCommand::SaveStatus => {
                let id = self.task.get_untracked();
                let status = self.status_typed.get_untracked().trim().to_string();
                if status.is_empty() {
                    return;
                }
                self.set_status_typed.set(String::new());
                self.mutate(move |store| {
                    Box::pin(async move { store.set_status(id, &status).await })
                });
            }
            ThreadCommand::OpenTaskSession => {
                if let Some(session) = self.task_session() {
                    (self.held().ask)(Asked::OpenSession {
                        session,
                        failed: self.failed(),
                    });
                }
            }
            ThreadCommand::PostMessage => {
                let id = self.task.get_untracked();
                let text = self.typed.get_untracked().trim().to_string();
                if text.is_empty() {
                    return;
                }
                self.set_typed.set(String::new());
                let consulted = text.clone();
                self.mutate(move |store| {
                    Box::pin(async move { store.comment(id, "owner", &text).await })
                });
                (self.held().ask)(Asked::Consult {
                    task: id,
                    session: self.task_session(),
                    text: consulted,
                    failed: self.failed(),
                });
            }
        }
    }
}

fn author_label(author: &str) -> String {
    match voice(author) {
        Voice::Owner => chrome::OWNER.to_string(),
        Voice::System => chrome::SYSTEM.to_string(),
        Voice::Agent if author == "agent" => chrome::AGENT.to_string(),
        Voice::Agent => author.to_string(),
    }
}

fn action(
    kind: ButtonKind,
    label: &str,
    on_command: Callback<ThreadCommand>,
    command: ThreadCommand,
) -> El {
    Button {
        label,
        kind,
        on_press: Some(Callback::new(move |()| on_command.run(command.clone()))),
        ..Default::default()
    }
    .view()
}

/// The task's actions: the same wherever in the band they are.
fn actions(on_command: Callback<ThreadCommand>, closed: bool, has_session: bool) -> El {
    let actions = el("div")
        .class(styles::ACTIONS)
        .child(action(
            ButtonKind::Primary,
            chrome::REPLY,
            on_command,
            ThreadCommand::FocusComposer,
        ))
        .child(action(
            ButtonKind::Plain,
            if closed {
                chrome::REOPEN
            } else {
                chrome::CLOSE
            },
            on_command,
            ThreadCommand::ToggleClosed,
        ));
    if has_session {
        actions.child(action(
            ButtonKind::Plain,
            chrome::SESSION,
            on_command,
            ThreadCommand::OpenTaskSession,
        ));
    }
    actions
}

/// What the band says of the task under its title: its status, what its
/// session is doing, how much of it is unread and when it was last
/// written to. Built again when the task changes.
/// What the line under the title says of the task: another when any of
/// what it shows changes, and built again.
#[derive(Clone, PartialEq)]
struct Said {
    item: Item,
    unread: usize,
}

impl Keyed for Said {
    type Key = (
        String,
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        usize,
    );

    fn key(&self) -> Self::Key {
        let item = &self.item;
        let updated = item.comments.last().map(|comment| comment.id.clone());
        (
            item.status.clone(),
            item.is_closed,
            item.session_id.clone(),
            item.review_session_id.clone(),
            updated,
            self.unread,
        )
    }
}

fn chips(state: BoardThread, item: &Item, unread: usize) -> El {
    let line = el("div").class(styles::CHIPS);
    let status = status_text(item);
    if !status.is_empty() {
        line.child(Chip {
            tone: tone(item).into(),
            text: status.into(),
        });
    }
    let (bound, activity) = (item.clone(), state.activity);
    activity_chip(line, move || {
        activity.with(|states| task_session_state(&bound, states))
    });
    if unread > 0 {
        line.child(Chip {
            tone: Tone::Accent.into(),
            text: chrome::unread_count(unread).into(),
        });
    }
    if let Some(at) = item.comments.last().and_then(|comment| comment.at) {
        let updated = chrome::updated(&chrome::relative_time(at, model::now_ms()));
        line.child(el("span").class(styles::UPDATED).text(&updated));
    }
    line
}

/// A post as the thread shows it, told apart by its comment.
#[derive(Clone, PartialEq)]
struct Post {
    index: usize,
    comment: Comment,
    unread: bool,
    expanded: bool,
}

impl Keyed for Post {
    type Key = String;

    fn key(&self) -> String {
        self.comment.id.clone()
    }
}

/// One post: what it shows follows the post as it is read, folded and
/// unfolded.
fn post(
    on_command: Callback<ThreadCommand>,
    current: &OneOf<Option<usize>>,
    post: Accessor<Post>,
) -> El {
    let current = current.clone();
    let (id, author, at) = post.with_untracked(|post| {
        let comment = &post.comment;
        (comment.id.clone(), comment.author.clone(), comment.at)
    });
    let spoken = voice(&author);
    let cells = match spoken {
        Voice::Owner => OWNER_MEASURE_CELLS,
        _ => MEASURE_CELLS,
    };
    // A long post that has been read is foldable to its opening lines.
    let preview = memo(move |_| {
        post.with(|post| {
            (!post.unread)
                .then(|| fold_preview(&post.comment.text, cells))
                .flatten()
        })
    });
    let expanded = move || post.with(|post| post.expanded);
    let fold = move || preview.get().filter(|_| !expanded());
    let shown = move || {
        fold().map_or_else(
            || post.with(|post| post.comment.text.clone()),
            |fold| fold.head,
        )
    };
    // An agent's post is Markdown; a person's, and the system's, is the
    // text as it was written.
    let text = match spoken {
        Voice::Agent => el("div").class(styles::TEXT).children(
            Accessor::from(move || vec![shown()])
                .el_each(|shown| render(&shown.get(), Headings::AsText, Rc::new(|_| {}))),
        ),
        _ => el("div")
            .class((styles::TEXT, styles::PLAIN))
            .text_dyn(shown),
    };
    let voice = match spoken {
        Voice::Owner => Some(styles::OWNER),
        Voice::System => Some(styles::SYSTEM),
        Voice::Agent => None,
    };
    let head = el("div").class(styles::HEAD).child(
        el("span")
            .class(styles::AUTHOR)
            .text(&author_label(&author)),
    );
    if let Some(at) = at {
        let age = chrome::relative_time(at, model::now_ms());
        head.child(el("span").class(styles::TIME).text(&age));
    }
    head.child(el("div").class(styles::SPACER));
    let collapse = id.clone();
    let on_hover = el("div")
        .class(styles::ON_HOVER)
        .child(el("span").text(chrome::REPLY).on("click", move |_| {
            on_command.run(ThreadCommand::FocusComposer)
        }))
        .when(
            move || preview.with(Option::is_some) && expanded(),
            move || {
                let id = collapse.clone();
                el("span").text(chrome::COLLAPSE).on("click", move |_| {
                    on_command.run(ThreadCommand::TogglePost(id.clone()));
                })
            },
        );
    head.child(on_hover).when(
        move || post.with(|post| post.unread),
        || Chip {
            tone: Tone::Accent.into(),
            text: chrome::UNREAD.into(),
        },
    );
    let index = move || post.with(|post| post.index);
    el("div")
        .class((styles::POST, voice))
        .class_dyn(move || current.is(&Some(index())).then_some(styles::CURRENT))
        .child(el("div").class(styles::BAR))
        .child(head)
        .child(text)
        .on("click", move |_| {
            on_command.run(ThreadCommand::SelectPost(untrack(index)))
        })
        .when(
            move || fold().is_some(),
            move || {
                let id = id.clone();
                el("div")
                    .class(styles::MORE)
                    .text_dyn(move || {
                        chrome::more_lines(fold().map_or(0, |fold| fold.hidden_lines))
                    })
                    .on("click", move |_| {
                        on_command.run(ThreadCommand::TogglePost(id.clone()));
                        stop_propagation();
                    })
            },
        )
}

impl BoardThread {
    /// The thread of `task` over `source`'s store, read at once and again
    /// whenever its log takes a write; `ask` hears what it asks for.
    pub fn new(
        source: Source,
        background: Background,
        // The task the thread is of: it follows it.
        given: Accessor<u64>,
        sessions: Sessions,
        ask: impl Fn(Asked) + 'static,
    ) -> Self {
        let (task, set_task) = signal(given.get_untracked());
        let (item, set_item) = signal(None);
        let (positions, set_positions) = signal(HashMap::new());
        let (cursor, set_cursor) = signal(None);
        let (expanded, set_expanded) = signal(HashSet::new());
        let (notice, set_notice) = signal(None);
        let (typed, set_typed) = signal(String::new());
        let (status_typed, set_status_typed) = signal(String::new());
        let (reveal, set_reveal) = signal(None);
        let (composing, set_composing) = signal(false);
        let thread = BoardThread {
            task,
            set_task,
            item,
            set_item,
            positions,
            set_positions,
            cursor,
            set_cursor,
            expanded,
            set_expanded,
            notice,
            set_notice,
            activity: sessions.activity,
            typed,
            set_typed,
            status_typed,
            set_status_typed,
            reveal,
            set_reveal,
            composing,
            set_composing,
            held: Stored::new(Rc::new(Held {
                source: source.clone(),
                background: background.clone(),
                ask: Box::new(ask),
            })),
        };
        // Whoever placed the thread is told which sessions its task names.
        effect(move |_| {
            (sessions.bound).set(thread.item.with(|item| {
                (item.as_ref()).map_or_else(Vec::new, |item| {
                    crate::board::model::bound_sessions(std::slice::from_ref(item))
                })
            }));
        });
        // Another task given from outside is shown in the same thread.
        effect(move |_| thread.show_task(given.get()));
        thread.load();
        if let Source::Root(root) = source {
            let stop = follow(root, background, move || thread.load());
            on_cleanup(move || drop(stop));
        }
        thread
    }

    /// Takes in what the background has finished: whether there was any.
    fn take_in(&self) -> bool {
        self.held().background.take_in()
    }
}

/// The thread's view, over the thread a pane keeps: it reads the thread,
/// and tells what is to be done to it.
pub struct BoardThreadView {
    pub thread: BoardThread,
    pub on_command: Callback<ThreadCommand>,
}

impl Component for BoardThreadView {
    fn view(self) -> El {
        view(self.thread, self.on_command)
    }
}

fn view(state: BoardThread, on_command: Callback<ThreadCommand>) -> El {
    let root = el("div").attr("tabindex", "0");
    let reply = el("textarea");
    let status = el("input").attr("type", "text");
    let column = el("div").class(styles::COLUMN);
    // Each post's element on the page, by the post's id, and the actions
    // as last built.
    let elements: Rc<RefCell<HashMap<String, El>>> = Rc::default();
    let built_actions: Rc<Cell<Option<El>>> = Rc::default();
    // Whether the band is too narrow for its title and its actions on one
    // row, so that the actions are on the line under the title.
    let (stacked, set_stacked) = signal(false);
    // The keys go where the thread says, as that changes; where they go
    // by a press is told it.
    effect(move |was: Option<bool>| {
        let composing = state.composing.get();
        if was.is_some() {
            match composing {
                true => reply.focus(),
                false => root.focus(),
            };
        }
        composing
    });
    reply.on("focusin", move |_| {
        on_command.run(ThreadCommand::FocusComposer)
    });
    root.on("focusin", move |event| {
        if event.target == root.0 {
            on_command.run(ThreadCommand::LeaveComposer);
        }
    });
    let found = move || state.item.with(Option::is_some);

    // The band: the title with the actions beside it, or, in a band too
    // narrow for both, at the end of the line under it; that line, of what
    // is said of the task and the field for a new status.
    let (stacked_now, set_stacked_now) = (stacked, set_stacked);
    let slot = move |stacked: bool| {
        move || {
            let shown = (state.item).with(|item| {
                (item.as_ref()).map(|item| (item.is_closed, item.session_id.is_some()))
            });
            (shown.filter(|_| stacked_now.get() == stacked))
                .into_iter()
                .collect::<Vec<_>>()
        }
    };
    let title = el("div").class(styles::TITLE).text_dyn(move || {
        (state.item).with(|item| {
            item.as_ref()
                .map_or_else(String::new, |item| item.title.clone())
        })
    });
    let (kept_actions, kept_again) = (built_actions.clone(), built_actions.clone());
    let top =
        el("div")
            .class(styles::TOP)
            .child(title)
            .children(Accessor::from(slot(false)).el_each(move |item| {
                let (closed, has_session) = &item.get();
                let built = actions(on_command, *closed, *has_session);
                kept_actions.set(Some(built));
                built
            }));
    let status_field = el("div").class(styles::STATUS).child(Field {
        input: status.on("keydown", move |event| {
            let DomEventData::KeyDown(key) = &event.data else {
                return;
            };
            match &key.key {
                Key::Named(NamedKey::Enter) => {
                    on_command.run(ThreadCommand::SaveStatus);
                    prevent_default();
                }
                Key::Named(NamedKey::Escape) => {
                    on_command.run(ThreadCommand::LeaveComposer);
                }
                _ => {}
            }
            // The field's keys are its own.
            stop_propagation();
        }),
        prompt: Some(Prompt {
            text: chrome::CHANGE_STATUS.into(),
            shown: Accessor::from(move || state.status_typed.with(String::is_empty)),
        }),
        value: Some(state.status_typed),
        on_input: Some(Callback::new(move |typed| {
            on_command.run(ThreadCommand::TypeStatus(typed))
        })),
    });
    let line = el("div")
        .class(styles::STATE)
        .children(
            Accessor::from(move || {
                let item = state.item.get();
                let unread = item.as_ref().map_or(0, |item| {
                    state
                        .positions
                        .with(|positions| unread_count(item, positions))
                });
                item.map(|item| Said { item, unread })
                    .into_iter()
                    .collect::<Vec<_>>()
            })
            .el_each(move |said| {
                let Said { item, unread } = said.get();
                chips(state, &item, unread)
            }),
        )
        .child(el("div").class(styles::SPACER))
        .child(status_field)
        .children(Accessor::from(slot(true)).el_each(move |item| {
            let (closed, has_session) = &item.get();
            let built = actions(on_command, *closed, *has_session);
            kept_again.set(Some(built));
            built
        }));
    // (As wide as the title is let get before the band stacks, with the
    // gap to the actions: what the stacking is decided by.)
    let floor = el("div").class(styles::FLOOR);
    let task_band = el("div")
        .class(styles::BAND)
        .child(top)
        .child(line)
        .child(floor);

    // The column: the task's body, then its posts.
    let known = elements.clone();
    // Which post the cursor is on, told to the post it leaves and the one
    // it reaches.
    let current = OneOf::new(move || state.cursor.get());
    column
        .children(
            Accessor::from(move || {
                let body = state.item.with(|item| {
                    let body = item.as_ref().map(|item| item.body.clone())?;
                    (!body.trim().is_empty()).then_some(body)
                });
                body.into_iter().collect::<Vec<_>>()
            })
            .el_each(|item| {
                let body = &item.get();
                el("div")
                    .class(styles::TEXT)
                    .child(render(body, Headings::AsText, Rc::new(|_| {})))
            }),
        )
        .children(
            Accessor::from(move || {
                let Some(item) = state.item.get() else {
                    return Vec::new();
                };
                let read = state
                    .positions
                    .with(|positions| read_through(&item, positions));
                let expanded = state.expanded.get();
                (item.comments.into_iter().enumerate())
                    .map(|(index, comment)| Post {
                        index,
                        unread: index >= read,
                        expanded: expanded.contains(&comment.id),
                        comment,
                    })
                    .collect::<Vec<_>>()
            })
            .el_each(move |shown| {
                let element = post(on_command, &current, shown);
                let id = shown.with_untracked(Keyed::key);
                known.borrow_mut().insert(id, element);
                element
            }),
        );

    let (rows, set_rows) = signal(COMPOSER_MIN_ROWS);
    let composer = el("div")
        .class(styles::COMPOSER)
        .child(Field {
            input: reply
                .attr("rows", "2")
                .attr_dyn("style", move || {
                    format!("height: calc(var(--body-line) * {})", rows.get())
                })
                .on("input", move |_| {
                    // As tall as its lines, within its bounds.
                    dispatched(move |page| {
                        if let Some(lines) = page.lines(reply) {
                            set_rows.set(lines.clamp(COMPOSER_MIN_ROWS, COMPOSER_MAX_ROWS));
                        }
                    });
                })
                .on("keydown", move |event| {
                    let DomEventData::KeyDown(key) = &event.data else {
                        return;
                    };
                    match &key.key {
                        Key::Named(NamedKey::Enter)
                            if !key.modifiers.shift() && !key.is_composing =>
                        {
                            on_command.run(ThreadCommand::PostMessage);
                            set_rows.set(COMPOSER_MIN_ROWS);
                            prevent_default();
                        }
                        Key::Named(NamedKey::Escape) => {
                            on_command.run(ThreadCommand::LeaveComposer);
                        }
                        _ => {}
                    }
                    stop_propagation();
                }),
            prompt: Some(Prompt {
                text: chrome::WRITE_REPLY.into(),
                shown: Accessor::from(move || state.typed.with(String::is_empty)),
            }),
            value: Some(state.typed),
            on_input: Some(Callback::new(move |typed| {
                on_command.run(ThreadCommand::Type(typed))
            })),
        })
        .child(
            el("div")
                .class(styles::SEND)
                .child(el("span").class(styles::KEY).text("Enter"))
                .child(el("span").class(styles::HINT).text(chrome::TO_SEND)),
        );

    // After each layout: the answers the store gave, the post the
    // keyboard moved to brought into view, and the posts in view read.
    let laid = elements.clone();
    each_layout(move |page| {
        if state.take_in() {
            relayout();
        }
        // (Not drawn, the column's box is whatever it last was.)
        if state.item.with_untracked(Option::is_none) {
            return;
        }
        // The band stacks when the title would get narrower than its
        // floor beside the actions.
        let wide = |element: El| page.size(element).map(|(width, _)| width);
        if let (Some(row), Some(least)) = (wide(top), wide(floor)) {
            let beside = built_actions.get().and_then(wide).unwrap_or(0.);
            let stacked = row < least + beside;
            if stacked_now.get_untracked() != stacked {
                set_stacked_now.set(stacked);
                relayout();
            }
        }
        let Some(view) = page.bounds(column) else {
            return;
        };
        let posts: Vec<(String, El)> = state.item.with_untracked(|item| {
            let ids = item.iter().flat_map(|item| &item.comments);
            let known = laid.borrow();
            ids.filter_map(|comment| Some((comment.id.clone(), *known.get(&comment.id)?)))
                .collect()
        });
        let reveal = state.reveal.get_untracked();
        if reveal.is_some() {
            // (Taken: what the view writes of the thread, until a post can
            // be brought into view as it is chosen.)
            state.set_reveal.set(None);
        }
        if let Some(index) = reveal
            && let Some(bounds) = posts.get(index).and_then(|(_, post)| page.bounds(*post))
        {
            let above = bounds.y - view.y;
            let below = (bounds.y + bounds.height) - (view.y + view.height);
            if above < 0. {
                column.scroll_by(0., above);
            } else if below > 0. {
                column.scroll_by(0., below);
            }
        }
        let read = state.item.with_untracked(|item| {
            let item = item.as_ref()?;
            Some(
                state
                    .positions
                    .with_untracked(|positions| read_through(item, positions)),
            )
        });
        let Some(read) = read else {
            return;
        };
        // The last unread post any part of which is in view.
        let shown = (posts.iter().enumerate().skip(read)).rfind(|(_, (_, post))| {
            page.bounds(*post).is_some_and(|bounds| {
                bounds.y < view.y + view.height && bounds.y + bounds.height > view.y
            })
        });
        if let Some((_, (id, _))) = shown {
            state.mark_displayed(id.clone());
            relayout();
        }
    });

    root.keys(super::list::keyed(THREAD_KEYS, move |command| {
        on_command.run(command)
    }))
    // The band, the column and the field are built once and stay: with no
    // task to show they are only not drawn.
    .class(styles::BOARD_THREAD)
    .class_dyn(move || (!found()).then_some(styles::NONE))
    .when(
        move || !found(),
        || {
            el("div")
                .class(styles::MISSING)
                .text(chrome::TASK_NOT_FOUND)
        },
    )
    .child(task_band)
    .when(
        move || found() && state.notice.with(Option::is_some),
        move || {
            Notice {
                tone: NoticeTone::Danger,
                text: (move || state.notice.get().unwrap_or_default()).into(),
            }
            .class(styles::NOTICE)
        },
    )
    .child(column)
    .child(composer)
}
