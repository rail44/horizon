//! The display model the agent pane draws: plain data, already worded.
//! The adapter from a live session (`agent_view::adapter`) does the
//! wording; the view only lays it out.

pub mod chrome;
pub mod local;
pub mod mention;
pub mod past;
pub mod slash;

use std::rc::Rc;

pub use crate::agent_model::{Attachment, SlashCommand};

/// One agent session, as the pane shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub model: String,
    pub ended: Option<Ended>,
    /// Shared, not owned: a unit of a turn that has ended is the same
    /// allocation across every transcript adapted from the same session,
    /// so handing the view a new transcript costs the units it re-worded,
    /// and the view tells an unchanged unit by its pointer.
    pub units: Vec<Rc<Unit>>,
    pub tasks: Vec<Task>,
    pub composer: ComposerMode,
    /// The commands the agent offers, for the composer to complete.
    pub commands: Vec<SlashCommand>,
    /// The plan the agent changed last, when it has one with something in
    /// it.
    pub plan: Option<PlanView>,
    /// How much of its context the session uses, and its cost.
    pub usage: Option<UsageView>,
}

/// A plan as the footer shows it: a line, and what opens under it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanView {
    /// What the line says: the entry under way, or how far the plan is.
    pub summary: String,
    /// What is left, beside the line (`3 left`).
    pub left: Option<String>,
    pub body: PlanViewBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlanViewBody {
    Items(Vec<(String, PlanMark)>),
    /// Markdown.
    Markdown(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanMark {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

/// The session's context and cost, as the composer's line says them.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageView {
    pub text: String,
    /// The context is nearly full.
    pub warning: bool,
}

/// One unit of the conversation, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Unit {
    User(Message),
    Turn(Turn),
    Notice(Notice),
}

/// Something sent into the session. Plain text, not markdown.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub text: String,
    /// The files and images it carries, in its order.
    pub attachments: Vec<Attachment>,
}

/// One agent turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub state: TurnState,
    pub parts: Vec<TurnPart>,
    pub elapsed: Option<String>,
    /// What the turn does now, while it runs: none once it has ended.
    pub live: Option<Live>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnState {
    Running,
    Done,
    Stopped,
    Failed,
    /// It reached the model's output limit (`max_tokens`).
    TokenLimit,
    /// It reached the number of requests the work may make
    /// (`max_turn_requests`).
    RequestLimit,
    /// The agent refused to go on (`refusal`).
    Refused,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TurnPart {
    /// Markdown.
    Text(String),
    /// Images the agent said, each as a URL an `img` draws.
    Images(Vec<std::sync::Arc<str>>),
    Receipt(Receipt),
    /// A surface the agent showed (`horizon_a2ui`), by the occurrence id
    /// of the call that did.
    Surface(String),
    /// A line from the system, where it came in the turn.
    Notice(Notice),
}

/// What a turn in progress does now: one of these at a time.
#[derive(Clone, Debug, PartialEq)]
pub enum Live {
    /// Nothing said yet, or a thought streaming.
    Thinking,
    /// A call in flight, by its title.
    Calling(String),
    /// A call waiting on the human's answer.
    Approving(Approval),
    /// Saying what it has to say, or between one thing and the next.
    Working,
    /// The agent cannot tell what the session does now (`unknown`).
    Unknown,
    /// In a state this client does not know.
    Busy,
}

/// A run of tool calls between two pieces of text, summarized on one line.
#[derive(Clone, Debug, PartialEq)]
pub struct Receipt {
    /// Unique within the transcript; the view keys its expansion on it.
    pub key: usize,
    pub summary: String,
    pub calls: Vec<Call>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// What a person reads for the call, as the agent titles it.
    pub title: String,
    pub status: CallStatus,
    pub body: Option<CallBody>,
    /// The images the call produced, each as a URL an `img` draws.
    pub images: Vec<std::sync::Arc<str>>,
    pub approval: Option<Approval>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallStatus {
    Running,
    /// Started, and waiting for something to resume it.
    Paused,
    /// Its turn ended without a final status for it, and it was not
    /// shown abandoned: it may still go on.
    Unfinished,
    Done,
    Failed,
    Denied,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CallBody {
    Diff(Vec<DiffLine>),
    Output { lines: Vec<String>, omitted: usize },
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffKind {
    Context,
    Added,
    Removed,
}

/// A permission request pending: on a call, or for a command.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Approval {
    pub id: String,
    pub reason: String,
    /// The command it asks to run, in full, and where.
    pub command: Option<(String, String)>,
    /// The answers the agent offers, by their names, in its order.
    pub options: Vec<ApprovalOption>,
}

/// One answer an approval offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalOption {
    pub id: String,
    pub name: String,
    pub kind: ApprovalKind,
}

/// What an answer does, as far as this client knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalKind {
    Allow,
    Reject,
    /// An answer of a kind this client does not know.
    Other,
}

/// A line from the system rather than from either speaker.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub tone: Tone,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    Muted,
    Warning,
    Danger,
}

/// How a session ended, when it can no longer run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ended {
    /// The session was terminated.
    Terminated,
    /// The runtime is unreachable.
    Unreachable,
}

/// A background task the session started.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub description: String,
    pub elapsed: String,
    pub activity: String,
    /// What the task asks the human to approve, shown under its line.
    pub approval: Option<Approval>,
    /// What the human can stop it by, when it can be stopped.
    pub stop: Option<Stoppable>,
}

/// Background work the human can stop, by what stops it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Stoppable {
    /// A terminal, by its id (`terminal/cancel`).
    Terminal(String),
    /// A subagent, by its session's id (`session/cancel` on it).
    Subagent(String),
}

/// What Enter and Escape in an empty composer mean.
#[derive(Clone, Debug, PartialEq)]
pub enum ComposerMode {
    Idle,
    Running,
    Approval { id: String },
}
