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

use std::collections::HashSet;
use std::rc::Rc;

use horizon_ui::Accessor;
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::windowed::windowed;
use horizon_ui::{Callback, Component, El, el, prevent_default, stop_propagation};
use horizon_ui::{Setter, memo, signal};

use horizon_components::{
    self as components, Button, ButtonKind, ButtonSize, Chip, FLOATING, Field,
    Notice as NoticeView, NoticeTone, PickerList, PickerRow, Prompt, markdown, stepped,
};
use horizon_ui::keys::Key;
use keyboard_types::Key as Pressed;

use horizon_session_model::agent_display::{
    Approval, ApprovalKind, Call, CallBody, CallStatus, ComposerMode, DiffKind, Live, Notice,
    PlanMark, PlanView, PlanViewBody, Receipt, SlashCommand, Status, Stoppable, Task, Tone,
    Transcript, Turn, TurnPart, TurnState, Unit, UsageView,
};
use horizon_session_model::agent_display::{Attachment, Message, chrome, local, mention, slash};

const COMPOSER_MAX_ROWS: u32 = 8;

pub(crate) mod styles {
    horizon_ui::css_module! {"
    .agent { display: flex; flex-direction: column; height: 100%; min-width: 240px;
             outline: none; background: var(--background); color: var(--text);
             font-family: var(--font-family); font-size: var(--body-size);
             line-height: var(--body-line);
        .column { flex: 1; min-height: 0; overflow-y: scroll;
                  padding: var(--u24) var(--u8) var(--u32) var(--u8); }
        .unit { padding-bottom: var(--u8); }
        .user { margin-left: auto; width: fit-content; max-width: 80%;
                white-space: pre-wrap; }
        .user.muted { color: var(--text-muted); }
        .turn { display: flex; flex-direction: column; gap: var(--u4); }
        .notice { padding: 0 var(--u8); }
        .task { padding: 0 var(--u8); font-size: var(--meta-size);
                line-height: var(--meta-line); color: var(--text-muted); }
        .footer { display: flex; flex-direction: column; gap: var(--u8); }
        .unstarted { display: flex; flex-direction: column; align-items: center;
                     gap: var(--u12); padding: var(--u32) var(--u8);
                     color: var(--text-muted); }
        .plan { padding: 0 var(--u8) var(--u8) var(--u8); display: flex; flex-direction: column; gap: var(--u4);
                font-size: var(--meta-size); line-height: var(--meta-line); }
        .plan-line { display: flex; align-items: center; gap: var(--u8); cursor: pointer;
                     color: var(--text-muted); }
        .plan-items { display: flex; flex-direction: column; gap: var(--u2);
                      margin-left: var(--u8); padding-left: var(--u16);
                      border-left: var(--line) solid var(--border); }
        .plan-done { color: var(--text-muted); text-decoration: line-through; }
        .usage.full { color: var(--warning); }
        .line { display: flex; align-items: center; gap: var(--u8); }
        .spacer { flex: 1; min-width: 0; }
        .receipt { display: flex; flex-direction: column; gap: var(--u4); }
        .receipt-line { display: flex; align-items: center; gap: var(--u8); cursor: pointer;
                        font-size: var(--meta-size); line-height: var(--meta-line);
                        color: var(--text-muted); }
        .calls { display: flex; flex-direction: column; gap: var(--u4);
                 margin-left: var(--u8); padding-left: var(--u16);
                 border-left: var(--line) solid var(--border); }
        .call { display: flex; flex-direction: column; gap: var(--u4); }
        .call-row { display: flex; align-items: center; gap: var(--u8);
                    font-size: var(--meta-size); line-height: var(--meta-line); }
        .call-row.opens { cursor: pointer; }
        .dot-cell { flex: none; width: var(--u16); display: flex; align-items: center;
                    justify-content: center; }
        .dot { width: var(--u8); height: var(--u8); border-radius: var(--u4);
               background: var(--text-muted); }
        .dot.failed { background: var(--danger); }
        .dot.running { background: var(--accent); }
        .dot.denied { background: var(--warning); }
        .dot.unfinished { background: none; border: var(--line) solid var(--text-muted); }
        .target { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis;
                  white-space: nowrap; }
        .mono { font-size: var(--meta-size); line-height: var(--meta-line);
                min-height: var(--meta-line); white-space: pre; }
        .diff-line { display: flex; color: var(--text-muted); }
        .diff-line.added { background: var(--diff-added-surface);
                           color: var(--diff-added-text); }
        .diff-line.removed { background: var(--diff-removed-surface);
                             color: var(--diff-removed-text); }
        .mark { flex: none; width: var(--u16); }
        .output { overflow-x: scroll; color: var(--text-muted); }
        .more { font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
        .live { font-size: var(--meta-size); line-height: var(--meta-line); }
        .now { flex: 1; min-width: 0; display: flex; align-items: center; }
        .approval { flex: 1; min-width: 0; display: flex; flex-wrap: wrap; align-items: center;
                    gap: var(--u8); font-size: var(--meta-size); line-height: var(--meta-line); }
        .reason { flex: 1; min-width: 0; }
        .asked { flex-basis: 100%; display: flex; flex-direction: column; gap: var(--u2);
                 white-space: pre-wrap; overflow-wrap: anywhere; }
        .where { color: var(--text-muted); }
        .end { display: flex; justify-content: flex-end; align-items: baseline;
               gap: var(--u8); font-size: var(--meta-size); line-height: var(--meta-line);
               color: var(--text-muted); }
        .thinking { display: flex; font-size: var(--micro-size);
                    line-height: var(--micro-line); color: var(--text-muted); }
        .thinking .d { animation: thinking 1.2s linear infinite; }
        .thinking .d1 { animation-delay: -0.8s; }
        .thinking .d2 { animation-delay: -0.4s; }
        .composer { flex: none; position: relative; padding: 0 var(--u8) var(--u12) var(--u8); }
        .slash-commands { position: absolute; z-index: 60; left: var(--u8); right: var(--u8);
                          bottom: 100%; margin-bottom: var(--u4); display: flex;
                          flex-direction: column; max-height: calc(var(--u32) * 8); }
        .box { display: flex; flex-direction: column; gap: var(--u4);
               padding: var(--u8) var(--u16); border: var(--line) solid var(--border);
               border-radius: var(--radius); }
        .field { padding: 6px var(--u12); }
        .hints { display: flex; align-items: center; gap: var(--u4);
                 font-size: var(--micro-size); line-height: var(--micro-line);
                 color: var(--text-muted); }
        .model { cursor: pointer; }
        .attachments { display: flex; flex-wrap: wrap; align-items: flex-end; gap: var(--u4);
                       font-size: var(--meta-size); line-height: var(--meta-line); }
        .box > .attachments { padding: 0 var(--u12); }
        .user > .attachments { margin-bottom: var(--u4); }
        .attachment { display: flex; align-items: center; gap: var(--u4);
                      padding: 0 var(--u8); border: var(--line) solid var(--border);
                      border-radius: var(--radius); }
        .attachment .remove { color: var(--text-muted); cursor: pointer; }
        .thumb.inline, .attachment.inline { display: inline-flex; vertical-align: middle; }
        .opened { cursor: pointer; }
        .call-pictures { padding: var(--u4) 0 var(--u4) var(--u24); }
        .thumb { position: relative; display: flex; cursor: pointer; }
        .thumb img { height: calc(var(--u32) * 1.5); border-radius: var(--radius);
                     border: var(--line) solid var(--border); }
        .thumb .remove { position: absolute; top: var(--u2); right: var(--u2);
                         padding: 0 var(--u4); border-radius: var(--radius);
                         background: var(--background); color: var(--text-muted);
                         cursor: pointer; }
        .link-target { position: absolute; z-index: 50; left: var(--u8); bottom: 100%;
                       max-width: 90%; padding: 0 var(--u8); font-size: var(--micro-size);
                       line-height: var(--micro-line); color: var(--text-muted);
                       background: var(--background); border: var(--line) solid var(--border);
                       border-radius: var(--radius); overflow: hidden;
                       text-overflow: ellipsis; white-space: nowrap; }
        .refused { padding: 0 var(--u12); font-size: var(--meta-size);
                   line-height: var(--meta-line); color: var(--warning); }
        .usage { white-space: nowrap; }
    }
    @keyframes thinking { from { opacity: 1; } to { opacity: 0.25; } }
"}
}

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
    status: Accessor<Status>,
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
            status: memo(move |_| {
                shown.with(|shown| shown.as_ref().map_or(Status::Idle, |shown| shown.status))
            }),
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

/// What the column has opened: the receipts whose calls are shown, by
/// receipt key, and the call bodies shown, by receipt key and call index.
#[derive(Clone, Copy)]
struct Opened {
    receipts: Accessor<HashSet<usize>>,
    set_receipts: Setter<HashSet<usize>>,
    bodies: Accessor<HashSet<(usize, usize)>>,
    set_bodies: Setter<HashSet<(usize, usize)>>,
}

impl Opened {
    /// Nothing open.
    fn new() -> Self {
        let (receipts, set_receipts) = signal(HashSet::new());
        let (bodies, set_bodies) = signal(HashSet::new());
        Self {
            receipts,
            set_receipts,
            bodies,
            set_bodies,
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
        unstarted,
    } = view;
    let state = Agent::new(shown, ask, listed, directory);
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
                (session_end(state.status.get()).into_iter())
                    .map(|notice| notice.text.to_string())
                    .collect::<Vec<_>>()
            })
            .map_keyed(move |_| match session_end(state.status.get_untracked()) {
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

/// Builds the composer: the field the prompt is written in, with its keys
/// and the images pasted into it, the plan last changed and where the link
/// under the pointer goes above it, what is attached, what was refused, the
/// hints, and the commands and files offered over it.
fn composer(state: Agent, listed: Accessor<Files>, takes_images: Accessor<bool>, root: El) -> El {
    let (chosen, set_chosen) = signal(0usize);
    let (plan_open, set_plan_open) = signal(false);
    // The field is as tall as its lines, up to a bound; the lines are the
    // editor's own, so a wrapped line counts.
    let lines = state.field.lines();
    state
        .field
        .attr("rows", "1")
        .attr("style", move || {
            let rows = lines.get().unwrap_or(1).clamp(1, COMPOSER_MAX_ROWS);
            format!("height: calc(var(--body-line) * {rows})")
        })
        // Waiting on an approval with nothing typed, Enter approves it and
        // Escape denies it; otherwise Enter sends what is typed and Escape
        // leaves the field for the view. The bar says which. While the
        // agent's commands are offered, the keys are theirs: the arrows
        // choose one, Enter or Tab puts it in the field, and Escape puts
        // them away.
        .keys(move || {
            if state.offering() {
                let complete = move || state.complete(chosen.get_untracked());
                return vec![
                    Key::group("↑/↓", "choose")
                        .bind("down", move || state.step(chosen, set_chosen, 1))
                        .bind("up", move || state.step(chosen, set_chosen, -1)),
                    Key::group("enter/tab", "complete")
                        .bind("enter", complete)
                        .bind("tab", complete),
                    Key::new("esc", "close", move || state.set_dismissed.set(true)),
                ];
            }
            let answering = state.answering();
            vec![
                // (Shift+Enter is a line.)
                Key::new(
                    "enter",
                    if answering { "approve" } else { "send" },
                    move || state.submit(),
                ),
                Key::new("esc", if answering { "deny" } else { "leave" }, move || {
                    if !state.deny_pending() {
                        root.focus();
                    }
                }),
            ]
        });

    let composer = el("div").class(styles::COMPOSER);
    // The plan the agent changed last, kept above the composer.
    composer.children(built(
        move || state.plan.get(),
        move |plan| plan_block(plan, plan_open, set_plan_open),
    ));
    // Where the link under the pointer goes, said over the composer's left
    // end while its text does not say it.
    let composer = composer.children(built(
        move || state.link_target.get(),
        |target| el("div").class(styles::LINK_TARGET).text(target),
    ));
    // An image pasted is attached, where the agent takes one; where it
    // takes none, or the image is too large, that is said until something
    // is typed.
    state.field.on_paste_image(move |pasted| {
        if takes_images.get_untracked() {
            match Attached::pasted(pasted) {
                Some(image) => state.attach(image),
                None => state.set_refused.set(Some(chrome::IMAGE_TOO_LARGE)),
            }
        } else {
            state.set_refused.set(Some(chrome::NO_IMAGES));
        }
    });
    let composer = composer.child(
        el("div")
            .class(styles::BOX)
            .children(built(
                move || Some(state.attached.get()).filter(|attached| !attached.is_empty()),
                move |attached| {
                    let chips = attached.into_iter().enumerate().map(|(index, attached)| {
                        let remove = Callback::new(move |()| {
                            let mut all = state.attached.get_untracked();
                            if index < all.len() {
                                all.remove(index);
                                state.set_attached.set(all);
                            }
                            state.field.focus();
                        });
                        attachment(&attached.shown(), Some(remove))
                    });
                    el("div")
                        .class(styles::ATTACHMENTS)
                        .children(chips.collect::<Vec<_>>())
                },
            ))
            .children(built(
                move || state.refused.get(),
                |refused| el("div").class(styles::REFUSED).text(refused),
            ))
            .child(el("div").class(styles::FIELD).child(Field {
                input: state.field,
                prompt: Some(Prompt {
                    text: Accessor::from(move || placeholder(state.status.get()).to_string()),
                    shown: Accessor::from(move || state.typed.get().is_empty()),
                }),
                value: Some(state.typed),
                on_input: Some(Callback::new(move |typed: String| {
                    // The files are listed again each time an `@` begins a
                    // path.
                    let began = mention::typed_path(&typed).is_some()
                        && (state.typed).with_untracked(|was| mention::typed_path(was).is_none());
                    if began {
                        state.ask(Asked::ListFiles);
                    }
                    state.set_refused.set(None);
                    state.set_typed.set(typed);
                    state.set_dismissed.set(false);
                    set_chosen.set(0);
                })),
            }))
            .child(
                el("div")
                    .class(styles::HINTS)
                    .child(
                        el("span")
                            .class(("chip", styles::MODEL))
                            .text(move || state.model.get())
                            .on("click", move |_| state.ask(Asked::SwitchModel)),
                    )
                    .child(el("span").class(styles::SPACER))
                    .children(built(
                        move || state.usage.get(),
                        |usage| {
                            el("span")
                                .class((styles::USAGE, usage.warning.then_some(styles::FULL)))
                                .text(format!("{} ·", usage.text))
                        },
                    ))
                    .child(el("span").class("chip").text("Enter"))
                    .child(el("span").text(chrome::SEND_HINT)),
            ),
    );
    let composer = composer.when(
        move || state.offered.with(|offered| !offered.is_empty()),
        move || commands_offered(state, chosen),
    );
    // The files after an `@`, or what there is to say of them while none
    // is offered.
    let naming = move || {
        !state.dismissed.get()
            && state
                .typed
                .with(|typed| mention::typed_path(typed).is_some())
    };
    composer.when(naming, move || files_offered(state, listed, chosen))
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

/// The agent's commands offered over the composer, floating above it.
fn commands_offered(state: Agent, chosen: Accessor<usize>) -> El {
    let rows = Accessor::from(move || {
        state.offered.with(|offered| {
            (offered.iter())
                .map(|command| PickerRow {
                    value: (),
                    name: format!("/{}", command.name),
                    about: command.description.clone(),
                    danger: false,
                    disabled: false,
                })
                .collect::<Vec<_>>()
        })
    });
    el("div")
        .class((FLOATING, styles::SLASH_COMMANDS))
        // A press here would take the focus from the field.
        .on("mousedown", |_| prevent_default())
        .child(PickerList {
            rows,
            chosen,
            on_pick: Callback::new(move |index| state.complete(index)),
            nothing: None,
        })
}

/// The session's files offered over the composer, as the agent's commands
/// are: each by its whole path.
fn files_offered(state: Agent, listed: Accessor<Files>, chosen: Accessor<usize>) -> El {
    let rows = Accessor::from(move || {
        state.files.with(|files| {
            (files.iter())
                .map(|path| PickerRow {
                    value: (),
                    name: path.clone(),
                    about: String::new(),
                    danger: false,
                    disabled: false,
                })
                .collect::<Vec<_>>()
        })
    });
    let nothing = Accessor::from(move || {
        listed.with(|listed| match (&listed.refused, listed.listing) {
            (Some(why), _) => why.clone(),
            (None, true) => chrome::LISTING_FILES.to_string(),
            (None, false) => chrome::NO_FILES.to_string(),
        })
    });
    el("div")
        .class((FLOATING, styles::SLASH_COMMANDS))
        .on("mousedown", |_| prevent_default())
        .child(PickerList {
            rows,
            chosen,
            on_pick: Callback::new(move |index| state.complete(index)),
            nothing: Some(nothing),
        })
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

fn placeholder(status: Status) -> &'static str {
    match status {
        Status::Terminated => chrome::PLACEHOLDER_ENDED,
        Status::Unreachable => chrome::PLACEHOLDER_UNREACHABLE,
        _ => chrome::PLACEHOLDER,
    }
}

/// The notice a session that can no longer run ends its column with.
fn session_end(status: Status) -> Option<Notice> {
    let (tone, text) = match status {
        Status::Terminated => (Tone::Muted, chrome::SESSION_ENDED),
        Status::Unreachable => (Tone::Danger, chrome::RUNTIME_UNREACHABLE),
        _ => return None,
    };
    Some(Notice {
        tone,
        text: text.to_string(),
    })
}

fn notice_line(notice: &Notice) -> El {
    let tone = match notice.tone {
        Tone::Muted => NoticeTone::Muted,
        Tone::Warning => NoticeTone::Warning,
        Tone::Danger => NoticeTone::Danger,
    };
    NoticeView {
        tone,
        text: notice.text.as_str().into(),
    }
    .class(styles::NOTICE)
}

fn stop_button(state: Agent) -> El {
    Button {
        label: chrome::STOP.into(),
        size: ButtonSize::Small,
        on_press: Some(Callback::new(move |()| {
            stop_propagation();
            state.ask(Asked::Stop);
        })),
        ..Default::default()
    }
    .view()
}

fn thinking() -> El {
    // (The first dot has no delay of its own.)
    el("div")
        .class(styles::THINKING)
        .text(chrome::THINKING)
        .children(
            [None, Some(styles::D1), Some(styles::D2)]
                .map(|dot| el("span").class((styles::D, dot)).text("・")),
        )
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

/// A part of a turn where it is in the turn: the place keeps its element
/// while what it holds changes.
#[derive(Clone, PartialEq)]
struct Part(usize, TurnPart);

impl horizon_ui::Keyed for Part {
    type Key = (usize, bool);

    fn key(&self) -> Self::Key {
        (self.0, matches!(self.1, TurnPart::Text(_)))
    }
}

fn open_link() -> Callback<String> {
    Callback::new(|url: String| horizon_ui::guest::open_url(&url))
}

fn with_urls(into: El, text: &str) -> El {
    markdown::linkify_text(into, text, open_link())
}

/// Images in a row, each drawn small and opened over the workspace by a
/// press.
fn pictures(images: &[std::sync::Arc<str>]) -> El {
    el("div")
        .class(styles::ATTACHMENTS)
        .children(images.iter().map(picture))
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

/// What an image the agent's Markdown names is drawn as, by its target.
/// One held in the target itself is drawn small, and so is one in a file
/// under the session's directory; a file elsewhere is not read until it
/// is opened (ACP: no `file:` URI outside the session's roots is read
/// without the person's action), so it is a chip of its name. A press
/// opens each. None for what is no image here: one on the web, which is
/// not fetched, is drawn as a link is.
fn said_image(target: &str, state: Agent) -> Option<El> {
    if target.starts_with("data:") {
        let (kind, _) = target.split_once(';')?;
        let url = Attachment::image("", kind.strip_prefix("data:")?, || target.into()).image?;
        return Some(picture(&url).class(styles::INLINE));
    }
    let path = state.local(target).filter(|path| local::is_image(path))?;
    let under = (state.directory).with_untracked(|directory| {
        directory
            .as_deref()
            .is_some_and(|d| local::within(&path, d))
    });
    let shown = match under {
        true => el("span")
            .class(styles::THUMB)
            .child(el("img").attr("src", local::url(&path))),
        false => {
            let name = path.rsplit('/').next().unwrap_or(&path);
            (el("span").class(styles::ATTACHMENT)).child(el("span").text(name))
        }
    };
    Some(
        shown
            .class((styles::INLINE, styles::OPENED))
            .on("click", move |_| horizon_ui::guest::open_file(&path)),
    )
}

/// One whole turn, following it as it goes on: its text and its receipt
/// lines in order; while it runs, the line that says what it does now,
/// with `Stop`; once it has ended, how, and how long it took, at the right.
fn turn_card(turn: Accessor<Turn>, state: Agent, opened: Opened) -> El {
    let parts = move || {
        turn.with(|turn| {
            (turn.parts.iter().cloned().enumerate())
                .map(|(index, part)| Part(index, part))
                .collect::<Vec<_>>()
        })
    };
    el("div")
        .class((styles::TURN, components::CARD))
        .children(Accessor::from(parts).map_keyed(move |part| {
            let part = move || part.with(|Part(_, part)| part.clone());
            match part() {
                TurnPart::Text(_) => el("div").class("text").children(built(
                    move || match part() {
                        TurnPart::Text(text) => Some(text),
                        _ => None,
                    },
                    move |text| {
                        markdown::render_with_bare_urls(
                            &text,
                            markdown::Headings::Scaled,
                            markdown::Links {
                                open: Callback::new(move |target: String| {
                                    match state.local(&target) {
                                        Some(path) => horizon_ui::guest::open_file(&path),
                                        None => horizon_ui::guest::open_url(&target),
                                    }
                                }),
                                target: Callback::new(move |target| {
                                    state.set_link_target.set(target);
                                }),
                                also: Callback::new(move |target: String| {
                                    state.local(&target).is_some()
                                }),
                                image: Callback::new(move |target: String| {
                                    said_image(&target, state)
                                }),
                            },
                        )
                    },
                )),
                TurnPart::Images(_) => el("div").children(built(
                    move || match part() {
                        TurnPart::Images(images) => Some(images),
                        _ => None,
                    },
                    |images| pictures(&images),
                )),
                TurnPart::Receipt(_) => el("div").children(built(
                    move || match part() {
                        TurnPart::Receipt(receipt) => Some(receipt),
                        _ => None,
                    },
                    move |receipt| receipt_block(receipt, opened),
                )),
            }
        }))
        .children(built(
            move || turn.with(|turn| turn.live.is_some().then_some(())),
            move |()| live_line(turn, state),
        ))
        .children(built(move || turn.with(turn_end), turn_end_line))
}

/// The line of a turn in progress: what it does now, and `Stop` at the
/// right. It is there from the turn's start to its end, in one place; only
/// what is in it changes.
fn live_line(turn: Accessor<Turn>, state: Agent) -> El {
    let live = move || turn.with(|turn| turn.live.clone());
    el("div")
        .class((styles::LINE, styles::LIVE))
        .child(Chip {
            tone: components::Tone::Accent.into(),
            text: (move || match live() {
                Some(Live::Approving(_)) => chrome::APPROVAL_NEEDED.to_string(),
                Some(Live::Unknown) => chrome::UNKNOWN.to_string(),
                Some(Live::Busy) => chrome::BUSY.to_string(),
                _ => chrome::RUNNING.to_string(),
            })
            .into(),
        })
        .child(
            el("div")
                .class(styles::NOW)
                .children(built(live, move |live| match live {
                    Live::Thinking => thinking(),
                    Live::Calling(title) => el("span").class(styles::TARGET).text(title),
                    Live::Approving(approval) => approval_answer(&approval, state),
                    Live::Working | Live::Unknown | Live::Busy => el("span"),
                })),
        )
        .child(stop_button(state))
}

/// How a turn that has ended ended, and how long it took: none for one in
/// progress, or one done with no time.
type Ended = (Option<TurnState>, Option<String>);

fn turn_end(turn: &Turn) -> Option<Ended> {
    let label = (!matches!(turn.state, TurnState::Done | TurnState::Running)).then_some(turn.state);
    let elapsed = (turn.elapsed.clone()).filter(|_| turn.state == TurnState::Done);
    (label.is_some() || elapsed.is_some()).then_some((label, elapsed))
}

fn turn_end_line((label, elapsed): Ended) -> El {
    let end = el("div").class(styles::END);
    let label = label.map(|state| match state {
        TurnState::Failed => (components::Tone::Danger, chrome::FAILED),
        TurnState::TokenLimit => (components::Tone::Warning, chrome::TOKEN_LIMIT),
        TurnState::RequestLimit => (components::Tone::Warning, chrome::REQUEST_LIMIT),
        TurnState::Refused => (components::Tone::Muted, chrome::REFUSED),
        _ => (components::Tone::Muted, chrome::STOPPED),
    });
    if let Some((tone, label)) = label {
        end.child(Chip {
            tone: tone.into(),
            text: label.into(),
        });
    }
    if let Some(elapsed) = elapsed {
        end.child(el("span").text(elapsed));
    }
    end
}

/// A plan: a line that says where it is, and, once a click has opened it,
/// its entries, each with a dot as a call's (done, under way, waiting), or
/// its Markdown.
fn plan_block(plan: PlanView, plan_open: Accessor<bool>, set_plan_open: Setter<bool>) -> El {
    let line = el("div")
        .class(styles::PLAN_LINE)
        .on("click", move |_| {
            set_plan_open.update(|open| *open = !*open)
        })
        .child(el("span").class(styles::TARGET).text(&plan.summary));
    if let Some(left) = &plan.left {
        line.child(el("span").text(left));
    }
    let body = plan.body.clone();
    el("div")
        .class(styles::PLAN)
        .child(line)
        .when(move || plan_open.get(), move || plan_body(&body))
}

fn plan_body(body: &PlanViewBody) -> El {
    match body {
        PlanViewBody::Items(items) => {
            el("div")
                .class(styles::PLAN_ITEMS)
                .children((items.iter()).map(|(text, mark)| {
                    let (dot, done) = match mark {
                        PlanMark::Completed => (None, true),
                        PlanMark::Cancelled => (None, true),
                        PlanMark::InProgress => (Some(styles::RUNNING), false),
                        PlanMark::Pending => (Some(styles::UNFINISHED), false),
                    };
                    el("div")
                        .class(styles::CALL_ROW)
                        .child(
                            el("span")
                                .class(styles::DOT_CELL)
                                .child(el("span").class((styles::DOT, dot))),
                        )
                        .child(
                            el("span")
                                .class((styles::TARGET, done.then_some(styles::PLAN_DONE)))
                                .text(text),
                        )
                }))
        }
        PlanViewBody::Markdown(text) => {
            el("div")
                .class(styles::PLAN_ITEMS)
                .child(horizon_components::markdown::render(
                    text,
                    horizon_components::markdown::Headings::Scaled,
                    None,
                ))
        }
    }
}

/// A receipt's line and, once a click has opened it, its calls.
fn receipt_block(receipt: Receipt, opened: Opened) -> El {
    let key = receipt.key;
    let failed = (receipt.calls.iter())
        .filter(|call| call.status == CallStatus::Failed)
        .count();
    let line = el("div")
        .class(styles::RECEIPT_LINE)
        .on("click", move |_| {
            opened.set_receipts.update(|expanded| {
                if !expanded.remove(&key) {
                    expanded.insert(key);
                }
            });
        })
        .child(el("span").text(&receipt.summary));
    if failed > 0 {
        line.child(Chip {
            tone: components::Tone::Danger.into(),
            text: chrome::failed_calls(failed).into(),
        });
    }
    el("div").class(styles::RECEIPT).child(line).when(
        move || opened.receipts.get().contains(&key),
        move || {
            el("div").class(styles::CALLS).children(
                (receipt.calls.iter().enumerate())
                    .map(|(index, call)| call_row(key, index, call, opened)),
            )
        },
    )
}

fn call_row(receipt: usize, index: usize, call: &Call, opened: Opened) -> El {
    let row = el("div")
        .class((
            styles::CALL_ROW,
            (call.body.is_some() || !call.images.is_empty()).then_some(styles::OPENS),
        ))
        .child(el("span").class(styles::DOT_CELL).child(el("span").class((
            styles::DOT,
            match call.status {
                CallStatus::Done | CallStatus::Cancelled => None,
                CallStatus::Failed => Some(styles::FAILED),
                CallStatus::Running => Some(styles::RUNNING),
                CallStatus::Denied => Some(styles::DENIED),
                CallStatus::Paused | CallStatus::Unfinished => Some(styles::UNFINISHED),
            },
        ))))
        .child(el("span").class(styles::TARGET).text(&call.title));
    if call.status == CallStatus::Paused {
        row.child(Chip {
            tone: components::Tone::Muted.into(),
            text: chrome::PAUSED.into(),
        });
    }
    let block = el("div").class(styles::CALL).child(row);
    let (body, images) = (call.body.clone(), call.images.clone());
    if body.is_some() || !images.is_empty() {
        row.on("click", move |_| {
            opened.set_bodies.update(|open| {
                if !open.remove(&(receipt, index)) {
                    open.insert((receipt, index));
                }
            });
        });
        block.when(
            move || opened.bodies.get().contains(&(receipt, index)),
            move || {
                let produced = el("div");
                if let Some(body) = &body {
                    produced.child(call_body(body));
                }
                if !images.is_empty() {
                    produced.child(pictures(&images).class(styles::CALL_PICTURES));
                }
                produced
            },
        );
    }
    block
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

/// A pending approval, on one line: for a background task's line.
fn approval_block(approval: &Approval, state: Agent) -> El {
    el("div")
        .class(styles::LINE)
        .child(Chip {
            tone: components::Tone::Accent.into(),
            text: chrome::APPROVAL_NEEDED.into(),
        })
        .child(approval_answer(approval, state))
}

/// What an approval asks, and what answers it: why it is asked, the
/// command it would run, in full, and where, and a button for each answer
/// the agent offers, by its name, the first that allows the primary one.
/// (Its keys, Enter and Esc, are said by the bar at the bottom: Enter with
/// nothing typed is still an approval, and a reason typed a denial.)
fn approval_answer(approval: &Approval, state: Agent) -> El {
    let answer = el("div")
        .class(styles::APPROVAL)
        .child(el("span").class(styles::REASON).text(&approval.reason));
    if let Some((command, cwd)) = &approval.command {
        answer.child(
            el("div")
                .class(styles::ASKED)
                .child(el("code").text(command))
                .child(
                    el("span")
                        .class(styles::WHERE)
                        .text(chrome::in_directory(cwd)),
                ),
        );
    }
    let primary = (approval.options.iter()).position(|option| option.kind == ApprovalKind::Allow);
    for (index, option) in approval.options.iter().enumerate() {
        let (id, chosen) = (approval.id.clone(), option.id.clone());
        answer.child(
            Button {
                label: option.name.clone().into(),
                kind: match Some(index) == primary {
                    true => ButtonKind::Primary,
                    false => ButtonKind::default(),
                },
                on_press: Some(Callback::new(move |()| {
                    stop_propagation();
                    state.ask(Asked::Choose(id.clone(), chosen.clone()));
                })),
                ..Default::default()
            }
            .class(match option.kind {
                ApprovalKind::Allow => "approve",
                ApprovalKind::Reject => "deny",
                ApprovalKind::Other => "answer",
            }),
        );
    }
    answer
}

fn call_body(body: &CallBody) -> El {
    match body {
        CallBody::Diff(lines) => {
            let diff = el("div").class("diff");
            for line in lines {
                let (kind, mark) = match line.kind {
                    DiffKind::Added => (Some(styles::ADDED), "+"),
                    DiffKind::Removed => (Some(styles::REMOVED), "−"),
                    DiffKind::Context => (None, ""),
                };
                diff.child(
                    el("div")
                        .class((styles::DIFF_LINE, kind))
                        .child(el("span").class((styles::MONO, styles::MARK)).text(mark))
                        .child(with_urls(el("span").class(styles::MONO), &line.text)),
                );
            }
            diff
        }
        CallBody::Output { lines, omitted } => {
            let output = el("div").class(styles::OUTPUT).children(
                lines
                    .iter()
                    .map(|line| with_urls(el("div").class(styles::MONO), line)),
            );
            let block = el("div").child(output);
            if *omitted > 0 {
                block.child(
                    el("div")
                        .class(styles::MORE)
                        .text(chrome::more_lines(*omitted)),
                );
            }
            block
        }
        CallBody::Text(text) => with_urls(
            NoticeView {
                tone: NoticeTone::Muted,
                text: "".into(),
            }
            .class(styles::NOTICE),
            text,
        ),
    }
}
