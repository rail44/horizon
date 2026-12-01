//! The mapping's contract over generated streams of a session's events.
//!
//! What the pane shows is checked end to end: the mapper's updates are
//! folded by the client's own fold (`horizon_session_model`), and the
//! frame is compared with [`Shown`], which says once what each event
//! shows. What the frame does not show (the approvals asked and
//! withdrawn, the replay) is checked on the mapper's output itself.

use ephyra::{Arbitrary, Gen, gens};
use horizon_agent::contract::{
    ApprovalDecisionPayload, ApprovalKind, ApprovalResolved, Error, HistoryCleared, Message,
    MessageDelta, OccurrenceId, ProviderRequestSent, ToolCallId, ToolCallIdentity, ToolCallResult,
    ToolOutcome,
};
use horizon_session_model::agent_model::{
    AgentEvent, AgentFrameItem, AgentModel, SessionPhase, ToolCallStatus,
};

use super::*;

fn word(least: usize) -> impl Gen<Value = String> {
    gens::string_len(gens::pick_from(vec!['a', 'b', 'c']), least..=3)
}

/// Who a committed message is from.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
enum Who {
    User,
    TaskNotification,
    AutoContinue,
    Assistant,
}

#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
enum Outcome {
    Succeeded,
    Failed,
    Denied,
    Cancelled,
    Superseded,
}

#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
enum End {
    Completed,
    Cancelled,
    Failed,
    HaltedByTokenBudget,
}

#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
enum State {
    Created,
    Running,
    WaitingForUser,
    WaitingForApproval,
    ToolRunning,
    Cancelled,
    Failed,
    Terminated,
    Suspended,
}

/// One event of a session. A tool call's events name one of the calls
/// requested so far, counted round; with none, they are left out.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
enum Step {
    Said {
        who: Who,
        #[ephyra(gen = word(0))]
        text: String,
    },
    Delta {
        #[ephyra(gen = word(0))]
        text: String,
    },
    Reasoning {
        #[ephyra(gen = word(0))]
        text: String,
    },
    Request,
    Started {
        #[ephyra(gen = gens::int(0u8..=7))]
        call: u8,
    },
    Finished {
        #[ephyra(gen = gens::int(0u8..=7))]
        call: u8,
        outcome: Outcome,
    },
    Ask {
        #[ephyra(gen = gens::int(0u8..=7))]
        call: u8,
    },
    Answer {
        #[ephyra(gen = gens::int(0u8..=7))]
        call: u8,
        approve: bool,
    },
    TurnEnded {
        end: End,
    },
    State {
        state: State,
    },
    Error {
        #[ephyra(gen = word(1))]
        text: String,
    },
    ProviderRequest,
    Cleared {
        #[ephyra(gen = gens::int(0u8..=99))]
        chars: u8,
    },
    Titled {
        #[ephyra(gen = word(1))]
        text: String,
    },
    RateLimited {
        #[ephyra(gen = gens::int(1u8..=3))]
        attempt: u8,
    },
}

fn steps() -> impl Gen<Value = Vec<Step>> {
    gens::vec(Step::arbitrary()).len(0..=30)
}

fn occurrence(index: usize) -> OccurrenceId {
    OccurrenceId(format!("occ-{index}"))
}

fn call_id(index: usize) -> ToolCallId {
    ToolCallId(format!("call-{index}"))
}

/// The session's events the steps are.
fn events(steps: &[Step]) -> Vec<Event> {
    let mut requested = 0;
    let mut out = Vec::new();
    for step in steps {
        let pick = |call: u8| (requested > 0).then(|| usize::from(call) % requested);
        out.push(match step {
            Step::Said { who, text } => Event::MessageCommitted(Message {
                role: match who {
                    Who::User => MessageRole::User,
                    Who::TaskNotification => MessageRole::TaskNotification,
                    Who::AutoContinue => MessageRole::AutoContinue,
                    Who::Assistant => MessageRole::Assistant,
                },
                text: text.clone(),
            }),
            Step::Delta { text } => Event::AssistantTextDelta(MessageDelta {
                role: MessageRole::Assistant,
                text: text.clone(),
            }),
            Step::Reasoning { text } => Event::ReasoningDelta(MessageDelta {
                role: MessageRole::Assistant,
                text: text.clone(),
            }),
            Step::Request => {
                requested += 1;
                Event::ToolCallRequested(contract::ToolCallRequest {
                    call_id: call_id(requested - 1),
                    tool_id: "bash".into(),
                    input: serde_json::json!({"command": "true"}).into(),
                    occurrence_id: occurrence(requested - 1),
                })
            }
            Step::Started { call } => {
                let Some(at) = pick(*call) else { continue };
                Event::ToolCallStarted(ToolCallIdentity {
                    call_id: call_id(at),
                    occurrence_id: occurrence(at),
                })
            }
            Step::Finished { call, outcome } => {
                let Some(at) = pick(*call) else { continue };
                Event::ToolCallFinished(ToolCallResult {
                    call_id: call_id(at),
                    occurrence_id: occurrence(at),
                    output: serde_json::json!({"exit_code": 0, "output": "ok"}).into(),
                    outcome: match outcome {
                        Outcome::Succeeded => ToolOutcome::Succeeded,
                        Outcome::Failed => ToolOutcome::Failed,
                        Outcome::Denied => ToolOutcome::Denied,
                        Outcome::Cancelled => ToolOutcome::Cancelled,
                        Outcome::Superseded => ToolOutcome::Superseded {
                            retry_occurrence_id: OccurrenceId("retry".into()),
                        },
                    },
                    patch: None,
                })
            }
            Step::Ask { call } => {
                let Some(at) = pick(*call) else { continue };
                Event::ApprovalRequested(ApprovalRequest {
                    call_id: call_id(at),
                    occurrence_id: occurrence(at),
                    reason: "asks".into(),
                    kind: ApprovalKind::Standard,
                })
            }
            Step::Answer { call, approve } => {
                let Some(at) = pick(*call) else { continue };
                Event::ApprovalResolved(ApprovalResolved {
                    call_id: call_id(at),
                    occurrence_id: occurrence(at),
                    decision: match approve {
                        true => ApprovalDecisionPayload::Approve,
                        false => ApprovalDecisionPayload::Deny { reason: None },
                    },
                })
            }
            Step::TurnEnded { end } => Event::TurnEnded(match end {
                End::Completed => TurnEndReason::Completed,
                End::Cancelled => TurnEndReason::Cancelled,
                End::Failed => TurnEndReason::Failed,
                End::HaltedByTokenBudget => TurnEndReason::HaltedByTokenBudget,
            }),
            Step::State { state } => Event::StateChanged(match state {
                State::Created => SessionState::Created,
                State::Running => SessionState::Running,
                State::WaitingForUser => SessionState::WaitingForUser,
                State::WaitingForApproval => SessionState::WaitingForApproval,
                State::ToolRunning => SessionState::ToolRunning,
                State::Cancelled => SessionState::Cancelled,
                State::Failed => SessionState::Failed,
                State::Terminated => SessionState::Terminated,
                State::Suspended => SessionState::Suspended,
            }),
            Step::Error { text } => Event::Error(Error {
                message: text.clone(),
            }),
            Step::ProviderRequest => Event::ProviderRequestSent(ProviderRequestSent {
                model: "mock".into(),
            }),
            Step::Cleared { chars } => Event::HistoryCleared(HistoryCleared {
                cleared_occurrence_ids: Vec::new(),
                recovered_chars: u64::from(*chars),
            }),
            Step::Titled { text } => Event::SessionTitled {
                title: text.clone(),
            },
            Step::RateLimited { attempt } => {
                Event::ProviderRateLimited(contract::ProviderRateLimited {
                    status: Some(429),
                    attempt: u32::from(*attempt),
                    backoff_ms: 1000,
                    retry_after_ms: None,
                    timed_out: false,
                })
            }
        });
    }
    out
}

fn facts() -> SessionFacts {
    SessionFacts {
        provider_id: "builtin.agent.mock".into(),
        workspace_root: None,
    }
}

/// A line of the transcript that is neither a message, a thought nor a
/// tool call.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Error(String),
    TurnEnded(horizon_session_model::agent_model::TurnEndReason),
    Compaction(String),
}

/// What the pane should show of the events so far.
#[derive(Debug, Default)]
struct Shown {
    /// The messages, as (from the user, text).
    messages: Vec<(bool, String)>,
    /// The assistant's message whose text is streaming, not committed.
    open: Option<usize>,
    /// Every thought's text, in order.
    thoughts: String,
    /// Each tool call's status and output, in the order they were
    /// requested.
    calls: Vec<(ToolCallStatus, Option<serde_json::Value>)>,
    lines: Vec<Line>,
    phase: Option<SessionPhase>,
    title: Option<String>,
    /// The errors of a turn under way, not shown yet.
    held: Vec<String>,
    /// How the last turn ended, shown when the session next goes idle.
    ended: Option<(TurnEndReason, Vec<String>)>,
}

impl Shown {
    fn step(&mut self, event: &Event) {
        match event {
            Event::MessageCommitted(message) => match message.role {
                // A committed answer is the message its text streamed as.
                MessageRole::Assistant => match self.open.take() {
                    Some(at) => self.messages[at] = (false, message.text.clone()),
                    None => self.messages.push((false, message.text.clone())),
                },
                // Whoever sent it, it is the user's; a message from the
                // user or a task ends a stream that was not committed.
                MessageRole::User | MessageRole::TaskNotification => {
                    self.open = None;
                    self.messages.push((true, message.text.clone()));
                }
                MessageRole::AutoContinue => self.messages.push((true, message.text.clone())),
            },
            Event::AssistantTextDelta(delta) => {
                let at = *self.open.get_or_insert_with(|| {
                    self.messages.push((false, String::new()));
                    self.messages.len() - 1
                });
                self.messages[at].1.push_str(&delta.text);
            }
            Event::ReasoningDelta(delta) => self.thoughts.push_str(&delta.text),
            Event::ToolCallRequested(_) => self.calls.push((ToolCallStatus::Pending, None)),
            Event::ToolCallStarted(identity) => {
                self.calls[index(&identity.occurrence_id)].0 = ToolCallStatus::InProgress
            }
            Event::ToolCallFinished(result) => {
                let call = &mut self.calls[index(&result.occurrence_id)];
                // Its output, the verdict on it included, is the call's.
                call.1 = Some(result.output.0.clone());
                call.0 = match result.outcome {
                    ToolOutcome::Succeeded => ToolCallStatus::Completed,
                    ToolOutcome::Failed | ToolOutcome::Denied => ToolCallStatus::Failed,
                    ToolOutcome::Cancelled | ToolOutcome::Superseded { .. } => {
                        ToolCallStatus::Cancelled
                    }
                }
            }
            Event::TurnEnded(reason) => {
                self.open = None;
                let errors = std::mem::take(&mut self.held);
                if *reason == TurnEndReason::Failed {
                    // A failed turn's errors are why it failed.
                    self.ended = Some((*reason, errors));
                } else {
                    self.ended = Some((*reason, Vec::new()));
                    self.lines.extend(errors.into_iter().map(Line::Error));
                }
            }
            Event::StateChanged(state) => self.state(*state),
            // An error in a turn waits for how the turn ends; one outside a
            // turn is shown now.
            Event::Error(error) => {
                self.open = None;
                match self.phase {
                    None | Some(SessionPhase::Idle) => {
                        self.lines.push(Line::Error(error.message.clone()))
                    }
                    _ => self.held.push(error.message.clone()),
                }
            }
            // A retried request starts its text over.
            Event::ProviderRequestSent(_) => self.open = None,
            Event::HistoryCleared(cleared) => self.lines.push(Line::Compaction(format!(
                "{} tool outputs, {} characters reclaimed",
                cleared.cleared_occurrence_ids.len(),
                cleared.recovered_chars
            ))),
            Event::SessionTitled { title } => self.title = Some(title.clone()),
            _ => {}
        }
    }

    /// The session's state as the pane's phase: a change of phase is
    /// shown, and going idle shows how the last turn ended, if one ended
    /// since; a new session has none.
    fn state(&mut self, state: SessionState) {
        use horizon_session_model::agent_model::TurnEndReason as Reason;
        if state == SessionState::Created {
            self.ended = None;
        }
        let phase = match state {
            SessionState::Running | SessionState::ToolRunning => SessionPhase::Running,
            SessionState::WaitingForApproval => SessionPhase::RequiresAction,
            _ => SessionPhase::Idle,
        };
        if self.phase == Some(phase) {
            return;
        }
        self.phase = Some(phase);
        if phase != SessionPhase::Idle {
            return;
        }
        let Some((reason, errors)) = self.ended.take() else {
            return;
        };
        if !errors.is_empty() {
            self.lines.push(Line::Error(errors.join("\n")));
        }
        self.lines.push(Line::TurnEnded(match reason {
            TurnEndReason::Completed => Reason::Completed,
            TurnEndReason::Cancelled => Reason::Cancelled,
            TurnEndReason::Failed => Reason::Failed,
            TurnEndReason::HaltedByTokenBudget => Reason::HaltedByIterationCap,
        }));
    }
}

fn index(occurrence: &OccurrenceId) -> usize {
    occurrence.0["occ-".len()..]
        .parse()
        .expect("an occurrence the steps made")
}

/// What the frame shows, read as [`Shown`] says it.
fn seen(model: &AgentModel) -> Shown {
    let mut seen = Shown {
        phase: model.frame.phase,
        title: model.title.clone(),
        ..Shown::default()
    };
    for item in &model.frame.items {
        match item {
            AgentFrameItem::Message(message) => seen.messages.push((
                message.role == horizon_session_model::agent_model::MessageRole::User,
                message.text.clone(),
            )),
            AgentFrameItem::Thought(thought) => seen.thoughts.push_str(&thought.text),
            AgentFrameItem::ToolCall(call) => seen.calls.push((call.status, call.output.clone())),
            AgentFrameItem::Error(text) => seen.lines.push(Line::Error(text.clone())),
            AgentFrameItem::TurnEnded { reason, .. } => seen.lines.push(Line::TurnEnded(*reason)),
            AgentFrameItem::Compaction(compaction) => seen
                .lines
                .push(Line::Compaction(compaction.summary.clone())),
            _ => {}
        }
    }
    seen
}

/// Whatever a session does, the pane shows each message once, with the
/// text it was committed with (or, uncommitted, the text it streamed),
/// every thought, each tool call with its last status, an error where and
/// as the session's state says it is shown, each turn's end when the
/// session goes idle, each compaction, and the session's title.
#[ephyra::test(gen = steps(), tests = 5_000)]
fn the_pane_shows_what_the_session_did(steps: Vec<Step>) -> Result<(), String> {
    let mut mapper = Mapper::new(facts());
    mapper.finish_replay();
    let mut model = AgentModel::default();
    let mut shown = Shown::default();
    for (at, event) in events(&steps).iter().enumerate() {
        for outgoing in mapper.map(&AgentWireEvent::Event(event.clone())) {
            if let Outgoing::Update(update) = outgoing {
                model.apply(AgentEvent::Update(update));
            }
        }
        shown.step(event);
        let seen = seen(&model);
        let same = (seen.messages == shown.messages)
            && (seen.thoughts == shown.thoughts)
            && (seen.calls == shown.calls)
            && (seen.lines == shown.lines)
            && (seen.phase == shown.phase)
            && (seen.title == shown.title);
        if !same {
            return Err(format!(
                "after {event:?} (event {at}):\nshown {:?} {:?} {:?} {:?} {:?} {:?}\nnot   {:?} {:?} {:?} {:?} {:?} {:?}",
                seen.messages,
                seen.thoughts,
                seen.calls,
                seen.lines,
                seen.phase,
                seen.title,
                shown.messages,
                shown.thoughts,
                shown.calls,
                shown.lines,
                shown.phase,
                shown.title,
            ));
        }
    }
    Ok(())
}

/// The occurrences asked for and those withdrawn, in order.
fn approvals(outgoing: &[Outgoing]) -> (Vec<String>, Vec<String>) {
    let mut asked = Vec::new();
    let mut withdrawn = Vec::new();
    for outgoing in outgoing {
        match outgoing {
            Outgoing::AskPermission(ask) => asked.push(ask.request.occurrence_id.0.clone()),
            Outgoing::ApprovalSettled(occurrence) => withdrawn.push(occurrence.clone()),
            Outgoing::Update(_) => {}
        }
    }
    (asked, withdrawn)
}

/// An approval is asked for as it comes, or, while history is replayed,
/// once the replay has ended and only if it is still pending; a pending
/// one is withdrawn once, when it is answered or its call finishes.
#[ephyra::test(gen = (steps(), gens::int(0usize..=30)), tests = 5_000)]
fn approvals_are_asked_while_pending_and_withdrawn_once(
    input: (Vec<Step>, usize),
) -> Result<(), String> {
    let (steps, live_from) = input;
    let events = events(&steps);
    let mut mapper = Mapper::new(facts());
    let mut outgoing = Vec::new();
    let mut pending: Vec<String> = Vec::new();
    let mut asked = Vec::new();
    let mut withdrawn = Vec::new();
    for at in 0..=events.len() {
        if at == live_from.min(events.len()) {
            outgoing.extend(
                mapper
                    .finish_replay()
                    .into_iter()
                    .map(Outgoing::AskPermission),
            );
            asked.extend(pending.iter().cloned());
        }
        let Some(event) = events.get(at) else { break };
        outgoing.extend(mapper.map(&AgentWireEvent::Event(event.clone())));
        let replaying = at < live_from;
        match event {
            Event::ApprovalRequested(request) => {
                pending.push(request.occurrence_id.0.clone());
                if !replaying {
                    asked.push(request.occurrence_id.0.clone());
                }
            }
            Event::ApprovalResolved(ApprovalResolved { occurrence_id, .. })
            | Event::ToolCallFinished(ToolCallResult { occurrence_id, .. })
                if pending.contains(&occurrence_id.0) =>
            {
                pending.retain(|held| *held != occurrence_id.0);
                withdrawn.push(occurrence_id.0.clone());
            }
            _ => {}
        }
    }
    let seen = approvals(&outgoing);
    match seen == (asked.clone(), withdrawn.clone()) {
        true => Ok(()),
        false => Err(format!("{seen:?}, not {:?}", (asked, withdrawn))),
    }
}

/// The updates of `events` from a mapper replaying them, or one mapping
/// them live.
fn updates_of(events: &[Event], live: bool) -> Vec<v2::SessionUpdate> {
    let mut mapper = Mapper::new(facts());
    if live {
        mapper.finish_replay();
    }
    (events.iter())
        .flat_map(|event| mapper.map(&AgentWireEvent::Event(event.clone())))
        .filter_map(|outgoing| match outgoing {
            Outgoing::Update(update) => Some(*update),
            _ => None,
        })
        .collect()
}

/// A replay gives what the session gave live, but for the notices, which
/// are for then and not the history; and the same events always give the
/// same updates.
#[ephyra::test(gen = steps(), tests = 5_000)]
fn a_replay_gives_what_was_given_live_but_the_notices(steps: Vec<Step>) -> Result<(), String> {
    let events = events(&steps);
    let live = updates_of(&events, true);
    let replayed = updates_of(&events, false);
    let historic: Vec<_> = (live.iter())
        .filter(|update| !matches!(update, v2::SessionUpdate::Notice(_)))
        .cloned()
        .collect();
    if replayed != historic {
        return Err(format!("replayed {replayed:?}\nlive {live:?}"));
    }
    if updates_of(&events, true) != live {
        return Err("the same events gave other updates".into());
    }
    Ok(())
}
