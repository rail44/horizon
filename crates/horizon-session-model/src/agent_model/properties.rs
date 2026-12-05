//! The fold's contract over generated streams of what an attachment
//! receives. Each fact is written once, in [`Expected::step`]; the
//! properties compare the fold with it after every step. The streams are
//! the adapter's too (`agent_view::adapter`'s tests).

use agent_client_protocol_schema::MaybeUndefined;
use agent_client_protocol_schema::v2;
use ephyra::{Arbitrary, Gen, gens};

use super::*;

/// Letters, at least `least` of them: the text a step carries.
fn word(least: usize) -> impl Gen<Value = String> {
    gens::string_len(gens::pick_from(vec!['a', 'b', 'c']), least..=3)
}

/// Who a message or a thought is from.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Said {
    User,
    Agent,
    Thought,
}

/// What an update does to a text it names: leave it, empty it, or set it.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Patch {
    Keep,
    Clear,
    Set {
        #[ephyra(gen = word(0))]
        text: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Stop {
    EndTurn,
    Cancelled,
    MaxTurns,
    MaxTokens,
    Refusal,
    Error,
    /// A reason of an agent's own (`_custom`): one this client does not
    /// know.
    Custom,
}

/// A tool call's status as the agent reports it.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Status {
    Pending,
    InProgress,
    Paused,
    Completed,
    Failed,
    Cancelled,
    /// `"status": null`.
    Cleared,
    /// A status this client does not know.
    Strange,
}

/// A tool call's kind as the agent reports it.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Kind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
}

/// What an update does to a list it names: leave it, empty it, or set it.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum ListPatch<T: Arbitrary + 'static> {
    Keep,
    Clear,
    Set {
        #[ephyra(gen = gens::vec(T::arbitrary()).len(0..=2))]
        items: Vec<T>,
    },
}

/// A file a tool call names.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) struct File {
    #[ephyra(gen = word(1))]
    name: String,
}

impl File {
    fn path(&self) -> String {
        format!("/{}", self.name)
    }
}

/// What a change does to a file.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Change {
    Add,
    Delete,
    Modify,
    Move,
    Copy,
}

/// One item of a tool call's content.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Part {
    Text {
        #[ephyra(gen = word(0))]
        text: String,
    },
    /// A block that is not text.
    Image,
    Diff {
        #[ephyra(gen = gens::vec(<(Change, File, File)>::arbitrary()).len(0..=2))]
        changes: Vec<(Change, File, File)>,
        #[ephyra(gen = gens::option(word(0)))]
        patch: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Severity {
    Info,
    Warning,
    Error,
}

/// One thing the attachment receives, or the fold starting over. Ids are
/// few, so that steps name the same item again.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Step {
    Chunk {
        said: Said,
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        #[ephyra(gen = word(0))]
        text: String,
    },
    Snapshot {
        said: Said,
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        patch: Patch,
    },
    Tool {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        status: Option<Status>,
        kind: Option<Kind>,
        locations: ListPatch<File>,
        content: ListPatch<Part>,
        output: Patch,
    },
    /// One item added to what a tool call has produced.
    ToolChunk {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        part: Part,
    },
    Compaction {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        summary: Patch,
    },
    /// An upsert of a message between sessions: its sender left (`None`),
    /// set to the child (`Some(true)`) or cleared (`Some(false)`).
    Peer {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        child: Option<bool>,
        text: Patch,
    },
    /// Text added to a message between sessions.
    PeerChunk {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        #[ephyra(gen = word(0))]
        text: String,
    },
    /// Text added to a compaction's summary.
    SummaryChunk {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        #[ephyra(gen = word(0))]
        text: String,
    },
    Running,
    RequiresAction,
    /// `unknown`.
    Unknown,
    /// A state this client does not know.
    Strange,
    Idle {
        stop: Option<Stop>,
        #[ephyra(gen = word(0))]
        error: String,
    },
    Notice {
        severity: Severity,
        #[ephyra(gen = word(1))]
        title: String,
        #[ephyra(gen = word(0))]
        description: String,
    },
    Request {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        #[ephyra(gen = gens::option(word(0)))]
        description: Option<String>,
        /// Asked by another session: a subagent's.
        task: bool,
    },
    Resolve {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        approved: bool,
    },
    Ended,
    /// The client sent `session/cancel`.
    Cancel,
    Restart,
}

pub(crate) fn steps() -> impl Gen<Value = Vec<Step>> {
    gens::vec(Step::arbitrary()).len(0..=24)
}

fn blocks(patch: &Patch) -> MaybeUndefined<Vec<v2::ContentBlock>> {
    match patch {
        Patch::Keep => MaybeUndefined::Undefined,
        Patch::Clear => MaybeUndefined::Null,
        Patch::Set { text } => MaybeUndefined::Value(vec![text.as_str().into()]),
    }
}

fn listed<T: Arbitrary, U>(patch: &ListPatch<T>, each: impl Fn(&T) -> U) -> MaybeUndefined<Vec<U>> {
    match patch {
        ListPatch::Keep => MaybeUndefined::Undefined,
        ListPatch::Clear => MaybeUndefined::Null,
        ListPatch::Set { items } => MaybeUndefined::Value(items.iter().map(each).collect()),
    }
}

impl Part {
    fn sent(&self) -> v2::ToolCallContent {
        match self {
            Self::Text { text } => v2::ToolCallContent::Content(Box::new(v2::Content::new(
                v2::ContentBlock::from(text.as_str()),
            ))),
            Self::Image => v2::ToolCallContent::Content(Box::new(v2::Content::new(
                v2::ContentBlock::Image(v2::ImageContent::new("", "image/png")),
            ))),
            Self::Diff { changes, patch } => {
                let changes = (changes.iter())
                    .map(|(change, from, to)| {
                        let at = || v2::DiffPathChange::new(to.path());
                        let pair = || v2::DiffPathPairChange::new(from.path(), to.path());
                        v2::DiffChange::new(match change {
                            Change::Add => v2::DiffChangeOperation::Add(at()),
                            Change::Delete => v2::DiffChangeOperation::Delete(at()),
                            Change::Modify => v2::DiffChangeOperation::Modify(at()),
                            Change::Move => v2::DiffChangeOperation::Move(pair()),
                            Change::Copy => v2::DiffChangeOperation::Copy(pair()),
                        })
                    })
                    .collect();
                let diff =
                    v2::Diff::new(changes).with_patch(patch.as_deref().map(v2::DiffPatch::new));
                v2::ToolCallContent::Diff(Box::new(diff))
            }
        }
    }

    /// What the client draws of it: text, or the files a change names
    /// (where it leaves them) and whether each was added; of a block that
    /// is not text, a line that says what it is.
    fn drawn(&self) -> Option<ToolContent> {
        match self {
            Self::Text { text } => Some(ToolContent::Text(text.clone())),
            Self::Image => Some(ToolContent::Text("[image: image/png]".to_string())),
            Self::Diff { changes, patch } => Some(ToolContent::Diff {
                changes: (changes.iter())
                    .map(|(change, _, to)| (to.path(), *change == Change::Add))
                    .collect(),
                patch: patch.clone(),
            }),
        }
    }
}

fn update(update: v2::SessionUpdate) -> AgentEvent {
    AgentEvent::Update(Box::new(update))
}

fn state(state: v2::StateUpdate) -> AgentEvent {
    update(v2::SessionUpdate::StateUpdate(state))
}

fn occurrence(id: u8) -> String {
    format!("call-{id}")
}

impl Step {
    /// The step done to the fold.
    pub(crate) fn apply(&self, model: &mut AgentModel) {
        let event = match self {
            Self::Chunk { said, id, text } => {
                let chunk = v2::ContentChunk::new(text.as_str().into(), format!("m-{id}"));
                update(match said {
                    Said::User => v2::SessionUpdate::UserMessageChunk(chunk),
                    Said::Agent => v2::SessionUpdate::AgentMessageChunk(chunk),
                    Said::Thought => v2::SessionUpdate::AgentThoughtChunk(chunk),
                })
            }
            Self::Snapshot { said, id, patch } => {
                let id = format!("m-{id}");
                update(match said {
                    Said::User => v2::SessionUpdate::UserMessage(
                        v2::UserMessage::new(id).content(blocks(patch)),
                    ),
                    Said::Agent => v2::SessionUpdate::AgentMessage(
                        v2::AgentMessage::new(id).content(blocks(patch)),
                    ),
                    Said::Thought => v2::SessionUpdate::AgentThought(
                        v2::AgentThought::new(id).content(blocks(patch)),
                    ),
                })
            }
            Self::Tool {
                id,
                status,
                kind,
                locations,
                content,
                output,
            } => {
                let mut call = v2::ToolCallUpdate::new(occurrence(*id));
                if let Some(kind) = kind {
                    call.kind = MaybeUndefined::Value(match kind {
                        Kind::Read => v2::ToolKind::Read,
                        Kind::Edit => v2::ToolKind::Edit,
                        Kind::Delete => v2::ToolKind::Delete,
                        Kind::Move => v2::ToolKind::Move,
                        Kind::Search => v2::ToolKind::Search,
                        Kind::Execute => v2::ToolKind::Execute,
                        Kind::Think => v2::ToolKind::Think,
                        Kind::Fetch => v2::ToolKind::Fetch,
                        Kind::SwitchMode => v2::ToolKind::SwitchMode,
                        Kind::Other => v2::ToolKind::Other,
                    });
                }
                call.locations = listed(locations, |file| v2::ToolCallLocation::new(file.path()));
                call.content = listed(content, Part::sent);
                if let Some(status) = status {
                    call.status = match status {
                        Status::Pending => MaybeUndefined::Value(v2::ToolCallStatus::Pending),
                        Status::InProgress => MaybeUndefined::Value(v2::ToolCallStatus::InProgress),
                        Status::Paused => MaybeUndefined::Value(v2::ToolCallStatus::Paused),
                        Status::Completed => MaybeUndefined::Value(v2::ToolCallStatus::Completed),
                        Status::Failed => MaybeUndefined::Value(v2::ToolCallStatus::Failed),
                        Status::Cancelled => MaybeUndefined::Value(v2::ToolCallStatus::Cancelled),
                        Status::Cleared => MaybeUndefined::Null,
                        Status::Strange => MaybeUndefined::Value(
                            serde_json::from_value(serde_json::json!("_waiting"))
                                .expect("any status reads"),
                        ),
                    };
                }
                call.raw_output = match output {
                    Patch::Keep => MaybeUndefined::Undefined,
                    Patch::Clear => MaybeUndefined::Null,
                    Patch::Set { text } => MaybeUndefined::Value(text.as_str().into()),
                };
                update(v2::SessionUpdate::ToolCallUpdate(call))
            }
            Self::ToolChunk { id, part } => update(v2::SessionUpdate::ToolCallContentChunk(
                v2::ToolCallContentChunk::new(occurrence(*id), part.sent()),
            )),
            Self::Compaction { id, summary } => update(v2::SessionUpdate::CompactionUpdate(
                v2::CompactionUpdate::new(format!("c-{id}")).summary(blocks(summary)),
            )),
            Self::Peer { id, child, text } => {
                let mut message = v2::SessionMessage::new(format!("p-{id}"));
                message.sender_session_id = match child {
                    None => MaybeUndefined::Undefined,
                    Some(true) => MaybeUndefined::Value("child".into()),
                    Some(false) => MaybeUndefined::Null,
                };
                message.content = blocks(text);
                update(v2::SessionUpdate::SessionMessage(message))
            }
            Self::PeerChunk { id, text } => update(v2::SessionUpdate::SessionMessageChunk(
                v2::SessionMessageChunk::new(format!("p-{id}"), text.as_str().into()),
            )),
            Self::SummaryChunk { id, text } => update(v2::SessionUpdate::CompactionSummaryChunk(
                v2::CompactionSummaryChunk::new(format!("c-{id}"), text.as_str().into()),
            )),
            Self::Running => state(v2::StateUpdate::Running(v2::RunningStateUpdate::new())),
            Self::Unknown => state(v2::StateUpdate::Unknown(v2::UnknownStateUpdate::new())),
            Self::Strange => update(
                serde_json::from_value(serde_json::json!({
                    "sessionUpdate": "state_update", "state": "_dreaming",
                }))
                .expect("any state reads"),
            ),
            Self::RequiresAction => state(v2::StateUpdate::RequiresAction(
                v2::RequiresActionStateUpdate::new(),
            )),
            Self::Idle { stop, error } => {
                let mut idle = v2::IdleStateUpdate::new();
                idle.stop_reason = stop.map(|stop| match stop {
                    Stop::EndTurn => v2::StopReason::EndTurn,
                    Stop::Cancelled => v2::StopReason::Cancelled,
                    Stop::MaxTurns => v2::StopReason::MaxTurnRequests,
                    Stop::MaxTokens => v2::StopReason::MaxTokens,
                    Stop::Refusal => v2::StopReason::Refusal,
                    Stop::Error => v2::StopReason::Error(
                        v2::ErrorStopReason::new().error(v2::Error::new(-32603, error.as_str())),
                    ),
                    Stop::Custom => serde_json::from_value(serde_json::json!({
                        "stopReason": "_custom",
                    }))
                    .expect("any stop reason reads"),
                });
                state(v2::StateUpdate::Idle(idle))
            }
            Self::Notice {
                severity,
                title,
                description,
            } => {
                let severity = match severity {
                    Severity::Info => v2::NoticeSeverity::Info,
                    Severity::Warning => v2::NoticeSeverity::Warning,
                    Severity::Error => v2::NoticeSeverity::Error,
                };
                let notice = v2::Notice::new(severity, title.as_str());
                update(v2::SessionUpdate::Notice(
                    notice.description(description.clone()),
                ))
            }
            Self::Request {
                id,
                description,
                task,
            } => {
                let mut request = v2::RequestPermissionRequest::new(
                    if *task { "task" } else { "session" },
                    "Run",
                    vec![v2::PermissionOption::new(
                        "approve",
                        "Approve",
                        v2::PermissionOptionKind::AllowOnce,
                    )],
                )
                .subject(v2::RequestPermissionSubject::ToolCall(Box::new(
                    v2::ToolCallPermissionSubject::new(v2::ToolCallUpdate::new(occurrence(*id))),
                )));
                request.description = description.clone();
                let permission = Permission::from_request(
                    &request,
                    &v2::SessionId::new("session"),
                    &serde_json::Value::Null,
                )
                .expect("the request names its tool call");
                AgentEvent::PermissionRequested(permission, Box::new(request))
            }
            Self::Resolve { id, approved } => AgentEvent::PermissionResolved {
                identity: ToolCallIdentity {
                    occurrence_id: occurrence(*id),
                },
                decision: match approved {
                    true => PermissionDecision::Approved,
                    false => PermissionDecision::Denied,
                },
            },
            Self::Ended => AgentEvent::Ended,
            Self::Cancel => AgentEvent::CancelSent,
            Self::Restart => {
                model.restart();
                return;
            }
        };
        model.apply(event);
    }
}

/// An item of the frame, as far as the contract says what it is.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Message {
        id: String,
        role: MessageRole,
        text: String,
    },
    Thought {
        id: String,
        text: String,
    },
    Tool {
        id: String,
        status: ToolCallStatus,
        kind: ToolKind,
        locations: Vec<String>,
        content: Vec<ToolContent>,
        output: Option<serde_json::Value>,
    },
    Compaction {
        id: String,
        summary: String,
    },
    Peer {
        id: String,
        sender: Option<String>,
        outgoing: bool,
        text: String,
    },
    Permission {
        id: String,
        reason: String,
        task: Option<String>,
        decision: Option<PermissionDecision>,
    },
    Notice {
        warning: bool,
        text: String,
    },
    Error(String),
    TurnEnded(TurnEndReason),
}

impl Line {
    fn of(item: &AgentFrameItem) -> Option<Self> {
        Some(match item {
            AgentFrameItem::Message(message) => Self::Message {
                id: message.id.clone(),
                role: message.role,
                text: message.text.clone(),
            },
            AgentFrameItem::Thought(thought) => Self::Thought {
                id: thought.id.clone(),
                text: thought.text.clone(),
            },
            AgentFrameItem::ToolCall(call) => Self::Tool {
                id: call.occurrence_id.clone(),
                status: call.status,
                kind: call.kind,
                locations: call.locations.clone(),
                content: call.content.clone(),
                output: call.output.clone(),
            },
            AgentFrameItem::Compaction(compaction) => Self::Compaction {
                id: compaction.id.clone(),
                summary: compaction.summary.clone(),
            },
            AgentFrameItem::SessionMessage(message) => Self::Peer {
                id: message.id.clone(),
                sender: message.sender.clone(),
                outgoing: message.outgoing,
                text: message.text.clone(),
            },
            AgentFrameItem::Permission(permission) => Self::Permission {
                id: permission.identity.occurrence_id.clone(),
                reason: permission.reason.clone(),
                task: permission.task_session_id.clone(),
                decision: permission.decision,
            },
            AgentFrameItem::Notice(notice) => Self::Notice {
                warning: notice.warning,
                text: notice.text.clone(),
            },
            AgentFrameItem::Error(text) => Self::Error(text.clone()),
            AgentFrameItem::TurnEnded { reason, .. } => Self::TurnEnded(*reason),
            AgentFrameItem::Exited(_) => return None,
        })
    }

    /// The item an id names, of one kind: a message and a thought may
    /// share an id and stay two items.
    fn key(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Message { id, role, .. } => Some((message_kind(*role), id)),
            Self::Thought { id, .. } => Some(("thought", id)),
            Self::Tool { id, .. } => Some(("tool", id)),
            Self::Compaction { id, .. } => Some(("compaction", id)),
            Self::Peer { id, .. } => Some(("peer", id)),
            Self::Permission { id, .. } => Some(("permission", id)),
            _ => None,
        }
    }
}

/// What the fold should have made of the steps so far.
#[derive(Debug, Default)]
struct Expected {
    lines: Vec<Line>,
    phase: Option<SessionPhase>,
    reason: Option<TurnEndReason>,
    revision: u64,
}

fn list_patched<T: Arbitrary, U>(
    list: &mut Vec<U>,
    patch: &ListPatch<T>,
    each: impl Fn(&T) -> Option<U>,
) {
    match patch {
        ListPatch::Keep => {}
        ListPatch::Clear => list.clear(),
        ListPatch::Set { items } => *list = items.iter().filter_map(each).collect(),
    }
}

fn patched(text: &mut String, patch: &Patch) {
    match patch {
        Patch::Keep => {}
        Patch::Clear => text.clear(),
        Patch::Set { text: new } => *text = new.clone(),
    }
}

impl Expected {
    /// The item `key` names: found where it is, or added at the end as
    /// `new` makes it. An item of a turn that has ended changing moves
    /// the settled revision.
    fn item(&mut self, kind: &'static str, id: &str, new: Line) -> &mut Line {
        let found = (self.lines.iter()).position(|line| line.key() == Some((kind, id)));
        let index = match found {
            Some(index) => {
                let settled = (self.lines.iter())
                    .rposition(|line| matches!(line, Line::TurnEnded(_)))
                    .map_or(0, |end| end + 1);
                if index < settled {
                    self.revision += 1;
                }
                index
            }
            None => {
                self.lines.push(new);
                self.lines.len() - 1
            }
        };
        &mut self.lines[index]
    }

    /// The tool call `id` names. A tool call is pending, and of no kind,
    /// until its updates say otherwise.
    fn tool(&mut self, id: &str) -> &mut Line {
        let new = Line::Tool {
            id: id.to_string(),
            status: ToolCallStatus::Pending,
            kind: ToolKind::Other,
            locations: Vec::new(),
            content: Vec::new(),
            output: None,
        };
        self.item("tool", id, new)
    }

    /// The compaction `id` names, with no summary until one is given.
    fn compaction(&mut self, id: &str) -> &mut Line {
        let new = Line::Compaction {
            id: id.to_string(),
            summary: String::new(),
        };
        self.item("compaction", id, new)
    }

    /// The message between sessions `id` names, from no session yet.
    fn peer(&mut self, id: &str) -> &mut Line {
        let new = Line::Peer {
            id: id.to_string(),
            sender: None,
            outgoing: true,
            text: String::new(),
        };
        self.item("peer", id, new)
    }

    fn step(&mut self, step: &Step) {
        match step {
            Step::Chunk { said, id, text } => {
                let id = format!("m-{id}");
                let (kind, new) = made(*said, &id);
                match self.item(kind, &id, new) {
                    Line::Message { text: had, .. } | Line::Thought { text: had, .. } => {
                        had.push_str(text)
                    }
                    _ => unreachable!("a message or a thought"),
                }
            }
            Step::Snapshot { said, id, patch } => {
                let id = format!("m-{id}");
                let (kind, new) = made(*said, &id);
                match self.item(kind, &id, new) {
                    Line::Message { text, .. } | Line::Thought { text, .. } => patched(text, patch),
                    _ => unreachable!("a message or a thought"),
                }
            }
            Step::Tool {
                id,
                status,
                kind,
                locations,
                content,
                output,
            } => {
                let id = occurrence(*id);
                let Line::Tool {
                    status: had_status,
                    kind: had_kind,
                    locations: had_locations,
                    content: had_content,
                    output: had,
                    ..
                } = self.tool(&id)
                else {
                    unreachable!("a tool call");
                };
                if let Some(status) = status {
                    *had_status = match status {
                        // A status cleared is the default one.
                        Status::Pending | Status::Cleared => ToolCallStatus::Pending,
                        // One not known is still in progress.
                        Status::InProgress | Status::Strange => ToolCallStatus::InProgress,
                        Status::Paused => ToolCallStatus::Paused,
                        Status::Completed => ToolCallStatus::Completed,
                        Status::Failed => ToolCallStatus::Failed,
                        Status::Cancelled => ToolCallStatus::Cancelled,
                    };
                }
                if let Some(kind) = kind {
                    // A kind this client has no drawing of is drawn as other.
                    *had_kind = match kind {
                        Kind::Read => ToolKind::Read,
                        Kind::Edit => ToolKind::Edit,
                        Kind::Delete => ToolKind::Delete,
                        Kind::Move => ToolKind::Move,
                        Kind::Search => ToolKind::Search,
                        Kind::Execute => ToolKind::Execute,
                        Kind::Think => ToolKind::Think,
                        Kind::Fetch => ToolKind::Fetch,
                        Kind::SwitchMode | Kind::Other => ToolKind::Other,
                    };
                }
                list_patched(had_locations, locations, |file| Some(file.path()));
                list_patched(had_content, content, Part::drawn);
                match output {
                    Patch::Keep => {}
                    Patch::Clear => *had = None,
                    Patch::Set { text } => *had = Some(text.as_str().into()),
                }
            }
            Step::ToolChunk { id, part } => {
                // A chunk appends; one for a call not seen makes it.
                let Line::Tool { content, .. } = self.tool(&occurrence(*id)) else {
                    unreachable!("a tool call");
                };
                content.extend(part.drawn());
            }
            Step::Compaction { id, summary } => {
                let Line::Compaction { summary: had, .. } = self.compaction(&format!("c-{id}"))
                else {
                    unreachable!("a compaction");
                };
                patched(had, summary);
            }
            Step::Peer { id, child, text } => {
                let Line::Peer {
                    sender,
                    outgoing,
                    text: had,
                    ..
                } = self.peer(&format!("p-{id}"))
                else {
                    unreachable!("a message between sessions");
                };
                match child {
                    None => {}
                    Some(true) => *sender = Some("child".to_string()),
                    Some(false) => *sender = None,
                }
                patched(had, text);
                // Of a session not known, one sent by no session is its own.
                *outgoing = sender.is_none();
            }
            Step::PeerChunk { id, text } => {
                // A chunk appends; one for a message not seen makes it.
                let Line::Peer { text: had, .. } = self.peer(&format!("p-{id}")) else {
                    unreachable!("a message between sessions");
                };
                had.push_str(text);
            }
            Step::SummaryChunk { id, text } => {
                // A chunk appends; one for a compaction not seen makes it.
                let Line::Compaction { summary, .. } = self.compaction(&format!("c-{id}")) else {
                    unreachable!("a compaction");
                };
                summary.push_str(text);
            }
            Step::Running | Step::RequiresAction | Step::Unknown | Step::Strange => {
                self.phase = Some(match step {
                    Step::Running => SessionPhase::Running,
                    Step::RequiresAction => SessionPhase::RequiresAction,
                    Step::Unknown => SessionPhase::Unknown,
                    _ => SessionPhase::Busy,
                });
                self.reason = None;
            }
            Step::Idle { stop, error } => {
                // Idle ends the work only after a state of work.
                let worked = matches!(
                    self.phase,
                    Some(
                        SessionPhase::Running
                            | SessionPhase::RequiresAction
                            | SessionPhase::Unknown
                            | SessionPhase::Busy
                    )
                );
                self.phase = Some(SessionPhase::Idle);
                let reason = stop.map(|stop| match stop {
                    Stop::EndTurn => TurnEndReason::Completed,
                    Stop::Cancelled => TurnEndReason::Cancelled,
                    Stop::MaxTurns => TurnEndReason::HaltedByIterationCap,
                    Stop::MaxTokens => TurnEndReason::MaxTokens,
                    Stop::Refusal => TurnEndReason::Refusal,
                    Stop::Error => TurnEndReason::Failed,
                    Stop::Custom => TurnEndReason::Unrecognized,
                });
                // Idle again, or first, only says how the last work ended.
                if !worked {
                    if reason.is_some() {
                        self.reason = reason;
                    }
                    return;
                }
                let reason = reason.unwrap_or(TurnEndReason::Unrecognized);
                self.reason = Some(reason);
                if *stop == Some(Stop::Error) && !error.is_empty() {
                    self.lines.push(Line::Error(error.clone()));
                }
                self.lines.push(Line::TurnEnded(reason));
            }
            Step::Notice {
                severity,
                title,
                description,
            } => {
                // A notice's description, if it has one, follows its title.
                let text = match description.is_empty() {
                    true => title.clone(),
                    false => format!("{title} ({description})"),
                };
                self.lines.push(match severity {
                    Severity::Error => Line::Error(text),
                    Severity::Warning | Severity::Info => Line::Notice {
                        warning: *severity == Severity::Warning,
                        text,
                    },
                })
            }
            Step::Request {
                id,
                description,
                task,
            } => {
                let id = occurrence(*id);
                // This session's request says of its tool call what an
                // update would: it names the call, which it makes if new.
                if !task {
                    self.tool(&id);
                }
                // The request's title, with its description when it has one;
                // asked by another session, a subagent's, that session's.
                let asked = Line::Permission {
                    id: id.clone(),
                    reason: match description.as_deref() {
                        Some(description) if !description.is_empty() => {
                            format!("Run — {description}")
                        }
                        _ => "Run".to_string(),
                    },
                    task: task.then(|| "task".to_string()),
                    decision: None,
                };
                // Asked again, it is unanswered again.
                let held = self.item("permission", &id, asked.clone());
                *held = asked;
            }
            Step::Resolve { id, approved } => {
                let id = occurrence(*id);
                let held =
                    (self.lines.iter()).any(|line| line.key() == Some(("permission", id.as_str())));
                if !held {
                    return;
                }
                let held = Line::Permission {
                    id: id.clone(),
                    reason: String::new(),
                    task: None,
                    decision: None,
                };
                let Line::Permission { decision, .. } = self.item("permission", &id, held) else {
                    unreachable!("a permission");
                };
                *decision = Some(match approved {
                    true => PermissionDecision::Approved,
                    false => PermissionDecision::Denied,
                });
            }
            Step::Ended => self.phase = Some(SessionPhase::Terminated),
            Step::Cancel => {
                // The open turn's calls that have not finished read as
                // cancelled: none is reported in the background.
                let open = (self.lines.iter())
                    .rposition(|line| matches!(line, Line::TurnEnded(_)))
                    .map_or(0, |end| end + 1);
                for line in &mut self.lines[open..] {
                    if let Line::Tool { status, .. } = line
                        && matches!(
                            status,
                            ToolCallStatus::Pending
                                | ToolCallStatus::InProgress
                                | ToolCallStatus::Paused
                        )
                    {
                        *status = ToolCallStatus::Cancelled;
                    }
                }
            }
            Step::Restart => {
                *self = Self {
                    revision: self.revision + 1,
                    ..Self::default()
                }
            }
        }
    }
}

/// The kind of item `said` makes, and the item made new.
fn made(said: Said, id: &str) -> (&'static str, Line) {
    let id = id.to_string();
    match said {
        Said::Thought => (
            "thought",
            Line::Thought {
                id,
                text: String::new(),
            },
        ),
        Said::User | Said::Agent => {
            let role = match said {
                Said::User => MessageRole::User,
                _ => MessageRole::Assistant,
            };
            (
                message_kind(role),
                Line::Message {
                    id,
                    role,
                    text: String::new(),
                },
            )
        }
    }
}

/// A user's message and the agent's are two kinds of item, whatever
/// their ids.
fn message_kind(role: MessageRole) -> &'static str {
    match role {
        MessageRole::User => "user message",
        MessageRole::Assistant => "agent message",
    }
}

/// Runs `steps` on the fold and on [`Expected`], and has `check` compare
/// them after each.
fn walk(
    steps: &[Step],
    check: impl Fn(&AgentModel, &Expected) -> Result<(), String>,
) -> Result<(), String> {
    let mut model = AgentModel::default();
    let mut expected = Expected::default();
    for (at, step) in steps.iter().enumerate() {
        step.apply(&mut model);
        expected.step(step);
        check(&model, &expected)
            .map_err(|failure| format!("after {step:?} (step {at}): {failure}"))?;
    }
    Ok(())
}

/// Each item an id names is one item, where it first came, with what its
/// updates left in it; a notice, an error and a turn's end are lines where
/// they came.
#[ephyra::test(gen = steps(), tests = 5_000)]
fn the_frame_is_its_items_where_they_came_with_what_updates_left(
    steps: Vec<Step>,
) -> Result<(), String> {
    walk(&steps, |model, expected| {
        let lines: Vec<Line> = model.frame.items.iter().filter_map(Line::of).collect();
        match lines == expected.lines {
            true => Ok(()),
            false => Err(format!("{lines:?}, not {:?}", expected.lines)),
        }
    })
}

/// The settled revision moves when an item of a turn that has ended is
/// updated, or the fold starts over, and at no other step.
#[ephyra::test(gen = steps(), tests = 5_000)]
fn the_settled_revision_moves_when_an_ended_turns_item_is_updated(
    steps: Vec<Step>,
) -> Result<(), String> {
    walk(&steps, |model, expected| {
        let revision = model.frame.settled_revision;
        match revision == expected.revision {
            true => Ok(()),
            false => Err(format!("revision {revision}, not {}", expected.revision)),
        }
    })
}

/// The phase is the last state the session reported, and a turn's end is
/// kept until the session runs again.
#[ephyra::test(gen = steps(), tests = 5_000)]
fn the_phase_is_the_last_reported_and_a_turns_end_is_kept_until_it_runs(
    steps: Vec<Step>,
) -> Result<(), String> {
    walk(&steps, |model, expected| {
        let seen = (model.frame.phase, model.frame.turn_end_reason);
        match seen == (expected.phase, expected.reason) {
            true => Ok(()),
            false => Err(format!(
                "{seen:?}, not {:?}",
                (expected.phase, expected.reason)
            )),
        }
    })
}

/// What the session's line says it is doing: what its phase is, a
/// running one with a tool call in progress read as running a tool; and,
/// when idle, how its last turn ended, or, with no turn ended since it
/// last ran, whether it has been given a message yet.
#[ephyra::test(gen = steps(), tests = 5_000)]
fn the_status_is_the_phase_with_a_running_tool_or_how_the_turn_ended(
    steps: Vec<Step>,
) -> Result<(), String> {
    walk(&steps, |model, expected| {
        let tool_running = (expected.lines.iter()).any(|line| {
            matches!(line, Line::Tool { status, .. } if *status == ToolCallStatus::InProgress)
        });
        let spoken = (expected.lines.iter()).any(|line| matches!(line, Line::Message { .. }));
        let status = expected.phase.map(|phase| match phase {
            SessionPhase::Running if tool_running => SessionStatus::ToolRunning,
            SessionPhase::Running => SessionStatus::Running,
            SessionPhase::RequiresAction => SessionStatus::WaitingForApproval,
            SessionPhase::Terminated => SessionStatus::Terminated,
            // What it does is not known; a state not known is busy.
            SessionPhase::Unknown => SessionStatus::Unknown,
            SessionPhase::Busy => SessionStatus::Running,
            SessionPhase::Idle => match expected.reason {
                Some(TurnEndReason::Completed) => SessionStatus::Completed,
                Some(TurnEndReason::Cancelled) => SessionStatus::Cancelled,
                Some(TurnEndReason::Failed) => SessionStatus::Failed,
                Some(TurnEndReason::HaltedByIterationCap | TurnEndReason::MaxTokens) => {
                    SessionStatus::Paused
                }
                Some(TurnEndReason::Refusal | TurnEndReason::Unrecognized) => {
                    SessionStatus::WaitingForInput
                }
                None if spoken => SessionStatus::WaitingForInput,
                None => SessionStatus::Starting,
            },
        });
        match model.frame.status() == status {
            true => Ok(()),
            false => Err(format!("{:?}, not {status:?}", model.frame.status())),
        }
    })
}
