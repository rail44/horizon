//! The folded frame's data types, defined on ACP-native data: messages are
//! keyed by their ACP `messageId`, tool calls by their ACP `toolCallId`, and
//! approvals by the pending `session/request_permission` they came from.

use std::time::Duration;

/// One tool call: its ACP `toolCallId`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ToolCallIdentity {
    pub occurrence_id: String,
}

/// How a tool call ended: its ACP status, and whether the human denied it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolOutcome {
    Succeeded,
    Failed,
    /// It failed after the human denied its approval.
    Denied,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
}

/// A `user_message`/`agent_message` and its chunks, folded by `messageId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub role: MessageRole,
    pub text: String,
    /// What a user's message carries besides its text, in its order: an
    /// agent's has none.
    pub attachments: Vec<Attachment>,
    /// The images an agent's message says, in its order: a user's has
    /// none.
    pub pictures: Vec<Picture>,
}

/// An image an agent's message says, among its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// How much of the message's text came before it, in bytes.
    pub after: usize,
    /// A URL an `img` draws it from (a `data:` URL of its bytes).
    pub url: std::sync::Arc<str>,
}

/// A file or an image a user's message carries (a `resource_link`, an
/// embedded resource or an image among its content).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// What it is shown by: a file's name, or what the block calls it.
    pub name: String,
    /// The image it is, as a URL an `img` draws (a `data:` URL of its
    /// bytes); none for a file.
    pub image: Option<std::sync::Arc<str>>,
}

impl Attachment {
    /// The image of `mime_type` called `name`: shown by the `data:` URL
    /// `url` makes of it where an `img` draws that format, and by the
    /// format's name where none does.
    pub fn image(
        name: impl Into<String>,
        mime_type: &str,
        url: impl FnOnce() -> std::sync::Arc<str>,
    ) -> Self {
        if matches!(
            mime_type,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            Self {
                name: name.into(),
                image: Some(url()),
            }
        } else {
            Self {
                name: mime_type.to_string(),
                image: None,
            }
        }
    }
}

/// A message between this session and another (`session_message`,
/// `session_message_chunk`), folded by `messageId`: a parent's to its
/// subagent, or a subagent's to its parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMessage {
    pub id: String,
    pub sender: Option<String>,
    pub recipient: Option<String>,
    /// Whether this session sent it: its sender is this session, or, when
    /// the session is not known, it names no sender.
    pub outgoing: bool,
    /// The title of the other session, as its last `subagent_update` gave
    /// it.
    pub peer_title: Option<String>,
    pub text: String,
}

impl SessionMessage {
    /// The other session: the recipient of one this session sent, else
    /// the sender.
    pub fn peer(&self) -> Option<&str> {
        match self.outgoing {
            true => self.recipient.as_deref(),
            false => self.sender.as_deref(),
        }
    }
}

/// An `agent_thought`/`agent_thought_chunk` stream, folded by `messageId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thought {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCallStatus {
    Pending,
    InProgress,
    /// Started, not running now, and waiting for something to resume it.
    Paused,
    Completed,
    Failed,
    Cancelled,
}

/// What kind of work a tool call does: its ACP `kind`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    #[default]
    Other,
}

/// What a tool call produced, as its ACP `content` carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolContent {
    /// Text the call gives a person to read.
    Text(String),
    /// A change of files: the paths it names, whether each was added, and
    /// its Git patch text when the agent gave one.
    Diff {
        changes: Vec<(String, bool)>,
        patch: Option<String>,
    },
    /// An image, as a URL an `img` draws.
    Image(std::sync::Arc<str>),
    /// A terminal or a session the call shows, as a line that names it.
    Reference { target: Reference, label: String },
}

/// What a tool call's content points at, for display only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    /// An agent-owned terminal, by its id.
    Terminal(String),
    /// Another session, such as a subagent, by its id.
    Session(String),
}

/// One `tool_call_update` series, upserted by occurrence id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub occurrence_id: String,
    /// The tool's name (`name`, or the `title` when there is no name).
    pub tool_id: String,
    /// What a person reads for the call (`title`, or the name when there
    /// is no title).
    pub title: String,
    pub kind: ToolKind,
    /// The files it works on (`locations`).
    pub locations: Vec<String>,
    pub content: Vec<ToolContent>,
    pub status: ToolCallStatus,
    pub input: serde_json::Value,
    pub output: Option<serde_json::Value>,
}

impl ToolCall {
    pub fn identity(&self) -> ToolCallIdentity {
        ToolCallIdentity {
            occurrence_id: self.occurrence_id.clone(),
        }
    }

    /// The terminal outcome its ACP status says; a denial is the frame's to
    /// tell (`transcript::build_tool_call_views`).
    pub fn outcome(&self) -> Option<ToolOutcome> {
        match self.status {
            ToolCallStatus::Pending | ToolCallStatus::InProgress | ToolCallStatus::Paused => None,
            ToolCallStatus::Completed => Some(ToolOutcome::Succeeded),
            ToolCallStatus::Failed => Some(ToolOutcome::Failed),
            ToolCallStatus::Cancelled => Some(ToolOutcome::Cancelled),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    Approved,
    Denied,
    Cancelled,
}

/// A `session/request_permission` received on the current attachment and,
/// once the shell has answered it, the answer given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    /// The tool call it asks for; for a command not named by a tool call,
    /// `command-<request id>`.
    pub identity: ToolCallIdentity,
    /// The request's `title`, with its `description` appended when present.
    pub reason: String,
    pub decision: Option<PermissionDecision>,
    /// The `task` child asking, when the approval is not the session's own.
    pub task_session_id: Option<String>,
    /// What the agent offers to answer with, in its order.
    pub options: Vec<PermissionChoice>,
    /// The command it asks to run, when it asks for one (a `command`
    /// subject).
    pub command: Option<AskedCommand>,
}

/// One of the answers a permission request offers (ACP's permission
/// option): its id, its name, which says what it covers, and its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionChoice {
    pub id: String,
    pub name: String,
    pub kind: PermissionChoiceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionChoiceKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    /// A kind this client does not know: chosen by its name alone.
    Other,
}

impl PermissionChoiceKind {
    pub fn allows(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }

    pub fn rejects(self) -> bool {
        matches!(self, Self::RejectOnce | Self::RejectAlways)
    }
}

/// A command a permission request asks to run, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskedCommand {
    pub command: String,
    pub cwd: String,
}

/// A subagent of the session with work under way (`subagent_update`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subagent {
    pub session_id: String,
    pub title: Option<String>,
    /// Its state is `requires_action`: it waits on the human.
    pub waiting: bool,
    /// Whether the client may stop it (`session/cancel` on its session).
    pub cancellable: bool,
    /// When this attachment first saw it, epoch milliseconds.
    pub seen_at_epoch_ms: u64,
}

/// Background work the session runs as a terminal (`terminal_update`):
/// a command that goes on outside its turns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundTerminal {
    pub terminal_id: String,
    pub command: Option<String>,
    /// Whether the client may stop it (`terminal/cancel`).
    pub cancellable: bool,
    /// When this attachment first heard of it, epoch milliseconds.
    pub seen_at_epoch_ms: u64,
}

/// A plan the agent keeps for the session (`plan_update`), by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub id: String,
    pub body: PlanBody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanBody {
    /// A list of entries, each with its state (`type: items`).
    Items(Vec<PlanItem>),
    /// A plan written as Markdown, and the file it is in, if any
    /// (`type: markdown`).
    Markdown {
        content: String,
        path: Option<String>,
    },
    /// A plan of a type this client does not know.
    Other,
}

impl PlanBody {
    /// Whether there is nothing in it to show.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Items(items) => items.is_empty(),
            Self::Markdown { content, .. } => content.trim().is_empty(),
            Self::Other => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanItem {
    pub content: String,
    pub status: PlanItemStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanItemStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
    /// A state this client does not know.
    Other,
}

/// How much of its context the session uses, and what it has cost, as the
/// agent last reported it (`usage_update`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// Tokens in the context now.
    pub used: Option<u64>,
    /// The context's size in tokens.
    pub size: Option<u64>,
    /// The session's cost so far, and its unit (`USD`, `credits`, ...).
    pub cost: Option<(f64, String)>,
}

/// A context compaction (`compaction_update`), where it first appeared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compaction {
    pub id: String,
    pub summary: String,
}

/// A `notice` short of an error, which is an [`AgentFrameItem::Error`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub warning: bool,
    pub text: String,
}

/// A turn's stop result, read from `state_update` idle's `stopReason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEndReason {
    Completed,
    Cancelled,
    Failed,
    /// `max_turn_requests`: the model was asked as many times as the work
    /// may.
    HaltedByIterationCap,
    /// `max_tokens`: the model's output reached its limit.
    MaxTokens,
    /// `refusal`: the agent refused to go on.
    Refusal,
    /// No stop reason, or one this client does not know: the work ended,
    /// and how is not known.
    Unrecognized,
}

/// The work a state reported as going on in the background
/// (`background`), when it reported it: what a turn that ended left
/// running.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Background {
    /// The terminals listed, by id.
    pub terminals: Vec<String>,
    /// The tool calls listed, by id.
    pub tool_calls: Vec<String>,
}

impl Background {
    /// Whether `call` goes on in the background: it is listed, or it
    /// shows a terminal that is.
    pub fn runs(&self, call: &ToolCall) -> bool {
        self.tool_calls.contains(&call.occurrence_id)
            || call.content.iter().any(|content| {
                matches!(content, ToolContent::Reference { target: Reference::Terminal(id), .. }
                    if self.terminals.contains(id))
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentFrameItem {
    Message(Message),
    Thought(Thought),
    ToolCall(Box<ToolCall>),
    Permission(Permission),
    Compaction(Compaction),
    SessionMessage(SessionMessage),
    Notice(Notice),
    Error(String),
    Exited(String),
    /// Folded from an idle `state_update` that followed work on this
    /// attachment, with the wall-clock time since the turn opened, and the
    /// background work the state reported, if it reported it.
    TurnEnded {
        reason: TurnEndReason,
        elapsed: Duration,
        background: Option<Background>,
    },
}

/// The ACP v2 `state_update` phases, plus the terminal phase an
/// `Exited` session event leaves behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionPhase {
    Running,
    RequiresAction,
    Idle,
    /// `unknown`: the agent cannot tell what the session does now.
    Unknown,
    /// A state this client does not know: busy, until a known one comes.
    Busy,
    Terminated,
}

/// The execution state the view labels, derived from the phase and the
/// tool calls in flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Running,
    ToolRunning,
    WaitingForApproval,
    Idle,
    Unknown,
    Busy,
    Terminated,
}

/// The session status shared with the board, combining the execution state
/// with the retained stop result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Starting,
    Running,
    ToolRunning,
    WaitingForInput,
    WaitingForApproval,
    /// What the session does is not known.
    Unknown,
    Cancelled,
    Paused,
    Completed,
    Failed,
    Terminated,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentFrame {
    pub phase: Option<SessionPhase>,
    pub items: Vec<AgentFrameItem>,
    /// The latest stop result, retained through idle and cleared when the
    /// session runs again.
    pub turn_end_reason: Option<TurnEndReason>,
    /// Moves whenever an item of a turn that has ended changes or
    /// disappears, or the fold starts over. Items before the last
    /// `TurnEnded` are otherwise settled, so a reader that keeps what it
    /// built from them (the pane's adapter) rebuilds only when this moves.
    pub settled_revision: u64,
}

/// The session's model, read from its config option of the `model`
/// category: the current entry's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSelection {
    pub model: String,
}

/// One entry of a select config option: the value id sent to choose it,
/// and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub name: String,
}

/// A group of a select config option's entries, by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceGroup {
    pub name: String,
    pub entries: Vec<Choice>,
}

/// What the session's config option of the `model` category offers: its
/// id, its entries in their groups in the option's order (an option
/// without groups is one group, named as the option is), and the current
/// entry's value id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelChoices {
    pub config_id: String,
    pub current: Option<String>,
    pub groups: Vec<ChoiceGroup>,
}

impl ModelChoices {
    /// The current entry, and the name of its group.
    pub fn current(&self) -> Option<(&str, &Choice)> {
        let current = self.current.as_deref()?;
        (self.groups.iter()).find_map(|group| {
            (group.entries.iter())
                .find(|entry| entry.value == current)
                .map(|entry| (group.name.as_str(), entry))
        })
    }
}

/// A command the agent says can be asked of it by a prompt that begins
/// with `/` and its name (ACP's available commands).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashCommand {
    /// Without the `/`.
    pub name: String,
    pub description: String,
}

/// One of the session's config options that is neither its model nor its
/// effort (its approval mode, an agent's own switch): what a list of them
/// shows and changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherOption {
    pub config_id: String,
    pub name: String,
    pub description: Option<String>,
    pub value: OptionValue,
}

/// What an [`OtherOption`] is set to, and what it can be set to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValue {
    /// One of its entries, every group's in order.
    Select {
        current: Choice,
        choices: Vec<Choice>,
    },
    Boolean(bool),
}

/// The session's reasoning effort, read from its config option of the
/// `thought_level` category: its id, the current entry, and the entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortSelection {
    pub config_id: String,
    pub current: Choice,
    pub choices: Vec<Choice>,
}
