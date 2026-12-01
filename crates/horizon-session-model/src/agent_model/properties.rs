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
    Error,
}

/// A tool call's status as the agent reports it.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
pub(crate) enum Status {
    Pending,
    InProgress,
    Completed,
    Failed,
    Cancelled,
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
        output: Patch,
    },
    Compaction {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        summary: Patch,
    },
    Running,
    RequiresAction,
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
    },
    Resolve {
        #[ephyra(gen = gens::int(0u8..=2))]
        id: u8,
        approved: bool,
    },
    Ended,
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
            Self::Tool { id, status, output } => {
                let mut call = v2::ToolCallUpdate::new(occurrence(*id));
                if let Some(status) = status {
                    call.status = MaybeUndefined::Value(match status {
                        Status::Pending => v2::ToolCallStatus::Pending,
                        Status::InProgress => v2::ToolCallStatus::InProgress,
                        Status::Completed => v2::ToolCallStatus::Completed,
                        Status::Failed => v2::ToolCallStatus::Failed,
                        Status::Cancelled => v2::ToolCallStatus::Cancelled,
                    });
                }
                call.raw_output = match output {
                    Patch::Keep => MaybeUndefined::Undefined,
                    Patch::Clear => MaybeUndefined::Null,
                    Patch::Set { text } => MaybeUndefined::Value(text.as_str().into()),
                };
                update(v2::SessionUpdate::ToolCallUpdate(call))
            }
            Self::Compaction { id, summary } => update(v2::SessionUpdate::CompactionUpdate(
                v2::CompactionUpdate::new(format!("c-{id}")).summary(blocks(summary)),
            )),
            Self::Running => state(v2::StateUpdate::Running(v2::RunningStateUpdate::new())),
            Self::RequiresAction => state(v2::StateUpdate::RequiresAction(
                v2::RequiresActionStateUpdate::new(),
            )),
            Self::Idle { stop, error } => {
                let mut idle = v2::IdleStateUpdate::new();
                idle.stop_reason = stop.map(|stop| match stop {
                    Stop::EndTurn => v2::StopReason::EndTurn,
                    Stop::Cancelled => v2::StopReason::Cancelled,
                    Stop::MaxTurns => v2::StopReason::MaxTurnRequests,
                    Stop::Error => v2::StopReason::Error(
                        v2::ErrorStopReason::new().error(v2::Error::new(-32603, error.as_str())),
                    ),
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
            Self::Request { id } => {
                let request = v2::RequestPermissionRequest::new(
                    "session",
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
                let permission = Permission::from_request(&request, &v2::SessionId::new("session"))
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
        output: Option<serde_json::Value>,
    },
    Compaction {
        id: String,
        summary: String,
    },
    Permission {
        id: String,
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
                output: call.output.clone(),
            },
            AgentFrameItem::Compaction(compaction) => Self::Compaction {
                id: compaction.id.clone(),
                summary: compaction.summary.clone(),
            },
            AgentFrameItem::Permission(permission) => Self::Permission {
                id: permission.identity.occurrence_id.clone(),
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
            Self::Message { id, .. } => Some(("message", id)),
            Self::Thought { id, .. } => Some(("thought", id)),
            Self::Tool { id, .. } => Some(("tool", id)),
            Self::Compaction { id, .. } => Some(("compaction", id)),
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
                    Line::Message { role, text, .. } => {
                        // A snapshot says whose message it is.
                        *role = match said {
                            Said::User => MessageRole::User,
                            _ => MessageRole::Assistant,
                        };
                        patched(text, patch);
                    }
                    Line::Thought { text, .. } => patched(text, patch),
                    _ => unreachable!("a message or a thought"),
                }
            }
            Step::Tool { id, status, output } => {
                let id = occurrence(*id);
                // A tool call is pending until its status says otherwise.
                let new = Line::Tool {
                    id: id.clone(),
                    status: ToolCallStatus::Pending,
                    output: None,
                };
                let Line::Tool {
                    status: had_status,
                    output: had,
                    ..
                } = self.item("tool", &id, new)
                else {
                    unreachable!("a tool call");
                };
                if let Some(status) = status {
                    *had_status = match status {
                        Status::Pending => ToolCallStatus::Pending,
                        Status::InProgress => ToolCallStatus::InProgress,
                        Status::Completed => ToolCallStatus::Completed,
                        Status::Failed => ToolCallStatus::Failed,
                        Status::Cancelled => ToolCallStatus::Cancelled,
                    };
                }
                match output {
                    Patch::Keep => {}
                    Patch::Clear => *had = None,
                    Patch::Set { text } => *had = Some(text.as_str().into()),
                }
            }
            Step::Compaction { id, summary } => {
                let id = format!("c-{id}");
                let new = Line::Compaction {
                    id: id.clone(),
                    summary: String::new(),
                };
                let Line::Compaction { summary: had, .. } = self.item("compaction", &id, new)
                else {
                    unreachable!("a compaction");
                };
                patched(had, summary);
            }
            Step::Running | Step::RequiresAction => {
                self.phase = Some(match step {
                    Step::Running => SessionPhase::Running,
                    _ => SessionPhase::RequiresAction,
                });
                self.reason = None;
            }
            Step::Idle { stop, error } => {
                let was_idle = self.phase == Some(SessionPhase::Idle);
                self.phase = Some(SessionPhase::Idle);
                let Some(stop) = stop else {
                    return;
                };
                let reason = match stop {
                    Stop::EndTurn => TurnEndReason::Completed,
                    Stop::Cancelled => TurnEndReason::Cancelled,
                    Stop::MaxTurns => TurnEndReason::HaltedByIterationCap,
                    Stop::Error => TurnEndReason::Failed,
                };
                // The same end said again ends no second turn.
                let again = was_idle
                    && self.reason == Some(reason)
                    && matches!(self.lines.last(), Some(Line::TurnEnded(_)));
                self.reason = Some(reason);
                if again {
                    return;
                }
                if *stop == Stop::Error && !error.is_empty() {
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
            Step::Request { id } => {
                let id = occurrence(*id);
                let asked = Line::Permission {
                    id: id.clone(),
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
        Said::User | Said::Agent => (
            "message",
            Line::Message {
                id,
                role: match said {
                    Said::User => MessageRole::User,
                    _ => MessageRole::Assistant,
                },
                text: String::new(),
            },
        ),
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
            SessionPhase::Idle => match expected.reason {
                Some(TurnEndReason::Completed) => SessionStatus::Completed,
                Some(TurnEndReason::Cancelled) => SessionStatus::Cancelled,
                Some(TurnEndReason::Failed) => SessionStatus::Failed,
                Some(TurnEndReason::HaltedByIterationCap) => SessionStatus::Paused,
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
