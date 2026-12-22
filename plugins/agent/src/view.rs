//! The agent's view (moved from the shell's `src/agent`): a scrolling column of the conversation's units above
//! a composer.
//!
//! What it draws is the display model
//! (`horizon_session_model::agent_display`) and its fixed labels. The column holds the
//! units near what is in view as elements of the document
//! ([`horizon_ui::windowed`]), or, asked to, all of them. Each place in
//! the conversation keeps its element, so the list knows how tall it is,
//! and a turn's element follows the turn as it goes on: a part that
//! changed is built again, and what the turn does now is said on one line
//! at its end, in one place from its start to its end.
//!
//! Here is the view put together: the conversation's column, with the
//! footer under it, and the view's root. The composer and what is offered
//! over it is `composer`, a turn's card and what is in it is `turn`, and
//! the sheet is `styles`.

use std::rc::Rc;

use horizon_ui::Accessor;
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::windowed::windowed;
use horizon_ui::{Callback, Component, El, el, prevent_default, stop_propagation};
use horizon_ui::{Setter, memo, signal};

use horizon_components::{
    self as components, Button, Notice as NoticeView, NoticeTone, markdown, stepped,
};
use horizon_ui::keys::Key;
use keyboard_types::Key as Pressed;

use horizon_session_model::agent_display::{Attachment, Message, chrome, local, mention, slash};
use horizon_session_model::agent_display::{
    ComposerMode, Ended, Notice, PlanView, SlashCommand, Stoppable, Task, Tone, Transcript, Turn,
    Unit, UsageView,
};

mod composer;
mod styles;
mod turn;

use composer::composer;
use turn::{Opened, approval_block, turn_card};

/// What is attached to the prompt being written.
#[derive(Clone, Debug, PartialEq)]
pub enum Attached {
    /// A file, by its path from the directory the files are listed from.
    File(String),
    /// An image, by its media type and a `data:` URL of its bytes.
    Image {
        mime_type: String,
        url: std::sync::Arc<str>,
    },
}

impl Attached {
    /// The image `pasted`: none where it was too large to be handed over.
    fn pasted(pasted: &horizon_ui::PastedImage) -> Option<Self> {
        use base64::Engine;

        let held = base64::engine::general_purpose::STANDARD.encode(pasted.bytes.as_ref()?);
        Some(Self::Image {
            url: format!("data:{};base64,{held}", pasted.mime_type).into(),
            mime_type: pasted.mime_type.clone(),
        })
    }

    /// What it is shown by: a file's name, an image's bytes, or its
    /// format's name where that is one not drawn.
    fn shown(&self) -> Attachment {
        match self {
            Self::File(path) => Attachment {
                name: path.rsplit('/').next().unwrap_or(path).to_string(),
                image: None,
            },
            Self::Image { mime_type, url } => Attachment::image("", mime_type, || url.clone()),
        }
    }
}

/// The session's files, as far as they are listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    /// Their paths from the directory listed.
    pub paths: Rc<Vec<String>>,
    /// Whether the listing goes on.
    pub listing: bool,
    /// Why there is none.
    pub refused: Option<String>,
}

/// The most files offered after an `@`.
const FILES_OFFERED: usize = 50;

/// What the view asks of whatever holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// A prompt: its text, and what is attached to it.
    Send(String, Vec<Attached>),
    /// The session's files are wanted, for those after an `@`.
    ListFiles,
    Approve(String),
    Deny(String),
    /// An approval answered with one of the options it offers, by id.
    Choose(String, String),
    Stop,
    /// Stop background work of the session.
    StopBackground(Stoppable),
    SwitchModel,
    /// A session of before is wanted in place of this one, not started.
    OpenPast,
}

/// The view's state: what it reads of the session it is given, and what
/// is its own (what is typed and attached, and what is offered over the
/// composer).
#[derive(Clone, Copy)]
struct Agent {
    units: Accessor<Vec<Rc<Unit>>>,
    ended: Accessor<Option<Ended>>,
    model: Accessor<String>,
    tasks: Accessor<Vec<Task>>,
    /// The plan the footer shows, and whether its entries are open.
    plan: Accessor<Option<PlanView>>,
    /// The session's context and cost.
    usage: Accessor<Option<UsageView>>,
    composer: Accessor<ComposerMode>,
    /// What the composer holds.
    typed: Accessor<String>,
    set_typed: Setter<String>,
    /// What is attached to the prompt being written.
    attached: Accessor<Vec<Attached>>,
    set_attached: Setter<Vec<Attached>>,
    /// The session's files that match the path being typed after an `@`,
    /// until Escape puts them away.
    files: Accessor<Vec<String>>,
    /// Escape put the commands away; typing brings them back.
    dismissed: Accessor<bool>,
    set_dismissed: Setter<bool>,
    /// The target of the link the pointer is on, where the link's text is
    /// not its target.
    link_target: Accessor<Option<String>>,
    set_link_target: Setter<Option<String>>,
    /// Why an image pasted was not attached, until something is typed.
    refused: Accessor<Option<&'static str>>,
    set_refused: Setter<Option<&'static str>>,
    /// The directory the session works in, once it is known.
    directory: Accessor<Option<String>>,
    /// The agent's commands whose names hold the one being typed after a
    /// leading `/`, until Escape puts them away (`docs/agent-pane-design.md`).
    offered: Accessor<Vec<SlashCommand>>,
    ask: Callback<Asked>,
    /// What the call of an occurrence id showed.
    surface: Callback<String, El>,
    /// The column, and the composer's field: what takes the focus when the
    /// view is given it.
    column: El,
    field: El,
}

impl Agent {
    /// The view's state, from what the view is given: what it reads of the
    /// session `shown` and of the files `listed`, and what is its own (what
    /// is typed and attached, and what is offered over the composer).
    fn new(
        shown: Shown,
        ask: Callback<Asked>,
        listed: Accessor<Files>,
        directory: Accessor<Option<String>>,
        surface: Callback<String, El>,
    ) -> Self {
        // What the view reads of the session: each tells its readers only of
        // a change of its own.
        let (typed, set_typed) = signal(String::new());
        let (dismissed, set_dismissed) = signal(false);
        let (attached, set_attached) = signal(Vec::<Attached>::new());
        let (refused, set_refused) = signal(None::<&'static str>);
        let (link_target, set_link_target) = signal(None::<String>);
        let commands = memo(move |_| {
            shown
                .with(|shown| (shown.as_ref()).map(|shown| shown.commands.clone()))
                .unwrap_or_default()
        });
        let files = memo(move |_| match dismissed.get() {
            true => Vec::new(),
            false => typed.with(|typed| match mention::typed_path(typed) {
                Some(path) => {
                    listed.with(|listed| mention::matching(&listed.paths, path, FILES_OFFERED))
                }
                None => Vec::new(),
            }),
        });
        let offered = memo(move |_| match dismissed.get() {
            true => Vec::new(),
            false => typed.with(|typed| match slash::typed_name(typed) {
                Some(name) => commands.with(|commands| slash::matching(commands, name)),
                None => Vec::new(),
            }),
        });
        Self {
            units: (move || {
                shown.with(|shown| {
                    shown
                        .as_ref()
                        .map(|shown| shown.units.clone())
                        .unwrap_or_default()
                })
            })
            .into(),
            ended: memo(move |_| shown.with(|shown| shown.as_ref().and_then(|shown| shown.ended))),
            model: memo(move |_| {
                shown
                    .with(|shown| (shown.as_ref()).map(|shown| shown.model.clone()))
                    .unwrap_or_default()
            }),
            tasks: memo(move |_| {
                shown
                    .with(|shown| (shown.as_ref()).map(|shown| shown.tasks.clone()))
                    .unwrap_or_default()
            }),
            plan: memo(move |_| {
                shown.with(|shown| (shown.as_ref()).and_then(|shown| shown.plan.clone()))
            }),
            usage: memo(move |_| {
                shown.with(|shown| (shown.as_ref()).and_then(|shown| shown.usage.clone()))
            }),
            composer: memo(move |_| {
                shown.with(|shown| {
                    (shown.as_ref()).map_or(ComposerMode::Idle, |shown| shown.composer.clone())
                })
            }),
            typed,
            set_typed,
            attached,
            set_attached,
            files,
            dismissed,
            set_dismissed,
            link_target,
            set_link_target,
            refused,
            set_refused,
            directory,
            offered,
            ask,
            surface,
            column: el("div").class(styles::COLUMN),
            field: el("textarea"),
        }
    }

    /// The path of the file on this machine `target` names, a link's or an
    /// image's in what the agent wrote.
    fn local(&self, target: &str) -> Option<String> {
        (self.directory).with_untracked(|directory| local::path(target, directory.as_deref()))
    }

    fn ask(&self, asked: Asked) {
        self.ask.run(asked);
    }

    /// Enter in the composer: send what it holds, or, waiting on an
    /// approval with nothing typed, approve.
    fn submit(&self) {
        let text = self.typed.get_untracked().trim().to_string();
        let attached = self.attached.get_untracked();
        if text.is_empty() && attached.is_empty() {
            if let ComposerMode::Approval { id } = self.composer.get_untracked() {
                self.ask(Asked::Approve(id));
            }
            return;
        }
        self.set_typed.set(String::new());
        self.set_attached.set(Vec::new());
        self.set_refused.set(None);
        self.ask(Asked::Send(text, attached));
    }

    /// Whether Enter and Escape answer an approval: one is waited on, and
    /// nothing is typed. (Followed where it is read.)
    fn answering(&self) -> bool {
        matches!(self.composer.get(), ComposerMode::Approval { .. })
            && self.typed.with(|typed| typed.trim().is_empty())
            && self.attached.with(Vec::is_empty)
    }

    /// Whether commands are offered over the composer. (Followed where it
    /// is read.)
    fn offering(&self) -> bool {
        self.offered.with(|offered| !offered.is_empty())
            || self.files.with(|files| !files.is_empty())
    }

    /// Moves the choice among the commands or the files offered, `chosen`
    /// being the one it is on.
    fn step(&self, chosen: Accessor<usize>, set_chosen: Setter<usize>, by: isize) {
        let count =
            (self.offered.with_untracked(Vec::len)).max(self.files.with_untracked(Vec::len));
        let at = chosen.get_untracked().min(count.saturating_sub(1));
        set_chosen.set(stepped(at, count, by));
    }

    /// Puts the command offered at `index` in the composer, for what it
    /// takes to be typed after it. (The list may have grown shorter since
    /// the choice was made: the last is taken then.)
    fn complete(&self, index: usize) {
        let file = self.files.with_untracked(|files| {
            let last = files.len().checked_sub(1)?;
            files.get(index.min(last)).cloned()
        });
        if let Some(path) = file {
            let typed = self.typed.get_untracked();
            self.set_typed.set(mention::completed(&typed, &path));
            self.attach(Attached::File(path));
            self.field.focus();
            return;
        }
        let picked = self.offered.with_untracked(|offered| {
            let last = offered.len().checked_sub(1)?;
            offered.get(index.min(last)).cloned()
        });
        if let Some(command) = picked {
            self.set_typed.set(slash::completed(&command));
            self.field.focus();
        }
    }

    /// Attaches `attached` to the prompt being written, once.
    fn attach(&self, attached: Attached) {
        let mut all = self.attached.get_untracked();
        if !all.contains(&attached) {
            all.push(attached);
            self.set_attached.set(all);
        }
    }

    /// Denies the pending approval when nothing is typed; whether it did.
    fn deny_pending(&self) -> bool {
        let ComposerMode::Approval { id } = self.composer.get_untracked() else {
            return false;
        };
        if !self.typed.get_untracked().trim().is_empty() {
            return false;
        }
        self.ask(Asked::Deny(id));
        true
    }
}

/// The session as the view is given it: it follows it. (Of this thread:
/// the units are shared, not sent.)
pub type Shown = Accessor<Option<Transcript>>;

/// The view of an agent session.
pub struct AgentView {
    /// The session as it is now: the view follows it.
    pub shown: Shown,
    /// Hears what the owner asks for.
    pub ask: Callback<Asked>,
    /// The session's files, once they were asked for ([`Asked::ListFiles`]).
    pub files: Accessor<Files>,
    /// Whether the agent takes images in a prompt.
    pub takes_images: Accessor<bool>,
    /// The directory the session works in, once it is known.
    pub directory: Accessor<Option<String>>,
    /// Draws the surface the call of an occurrence id showed.
    pub surface: Callback<String, El>,
    /// Whether the session is not started: its column says so, and offers
    /// a session of before in its place ([`Asked::OpenPast`]).
    pub unstarted: bool,
}

impl Component for AgentView {
    fn view(self) -> El {
        build(self)
    }
}

/// A task's line, told apart by what it says and the approval it carries:
/// a line whose approval comes or goes is built again.
#[derive(Clone, PartialEq)]
struct TaskLine(Task);

impl horizon_ui::Keyed for TaskLine {
    type Key = (String, Option<String>, Option<Stoppable>);

    fn key(&self) -> Self::Key {
        let approval = self.0.approval.as_ref().map(|approval| approval.id.clone());
        (chrome::task_line(&self.0), approval, self.0.stop.clone())
    }
}

/// A unit where it is in the conversation, told apart by its place: the
/// place keeps its element, and with it the height the list read off it,
/// while the unit there changes. (A turn in progress is a new allocation
/// on every update: told apart by that, it would be an element of unknown
/// height each time, which the list guesses at.)
#[derive(Clone)]
struct Placed {
    index: usize,
    unit: Rc<Unit>,
}

impl horizon_ui::Keyed for Placed {
    type Key = usize;

    fn key(&self) -> Self::Key {
        self.index
    }
}

/// (A unit kept from the last update is the allocation it was.)
impl PartialEq for Placed {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && Rc::ptr_eq(&self.unit, &other.unit)
    }
}

/// What is at a place, as far as its element is built of it: a message's
/// or a notice's whole, and only that a turn is there (its element
/// follows it).
#[derive(Clone, PartialEq)]
enum Shape {
    User(Message),
    Notice(Notice),
    Turn,
}

impl Shape {
    fn of(unit: &Unit) -> Self {
        match unit {
            Unit::User(message) => Self::User(message.clone()),
            Unit::Notice(notice) => Self::Notice(notice.clone()),
            Unit::Turn(_) => Self::Turn,
        }
    }
}

/// Builds the view, empty until `shown` is. Only the units near what is
/// in view are elements.
fn build(view: AgentView) -> El {
    let AgentView {
        shown,
        ask,
        files: listed,
        takes_images,
        directory,
        surface,
        unstarted,
    } = view;
    let state = Agent::new(shown, ask, listed, directory, surface);
    // The view is made before the field: Escape in the field comes out to
    // it again.
    let element = el("div").attr("tabindex", "0");
    let column = conversation(state, unstarted).child(footer(state));
    let composer = composer(state, listed, takes_images, element);
    root(element, column, composer, state)
}

/// Builds the conversation column: each unit where it is in the
/// conversation, as an element of the document near what is in view, and,
/// for a session not started, what starts one.
fn conversation(state: Agent, unstarted: bool) -> El {
    let opened = Opened::new();
    let units = move || {
        (state.units.get().into_iter().enumerate())
            .map(|(index, unit)| Placed { index, unit })
            .collect::<Vec<_>>()
    };
    let unit = move |placed: Accessor<Placed>| {
        // A turn is followed as it goes on; a message or a notice is built
        // again when it is another.
        let shape = move || placed.with(|placed| Shape::of(&placed.unit));
        let turn = move |was: Option<&Option<Turn>>| {
            placed.with(|placed| match placed.unit.as_ref() {
                Unit::Turn(turn) => Some(turn.clone()),
                // (Read once more as the place's unit becomes another,
                // before what follows it is let go of.)
                _ => was.cloned().flatten(),
            })
        };
        el("div").class(styles::UNIT).children(built(
            move || Some(shape()),
            move |shape| match shape {
                Shape::User(message) => {
                    let card =
                        el("div").class((styles::USER, components::CARD, components::CARD_SENT));
                    if message.attachments.is_empty() {
                        with_urls(card, &message.text)
                    } else {
                        // What it carries, over what it says.
                        let attachments = (el("div").class(styles::ATTACHMENTS))
                            .children(message.attachments.iter().map(|a| attachment(a, None)));
                        card.child(attachments)
                            .child(with_urls(el("div"), &message.text))
                    }
                }
                Shape::Notice(notice) => notice_line(&notice),
                Shape::Turn => {
                    let turn = memo(turn);
                    turn_card(
                        Accessor::from(move || turn.with(|turn| turn.clone().expect("a turn"))),
                        state,
                        opened,
                    )
                }
            },
        ))
    };
    windowed(state.column, units, unit, true, None);
    // A session not started says what starts one, and offers one of
    // before, until something is said in it.
    if unstarted {
        state.column.when(
            move || state.units.with(Vec::is_empty),
            move || {
                el("div")
                    .class(styles::UNSTARTED)
                    .child(el("div").text(chrome::NOT_STARTED))
                    .child(Button {
                        label: chrome::OPEN_PAST.into(),
                        on_press: Some(Callback::new(move |()| state.ask(Asked::OpenPast))),
                        ..Default::default()
                    })
            },
        );
    }
    state.column
}

/// Builds the footer of the column: how the session ended, and each task's
/// line, with what stops its background work and the approval it waits on.
fn footer(state: Agent) -> El {
    el("div")
        .class(styles::FOOTER)
        // How the session ended, built again as that changes.
        .children(
            Accessor::from(move || {
                (session_end(state.ended.get()).into_iter())
                    .map(|notice| notice.text.to_string())
                    .collect::<Vec<_>>()
            })
            .map_keyed(move |_| match session_end(state.ended.get_untracked()) {
                Some(notice) => notice_line(&notice),
                None => el("div"),
            }),
        )
        .children(
            Accessor::from(move || state.tasks.get().into_iter().map(TaskLine).collect())
                .map_keyed(move |line| {
                    let TaskLine(task) = &line.get();
                    let text = el("div").text(chrome::task_line(task));
                    // Background work that can be stopped, with what
                    // stops it beside it.
                    let first = match &task.stop {
                        Some(stoppable) => el("div")
                            .class(styles::LINE)
                            .child(text)
                            .child(stop_background(stoppable.clone(), state)),
                        None => text,
                    };
                    let line = el("div").class(styles::TASK).child(first);
                    // A child's approval, shown here and answered to the
                    // child.
                    if let Some(approval) = &task.approval {
                        line.child(approval_block(approval, state));
                    }
                    line
                }),
        )
}

/// Builds the view's root: the view itself, which takes the focus so that a
/// press on the conversation leaves the field and Ctrl+C copies what is
/// selected there; a character key or Enter goes back into the field, and
/// Escape in it comes out again.
fn root(element: El, column: El, composer: El, state: Agent) -> El {
    element
        .class(styles::AGENT)
        // (Escape denies an approval waited on with nothing typed, and is
        // said while it does.)
        .keys(move || {
            let deny = Key::when("esc", "deny", move || state.deny_pending());
            vec![
                Key::new("enter", "write", move || _ = state.field.focus()),
                match state.answering() {
                    true => deny,
                    false => deny.hidden(),
                },
            ]
        })
        // Any character key moves into the field, for the typing that
        // follows.
        .on("keydown", move |event| {
            let DomEventData::KeyDown(key) = &event.data else {
                return;
            };
            let chord = key.modifiers.ctrl() || key.modifiers.alt() || key.modifiers.meta();
            if event.target == element.0
                && !key.is_composing
                && !chord
                && matches!(key.key, Pressed::Character(_))
            {
                prevent_default();
                state.field.focus();
            }
        })
        .child(column)
        .child(composer)
}

/// A file or an image attached: a file by its name, an image by itself,
/// small; with what takes it away beside it, where `remove` does.
fn attachment(attached: &Attachment, remove: Option<Callback<()>>) -> El {
    let shown = match &attached.image {
        Some(url) => picture(url),
        None => (el("span").class(styles::ATTACHMENT)).child(el("span").text(&attached.name)),
    };
    match remove {
        Some(remove) => shown.child(
            el("span")
                .class(styles::REMOVE)
                .text("\u{2715}")
                // (A press here would take the focus from the field.)
                .on("mousedown", |_| prevent_default())
                // (Nor is it a press on the image, which would open it.)
                .on("click", move |_| {
                    horizon_ui::guest::stop_propagation();
                    remove.run(());
                }),
        ),
        None => shown,
    }
}

/// The notice a session that can no longer run ends its column with.
fn session_end(ended: Option<Ended>) -> Option<Notice> {
    let (tone, text) = match ended? {
        Ended::Terminated => (Tone::Muted, chrome::SESSION_ENDED),
        Ended::Unreachable => (Tone::Danger, chrome::RUNTIME_UNREACHABLE),
    };
    Some(Notice {
        tone,
        text: text.to_string(),
    })
}

/// A notice as a line of the column, in from its edge as a card's text is.
fn notice_line(notice: &Notice) -> El {
    notice_text(notice).class(styles::NOTICE)
}

fn notice_text(notice: &Notice) -> El {
    let tone = match notice.tone {
        Tone::Muted => NoticeTone::Muted,
        Tone::Warning => NoticeTone::Warning,
        Tone::Danger => NoticeTone::Danger,
    };
    NoticeView {
        tone,
        text: notice.text.as_str().into(),
    }
    .view()
}

/// A value at a version: one that changed is another, built again.
#[derive(Clone)]
struct Versioned<T>(u64, T);

impl<T> horizon_ui::Keyed for Versioned<T> {
    type Key = u64;

    fn key(&self) -> u64 {
        self.0
    }
}

impl<T> PartialEq for Versioned<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// What `view` builds of what `value` reads, built again as that changes,
/// and nothing while it is none: for [`El::children`].
fn built<T>(
    value: impl Fn() -> Option<T> + Send + Sync + 'static,
    view: impl Fn(T) -> El + 'static,
) -> Accessor<Vec<El>>
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    let versioned = memo(move |was: Option<&(u64, Option<T>)>| {
        let now = value();
        match was {
            Some((version, value)) if *value == now => (*version, now),
            Some((version, _)) => (version + 1, now),
            None => (0, now),
        }
    });
    Accessor::from(move || {
        versioned.with(|(version, value)| {
            (value.clone().into_iter())
                .map(|value| Versioned(*version, value))
                .collect::<Vec<_>>()
        })
    })
    .map_keyed(move |versioned| view(versioned.with_untracked(|versioned| versioned.1.clone())))
}

fn open_link() -> Callback<String> {
    Callback::new(|url: String| horizon_ui::guest::open_url(&url))
}

fn with_urls(into: El, text: &str) -> El {
    markdown::linkify_text(into, text, open_link())
}

/// An image drawn small, which a press opens over the workspace.
fn picture(url: &std::sync::Arc<str>) -> El {
    let opened = url.clone();
    el("span")
        .class(styles::THUMB)
        .child(el("img").attr("src", url.to_string()))
        .on("click", move |_| {
            let opened = opened.clone();
            horizon_ui::guest::modal(move |_| components::image_over(&opened));
        })
}

/// What stops background work from its line.
fn stop_background(stoppable: Stoppable, state: Agent) -> El {
    let class = match &stoppable {
        Stoppable::Terminal(_) => "stop-terminal",
        Stoppable::Subagent(_) => "stop-task",
    };
    Button {
        label: chrome::STOP.into(),
        on_press: Some(Callback::new(move |()| {
            stop_propagation();
            state.ask(Asked::StopBackground(stoppable.clone()));
        })),
        ..Default::default()
    }
    .class(class)
}
