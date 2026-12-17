//! Builds the pane's display model from a live session's folded frame.
//!
//! The structure comes from the model's own readings of the frame (turn
//! spans, tool bursts, per-call views, the receipt aggregate) and the
//! per-tool bodies from `turns`; this module only words them for
//! [`agent_display`](crate::agent_display).
//!
//! A turn that has ended is worded once: its units are kept in
//! [`SettledUnits`], which the pane holds across re-adaptations, so a
//! session notify re-words only the turn in progress. The frame's settled
//! revision says when the kept units are stale.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::turns::{
    DiffLineKind, ToolCallBody, ToolCallView, build_tool_call_views, group_into_turns,
    humanize_duration, receipt_summary, segment_bursts, tool_call_body,
};
use crate::agent_display::chrome;
use crate::agent_display::{
    Approval, ApprovalKind, ApprovalOption, Call, CallBody, CallStatus, ComposerMode, DiffKind,
    DiffLine, Live, Message, Notice, PlanMark, PlanView, PlanViewBody, Receipt, Status, Stoppable,
    Task, Tone, Transcript, Turn, TurnPart, TurnState, Unit, UsageView,
};
use crate::agent_model::{
    AgentFrameItem, AgentModel, BackgroundTerminal, MessageRole, Permission, PlanBody,
    PlanItemStatus, SessionMessage, SessionPhase, Subagent, ToolCallIdentity, ToolCallStatus,
    ToolOutcome, TurnEnd, TurnEndReason, TurnSpan, actionable_pending_approval_identities_in,
};

/// The display model, and the identity behind each approval id it carries.
#[derive(Clone, Debug, PartialEq)]
pub struct Adapted {
    pub transcript: Transcript,
    pub approvals: HashMap<String, ToolCallIdentity>,
}

/// The units of the turns that have ended, as last worded. Held by the
/// pane and handed to every adaptation of the same session: an ended
/// turn's wording depends on its own items, settled until the frame's
/// settled revision moves, and on the approvals pending on its calls,
/// which a request or an answer elsewhere in the frame changes.
#[derive(Debug, Default)]
pub struct SettledUnits {
    revision: u64,
    /// One entry per ended turn span, in frame order.
    spans: Vec<Kept>,
}

/// An ended turn span as it was worded.
#[derive(Debug)]
struct Kept {
    /// The span's items.
    range: Range<usize>,
    /// The approvals that were pending on its calls.
    approvals: Vec<Approval>,
    /// What it reads as.
    units: Vec<Rc<Unit>>,
}

impl SettledUnits {
    /// How many ended turns are held.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.spans.len()
    }
}

/// The transcript of a session's model, with `now_ms` the wall
/// clock background tasks are aged against and `settled` the ended turns'
/// units from the previous adaptation of the same model.
pub fn adapt(
    model: &AgentModel,
    unreachable: bool,
    now_ms: u64,
    settled: &mut SettledUnits,
) -> Adapted {
    let frame = &model.frame;
    let phase = frame.phase;
    let tool_running = matches!(phase, Some(SessionPhase::Running)) && frame.tool_running();
    let pending = actionable_pending_approval_identities_in(&frame.items);
    let mut approvals = HashMap::new();
    for identity in &pending {
        approvals.insert(approval_id(identity), identity.clone());
    }
    let units = units(
        &frame.items,
        phase,
        &pending,
        settled,
        frame.settled_revision,
    );
    let composer = match pending.first() {
        Some(identity) => ComposerMode::Approval {
            id: approval_id(identity),
        },
        None if matches!(
            phase,
            Some(SessionPhase::Running | SessionPhase::Unknown | SessionPhase::Busy)
        ) =>
        {
            ComposerMode::Running
        }
        None => ComposerMode::Idle,
    };
    Adapted {
        transcript: Transcript {
            model: model_label(model),
            status: status(phase, tool_running, unreachable),
            units,
            tasks: task_lines(model, &pending, now_ms),
            composer,
            commands: model.commands.clone(),
            plan: plan_view(model),
            usage: usage_view(model),
        },
        approvals,
    }
}

pub fn unix_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

/// The plan the footer shows: the one that changed last with something
/// in it.
fn plan_view(model: &AgentModel) -> Option<PlanView> {
    let plan = (model.plans.iter()).rfind(|plan| !plan.body.is_empty())?;
    Some(match &plan.body {
        PlanBody::Items(items) => {
            let done = (items.iter())
                .filter(|item| item.status == PlanItemStatus::Completed)
                .count();
            let open = (items.iter())
                .filter(|item| {
                    matches!(
                        item.status,
                        PlanItemStatus::Pending | PlanItemStatus::InProgress
                    )
                })
                .count();
            let current = (items.iter()).find(|item| item.status == PlanItemStatus::InProgress);
            let (summary, left) = match current {
                Some(current) => (
                    format!("{} · {}", chrome::PLAN, current.content),
                    Some(chrome::left(open)),
                ),
                None if open == 0 => (format!("{} · {}", chrome::PLAN, chrome::ALL_DONE), None),
                None => (format!("{} · {done}/{}", chrome::PLAN, items.len()), None),
            };
            PlanView {
                summary,
                left,
                body: PlanViewBody::Items(
                    (items.iter())
                        .map(|item| {
                            let mark = match item.status {
                                PlanItemStatus::InProgress => PlanMark::InProgress,
                                PlanItemStatus::Completed => PlanMark::Completed,
                                PlanItemStatus::Cancelled => PlanMark::Cancelled,
                                PlanItemStatus::Pending | PlanItemStatus::Other => {
                                    PlanMark::Pending
                                }
                            };
                            (item.content.clone(), mark)
                        })
                        .collect(),
                ),
            }
        }
        PlanBody::Markdown { content, .. } => {
            // Named by its first heading, as a plan file is.
            let heading = (content.lines())
                .find_map(|line| line.trim_start().strip_prefix('#'))
                .map(|heading| heading.trim_start_matches('#').trim().to_string());
            PlanView {
                summary: match heading {
                    Some(heading) => format!("{} · {heading}", chrome::PLAN),
                    None => chrome::PLAN.to_string(),
                },
                left: None,
                body: PlanViewBody::Markdown(content.clone()),
            }
        }
        PlanBody::Other => return None,
    })
}

/// The session's context and cost, in a few words: `84k/200k (42%)`,
/// then the cost when there is one.
fn usage_view(model: &AgentModel) -> Option<UsageView> {
    let usage = model.usage.as_ref()?;
    let mut parts = Vec::new();
    let mut warning = false;
    match (usage.used, usage.size) {
        (Some(used), Some(size)) => {
            let percent = used
                .saturating_mul(100)
                .checked_div(size)
                .unwrap_or(0)
                .min(100);
            warning = percent >= 85;
            parts.push(format!(
                "{}/{} ({percent}%)",
                chrome::tokens(used),
                chrome::tokens(size)
            ));
        }
        (Some(used), None) => parts.push(format!("{} tokens used", chrome::tokens(used))),
        (None, Some(size)) => parts.push(format!("{} token limit", chrome::tokens(size))),
        (None, None) => {}
    }
    if let Some((amount, currency)) = &usage.cost {
        parts.push(chrome::cost(*amount, currency));
    }
    (!parts.is_empty()).then(|| UsageView {
        text: parts.join(" · "),
        warning,
    })
}

/// The opaque id an approval carries through the view.
fn approval_id(identity: &ToolCallIdentity) -> String {
    identity.occurrence_id.clone()
}

fn status(phase: Option<SessionPhase>, tool_running: bool, unreachable: bool) -> Status {
    if unreachable {
        return Status::Unreachable;
    }
    match phase {
        Some(SessionPhase::Running) if tool_running => Status::ToolRunning,
        Some(SessionPhase::Running | SessionPhase::Unknown | SessionPhase::Busy) => Status::Running,
        Some(SessionPhase::RequiresAction) => Status::WaitingForApproval,
        Some(SessionPhase::Terminated) => Status::Terminated,
        Some(SessionPhase::Idle) | None => Status::Idle,
    }
}

/// The background tasks' lines, each with what it asks the human to
/// approve. A child's approval rides its task's line; one whose task has no
/// line any more gets a line of its own.
fn task_lines(model: &AgentModel, pending: &[ToolCallIdentity], now_ms: u64) -> Vec<Task> {
    let task_approvals: Vec<(&str, Approval)> = model
        .frame
        .items
        .iter()
        .filter_map(|item| match item {
            AgentFrameItem::Permission(permission) if pending.contains(&permission.identity) => {
                let task = permission.task_session_id.as_deref()?;
                Some((task, approval_of(permission)))
            }
            _ => None,
        })
        .collect();
    let mut lines: Vec<Task> = model
        .subagents
        .iter()
        .map(|subagent| {
            let mut line = task_line(subagent, now_ms);
            line.approval = task_approvals
                .iter()
                .find(|(task, _)| *task == subagent.session_id)
                .map(|(_, approval)| approval.clone());
            line
        })
        .collect();
    for (task, approval) in &task_approvals {
        let shown = model
            .subagents
            .iter()
            .any(|subagent| subagent.session_id == *task);
        if !shown {
            lines.push(Task {
                description: "task".to_string(),
                elapsed: String::new(),
                activity: "waiting for approval".to_string(),
                approval: Some(approval.clone()),
                stop: None,
            });
        }
    }
    // The background terminals, as the last state listed them.
    lines.extend((model.background.iter()).map(|id| {
        let terminal = (model.terminals.iter()).find(|terminal| terminal.terminal_id == *id);
        terminal_line(id, terminal, now_ms)
    }));
    lines
}

/// The longest a terminal's command is shown on its line, in characters.
const COMMAND_SHOWN: usize = 80;

fn terminal_line(id: &str, terminal: Option<&BackgroundTerminal>, now_ms: u64) -> Task {
    let command = (terminal.and_then(|terminal| terminal.command.as_deref()))
        .and_then(|command| command.lines().find(|line| !line.trim().is_empty()))
        .map(str::trim);
    let description = match command {
        Some(command) if command.chars().count() > COMMAND_SHOWN => {
            let cut: String = command.chars().take(COMMAND_SHOWN - 1).collect();
            format!("{cut}…")
        }
        Some(command) => command.to_string(),
        None => "terminal".to_string(),
    };
    Task {
        description,
        elapsed: (terminal.map(|terminal| {
            humanize_duration(Duration::from_millis(
                now_ms.saturating_sub(terminal.seen_at_epoch_ms),
            ))
        }))
        .unwrap_or_default(),
        activity: "running".to_string(),
        approval: None,
        stop: (terminal.is_some_and(|terminal| terminal.cancellable))
            .then(|| Stoppable::Terminal(id.to_string())),
    }
}

fn task_line(subagent: &Subagent, now_ms: u64) -> Task {
    Task {
        description: subagent.title.clone().unwrap_or_else(|| "task".to_string()),
        elapsed: humanize_duration(Duration::from_millis(
            now_ms.saturating_sub(subagent.seen_at_epoch_ms),
        )),
        activity: if subagent.waiting {
            "waiting for approval"
        } else {
            "running"
        }
        .to_string(),
        approval: None,
        stop: (subagent.cancellable).then(|| Stoppable::Subagent(subagent.session_id.clone())),
    }
}

// ---------------------------------------------------------------------------
// Units
// ---------------------------------------------------------------------------

/// Every unit of the frame, in order: each turn span's units
/// ([`span_units`]), with an ended span's taken from `settled` when it was
/// worded before under the same `revision`, and kept there once worded.
fn units(
    items: &[AgentFrameItem],
    phase: Option<SessionPhase>,
    pending: &[ToolCallIdentity],
    settled: &mut SettledUnits,
    revision: u64,
) -> Vec<Rc<Unit>> {
    if settled.revision != revision {
        settled.spans.clear();
        settled.revision = revision;
    }
    let mut units = Vec::new();
    for (position, span) in group_into_turns(items).into_iter().enumerate() {
        if span.ended.is_none() {
            units.extend(
                span_units(items, &span, phase, pending)
                    .into_iter()
                    .map(Rc::new),
            );
            continue;
        }
        let range = span.start..span.end;
        let approvals = approvals_on(items, &range, pending);
        if let Some(kept) = settled.spans.get(position)
            && kept.range == range
            && kept.approvals == approvals
        {
            units.extend(kept.units.iter().cloned());
            continue;
        }
        settled.spans.truncate(position);
        let worded: Vec<Rc<Unit>> = span_units(items, &span, None, pending)
            .into_iter()
            .map(Rc::new)
            .collect();
        units.extend(worded.iter().cloned());
        settled.spans.push(Kept {
            range,
            approvals,
            units: worded,
        });
    }
    units
}

/// The approvals pending on the calls among `items[range]`, or asked there
/// for a command, as they are shown.
fn approvals_on(
    items: &[AgentFrameItem],
    range: &Range<usize>,
    pending: &[ToolCallIdentity],
) -> Vec<Approval> {
    (pending.iter())
        .filter(|identity| {
            items[range.clone()].iter().any(|item| match item {
                AgentFrameItem::ToolCall(call) => call.occurrence_id == identity.occurrence_id,
                AgentFrameItem::Permission(permission) => permission.identity == **identity,
                _ => false,
            })
        })
        .map(|identity| approval(items, identity))
        .collect()
}

/// One turn span's units. A notice that arrives before the turn's first
/// output precedes its card, and one that arrives after is in it, where it
/// came: a run of calls it came amid is before it, whole. A
/// message sent into the session after the first output closes the card
/// so far (done, without elapsed time) and starts the next one; the span's
/// end state and elapsed time go to the last card. `phase` is the
/// session's, which only the open span reads.
fn span_units(
    items: &[AgentFrameItem],
    span: &TurnSpan,
    phase: Option<SessionPhase>,
    pending: &[ToolCallIdentity],
) -> Vec<Unit> {
    let mut units = Vec::new();
    let turn_items = &items[span.start..span.end];
    let bursts = segment_bursts(turn_items);
    let running = span.ended.is_none() && phase.is_some_and(SessionPhase::indicates_turn_in_flight);
    let ended = span.ended.as_ref();
    let mut before = Vec::new();
    let mut parts = Vec::new();
    // The call views behind the last receipt in `parts`.
    let mut receipt_views = Vec::new();
    let mut started = false;
    for (index, item) in turn_items.iter().enumerate() {
        if let Some(burst) = bursts.iter().find(|burst| burst.start == index) {
            let key = span.start + burst.start;
            if let Some((receipt, views)) =
                receipt(key, &turn_items[burst.start..burst.end], ended, pending)
            {
                match parts.last_mut() {
                    Some(TurnPart::Receipt(previous)) => {
                        receipt_views.extend(views);
                        merge_receipt(previous, receipt, &receipt_views);
                    }
                    _ => {
                        receipt_views = views;
                        parts.push(TurnPart::Receipt(receipt));
                    }
                }
                started = true;
            }
        }
        match item {
            AgentFrameItem::Message(message) => match message.role {
                MessageRole::Assistant => {
                    let said = said(message);
                    started |= !said.is_empty();
                    parts.extend(said);
                }
                MessageRole::User => {
                    if started {
                        units.append(&mut before);
                        units.push(Unit::Turn(Turn {
                            state: TurnState::Done,
                            parts: std::mem::take(&mut parts),
                            elapsed: None,
                            live: None,
                        }));
                        started = false;
                    }
                    before.push(Unit::User(Message {
                        text: message.text.clone(),
                        attachments: message.attachments.clone(),
                    }));
                }
            },
            AgentFrameItem::SessionMessage(message) => {
                if !message.text.is_empty() {
                    parts.push(TurnPart::Text(session_message_text(message)));
                    started = true;
                }
            }
            AgentFrameItem::Thought(_) => started = true,
            item => match started {
                true => parts.extend(notice(item).map(TurnPart::Notice)),
                false => before.extend(notice(item).map(Unit::Notice)),
            },
        }
    }
    let thinking = matches!(turn_items.last(), Some(AgentFrameItem::Thought(_)))
        || !parts.iter().any(|part| matches!(part, TurnPart::Text(_)));
    // An approval for a command no call of the turn carries.
    let asked = (turn_items.iter()).find_map(|item| match item {
        AgentFrameItem::Permission(permission)
            if pending.contains(&permission.identity)
                && !turn_items.iter().any(|item| {
                    matches!(item, AgentFrameItem::ToolCall(call)
                        if call.occurrence_id == permission.identity.occurrence_id)
                }) =>
        {
            Some(approval_of(permission))
        }
        _ => None,
    });
    let live = running.then(|| match (live(&parts, thinking, asked), phase) {
        // An approval asked is still to be answered.
        (live @ Live::Approving(_), _) => live,
        (_, Some(SessionPhase::Unknown)) => Live::Unknown,
        (_, Some(SessionPhase::Busy)) => Live::Busy,
        (live, _) => live,
    });
    let state = match &span.ended {
        Some(end) => turn_state(end.reason),
        None if running => TurnState::Running,
        None => TurnState::Done,
    };
    let failed_end = !matches!(state, TurnState::Done | TurnState::Running);
    units.extend(before);
    if started || running || failed_end {
        units.push(Unit::Turn(Turn {
            state,
            parts,
            elapsed: span
                .ended
                .as_ref()
                .map(|end| humanize_duration(end.elapsed)),
            live,
        }));
    }
    units
}

/// What a turn in progress with `parts` does now: answering an approval
/// one of its calls waits on comes first, then the last call in flight,
/// then `thinking` (a thought streaming, or nothing said yet).
fn live(parts: &[TurnPart], thinking: bool, asked: Option<Approval>) -> Live {
    let calls = || {
        (parts.iter())
            .filter_map(|part| match part {
                TurnPart::Receipt(receipt) => Some(&receipt.calls),
                TurnPart::Text(_) | TurnPart::Images(_) | TurnPart::Notice(_) => None,
            })
            .flatten()
    };
    if let Some(approval) = calls().find_map(|call| call.approval.clone()).or(asked) {
        return Live::Approving(approval);
    }
    if let Some(call) = calls().rfind(|call| call.status == CallStatus::Running) {
        return Live::Calling(call.title.clone());
    }
    match thinking {
        true => Live::Thinking,
        false => Live::Working,
    }
}

fn turn_state(reason: TurnEndReason) -> TurnState {
    match reason {
        // An end of no known reason says only how long it took.
        TurnEndReason::Completed | TurnEndReason::Unrecognized => TurnState::Done,
        TurnEndReason::Cancelled => TurnState::Stopped,
        TurnEndReason::Failed => TurnState::Failed,
        TurnEndReason::HaltedByIterationCap => TurnState::RequestLimit,
        TurnEndReason::MaxTokens => TurnState::TokenLimit,
        TurnEndReason::Refusal => TurnState::Refused,
    }
}

/// A message between sessions as the card's text: a line naming the
/// other session, after an arrow that says which way it went, above what
/// it says.
fn session_message_text(message: &SessionMessage) -> String {
    let arrow = if message.outgoing { "→" } else { "←" };
    let peer = (message.peer_title.as_deref())
        .or(message.peer())
        .unwrap_or("another session");
    format!("{arrow} {peer}\n\n{}", message.text)
}

/// The line a system item reads as; `None` for an item that is not one.
fn notice(item: &AgentFrameItem) -> Option<Notice> {
    let (tone, text) = match item {
        AgentFrameItem::Error(text) | AgentFrameItem::Exited(text) => (Tone::Danger, text.clone()),
        AgentFrameItem::Notice(notice) => (
            if notice.warning {
                Tone::Warning
            } else {
                Tone::Muted
            },
            notice.text.clone(),
        ),
        // Its summary is what the model is sent in the history's place,
        // pages long: the line says only that it happened.
        AgentFrameItem::Compaction(_) => (Tone::Muted, "History compacted".to_string()),
        _ => return None,
    };
    Some(Notice { tone, text })
}

// ---------------------------------------------------------------------------
// Receipts and calls
// ---------------------------------------------------------------------------

/// One burst as a receipt, with the call views it was built from; `None`
/// when it holds no call to show.
fn receipt(
    key: usize,
    items: &[AgentFrameItem],
    ended: Option<&TurnEnd>,
    pending: &[ToolCallIdentity],
) -> Option<(Receipt, Vec<ToolCallView>)> {
    let views: Vec<ToolCallView> = build_tool_call_views(items);
    if views.is_empty() {
        return None;
    }
    let calls: Vec<Call> = views
        .iter()
        .map(|view| call(items, view, ended, pending))
        .collect();
    let receipt = Receipt {
        key,
        summary: receipt_summary(&views),
        calls,
    };
    Some((receipt, views))
}

/// Appends `next`'s calls to `receipt`, which keeps its key, and
/// summarizes `views`, every call view behind both.
fn merge_receipt(receipt: &mut Receipt, next: Receipt, views: &[ToolCallView]) {
    receipt.calls.extend(next.calls);
    receipt.summary = receipt_summary(views);
}

/// What an agent's message says, in its order: its text, cut where an
/// image is, and its images, those with no text between them together.
fn said(message: &crate::agent_model::Message) -> Vec<TurnPart> {
    let mut parts = Vec::new();
    let mut from = 0;
    for picture in &message.pictures {
        // (Where a message's text was written again shorter, the images
        // past its end follow it.)
        let to = picture.after.clamp(from, message.text.len());
        let text = message.text.get(from..to).unwrap_or_default();
        if !text.trim().is_empty() {
            parts.push(TurnPart::Text(text.to_string()));
        }
        from = to;
        match parts.last_mut() {
            Some(TurnPart::Images(images)) => images.push(picture.url.clone()),
            _ => parts.push(TurnPart::Images(vec![picture.url.clone()])),
        }
    }
    let rest = message.text.get(from..).unwrap_or_default();
    if !rest.trim().is_empty() || (parts.is_empty() && !rest.is_empty()) {
        parts.push(TurnPart::Text(rest.to_string()));
    }
    parts
}

/// A call as its receipt shows it. One its turn left without a final
/// status is cancelled only when the turn's idle state reported the work
/// going on in the background, and it was not part of it (ACP: nothing is
/// abandoned when `background` is not reported).
fn call(
    items: &[AgentFrameItem],
    view: &ToolCallView,
    ended: Option<&TurnEnd>,
    pending: &[ToolCallIdentity],
) -> Call {
    let item = match items.get(view.request_index) {
        Some(AgentFrameItem::ToolCall(call)) => Some(call),
        _ => None,
    };
    let paused = item.is_some_and(|call| call.status == ToolCallStatus::Paused);
    let abandoned = match (ended.and_then(|end| end.background.as_ref()), item) {
        (Some(background), Some(call)) => !background.runs(call),
        _ => false,
    };
    let status = match &view.outcome {
        None if abandoned => CallStatus::Cancelled,
        None if paused => CallStatus::Paused,
        None if ended.is_some() => CallStatus::Unfinished,
        None => CallStatus::Running,
        Some(ToolOutcome::Succeeded) => CallStatus::Done,
        Some(ToolOutcome::Failed) => CallStatus::Failed,
        Some(ToolOutcome::Denied) => CallStatus::Denied,
        Some(ToolOutcome::Cancelled) => CallStatus::Cancelled,
    };
    let identity = view.identity();
    let approval = pending
        .contains(&identity)
        .then(|| approval(items, &identity));
    Call {
        title: view.title.clone(),
        status,
        body: body(items, view),
        images: (item.iter())
            .flat_map(|call| &call.content)
            .filter_map(|content| match content {
                crate::agent_model::ToolContent::Image(image) => Some(image.clone()),
                _ => None,
            })
            .collect(),
        approval,
    }
}

/// The approval pending for `identity`, as the request among `items` asks
/// it.
fn approval(items: &[AgentFrameItem], identity: &ToolCallIdentity) -> Approval {
    let asked = items.iter().rev().find_map(|item| match item {
        AgentFrameItem::Permission(permission) if &permission.identity == identity => {
            Some(permission)
        }
        _ => None,
    });
    match asked {
        Some(permission) => approval_of(permission),
        None => Approval {
            id: approval_id(identity),
            ..Approval::default()
        },
    }
}

/// A permission request as its approval shows it: why, the command it
/// would run, and the answers it offers.
fn approval_of(permission: &Permission) -> Approval {
    Approval {
        id: approval_id(&permission.identity),
        reason: permission.reason.clone(),
        command: (permission.command.as_ref())
            .map(|asked| (asked.command.clone(), asked.cwd.clone())),
        options: (permission.options.iter())
            .map(|option| ApprovalOption {
                id: option.id.clone(),
                name: option.name.clone(),
                kind: match option.kind {
                    kind if kind.allows() => ApprovalKind::Allow,
                    kind if kind.rejects() => ApprovalKind::Reject,
                    _ => ApprovalKind::Other,
                },
            })
            .collect(),
    }
}

/// A finished call's body.
fn body(items: &[AgentFrameItem], view: &ToolCallView) -> Option<CallBody> {
    if !view.finished() {
        return None;
    }
    let body = match tool_call_body(items, view)? {
        ToolCallBody::Diff { lines, omitted } => {
            let mut lines: Vec<DiffLine> = lines
                .into_iter()
                .map(|line| DiffLine {
                    kind: match line.kind {
                        DiffLineKind::Context => DiffKind::Context,
                        DiffLineKind::Added => DiffKind::Added,
                        DiffLineKind::Removed => DiffKind::Removed,
                    },
                    text: line.text,
                })
                .collect();
            if omitted > 0 {
                lines.push(DiffLine {
                    kind: DiffKind::Context,
                    text: chrome::more_lines(omitted),
                });
            }
            CallBody::Diff(lines)
        }
        ToolCallBody::Output { lines, omitted } | ToolCallBody::Raw { lines, omitted } => {
            CallBody::Output { lines, omitted }
        }
        ToolCallBody::Text(text) => CallBody::Text(text),
    };
    let empty = match &body {
        CallBody::Diff(lines) => lines.is_empty(),
        CallBody::Output { lines, omitted } => lines.is_empty() && *omitted == 0,
        CallBody::Text(text) => text.is_empty(),
    };
    (!empty).then_some(body)
}

/// The composer chip's label: the session's model, and the effort its
/// requests send when its model takes one (`model · high`).
fn model_label(model: &AgentModel) -> String {
    let name = (model.selection.as_ref()).map(|selection| selection.model.clone());
    match (name, &model.effort) {
        (Some(name), Some(effort)) => format!("{name} · {}", effort.current.name),
        (Some(name), None) => name,
        (None, _) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::super::turns::test_support::{
        approval_requested, assistant_delta, edit_result, reasoning_delta, task_approval_requested,
        tool_finished, tool_requested, user_message,
    };
    use super::*;
    use crate::agent_model::{
        AgentFrameItem, Compaction, ModelSelection, Notice, SessionPhase, Subagent,
    };

    fn turn_end(reason: TurnEndReason) -> AgentFrameItem {
        AgentFrameItem::TurnEnded {
            reason,
            elapsed: Duration::from_secs(48),
            background: Some(Default::default()),
        }
    }

    fn model(phase: SessionPhase, items: Vec<AgentFrameItem>) -> AgentModel {
        let mut model = AgentModel::default();
        model.frame.phase = Some(phase);
        model.frame.items = items;
        model
    }

    /// A fresh adaptation: nothing settled from before.
    fn adapt(model: &AgentModel, unreachable: bool, now_ms: u64) -> Adapted {
        super::adapt(model, unreachable, now_ms, &mut SettledUnits::default())
    }

    /// Whatever the session received, adapting with the turns kept from
    /// the adaptations before gives what adapting afresh gives: the fold's
    /// settled revision moves whenever a kept turn would be out of date.
    #[ephyra::test(gen = crate::agent_model::properties::steps(), tests = 2_000)]
    fn an_adaptation_with_the_kept_turns_is_a_fresh_one(
        steps: Vec<crate::agent_model::properties::Step>,
    ) -> Result<(), String> {
        let mut model = AgentModel::default();
        let mut settled = SettledUnits::default();
        for (at, step) in steps.iter().enumerate() {
            step.apply(&mut model);
            let kept = super::adapt(&model, false, 0, &mut settled);
            let fresh = adapt(&model, false, 0);
            if kept != fresh {
                return Err(format!(
                    "after {step:?} (step {at}): {kept:?}, not {fresh:?}"
                ));
            }
        }
        Ok(())
    }

    /// One asked-and-answered turn's items: the ask, a command that ran,
    /// and the answer.
    fn exchange(turn: usize, items: &mut Vec<AgentFrameItem>) {
        items.push(user_message(&format!("ask {turn}")));
        items.push(tool_finished(
            &format!("call-{turn}"),
            "bash",
            json!({"command": format!("ls {turn}")}),
            bash_output(&format!("out {turn}\n"), 0),
        ));
        items.push(assistant_delta(&format!("done {turn}")));
    }

    fn turns(transcript: &Transcript) -> Vec<&Turn> {
        transcript
            .units
            .iter()
            .filter_map(|unit| match unit.as_ref() {
                Unit::Turn(turn) => Some(turn),
                _ => None,
            })
            .collect()
    }

    /// The units as owned values, for comparison against literals.
    fn plain(transcript: &Transcript) -> Vec<Unit> {
        transcript
            .units
            .iter()
            .map(|unit| unit.as_ref().clone())
            .collect()
    }

    fn receipts(turn: &Turn) -> Vec<&Receipt> {
        turn.parts
            .iter()
            .filter_map(|part| match part {
                TurnPart::Receipt(receipt) => Some(receipt),
                _ => None,
            })
            .collect()
    }

    fn bash_output(output: &str, exit_code: i64) -> serde_json::Value {
        json!({"exit_code": exit_code, "output": output, "termination": "exited", "output_file": null, "truncated": false})
    }

    #[test]
    fn a_finished_exchange_is_a_message_and_one_done_turn() {
        let adapted = adapt(
            &model(
                SessionPhase::Idle,
                vec![
                    user_message("fix it"),
                    tool_finished(
                        "r1",
                        "fs_read",
                        json!({"path": "src/a.rs"}),
                        json!({"content": "x", "start_line": 1, "end_line": 1, "total_lines": 1}),
                    ),
                    assistant_delta("done"),
                    turn_end(TurnEndReason::Completed),
                ],
            ),
            false,
            0,
        );
        let transcript = &adapted.transcript;
        assert_eq!(
            *transcript.units[0],
            Unit::User(Message {
                text: "fix it".to_string(),
                attachments: Vec::new(),
            })
        );
        let turns = turns(transcript);
        assert_eq!(turns.len(), 1);
        let turn = turns[0];
        assert_eq!(turn.state, TurnState::Done);
        assert_eq!(turn.elapsed.as_deref(), Some("48s"));
        let receipt = receipts(turn)[0];
        assert_eq!(receipt.summary, "Read 1 file");
        assert_eq!(turn.live, None);
        assert_eq!(receipt.calls[0].title, "Read src/a.rs");
        assert_eq!(receipt.calls[0].status, CallStatus::Done);
        assert_eq!(turn.parts[1], TurnPart::Text("done".to_string()));
        assert_eq!(transcript.status, Status::Idle);
        assert_eq!(transcript.composer, ComposerMode::Idle);
        assert!(adapted.approvals.is_empty());
    }

    #[test]
    fn a_message_after_the_first_output_starts_a_new_card() {
        let adapted = adapt(
            &model(
                SessionPhase::Idle,
                vec![
                    assistant_delta("initialized"),
                    user_message("q"),
                    assistant_delta("a"),
                    turn_end(TurnEndReason::Completed),
                ],
            ),
            false,
            0,
        );
        assert_eq!(
            plain(&adapted.transcript),
            vec![
                Unit::Turn(Turn {
                    state: TurnState::Done,
                    parts: vec![TurnPart::Text("initialized".to_string())],
                    elapsed: None,
                    live: None,
                }),
                Unit::User(Message {
                    text: "q".to_string(),
                    attachments: Vec::new(),
                }),
                Unit::Turn(Turn {
                    state: TurnState::Done,
                    parts: vec![TurnPart::Text("a".to_string())],
                    elapsed: Some("48s".to_string()),
                    live: None,
                }),
            ]
        );
    }

    #[test]
    fn a_receipt_has_its_calls_status_and_body_and_fails_with_one() {
        let items = vec![
            user_message("go"),
            tool_finished(
                "e1",
                "fs_edit",
                json!({"edits": [{"path": "a.rs", "old_string": "a", "new_string": "b"}]}),
                edit_result("a.rs"),
            ),
            tool_finished(
                "e2",
                "fs_edit",
                json!({"edits": [{"path": "b.rs", "old_string": "a", "new_string": "b"}]}),
                edit_result("b.rs"),
            ),
            tool_finished(
                "b1",
                "bash",
                json!({"command": "cargo test\n--quiet"}),
                bash_output("ok", 0),
            ),
            tool_finished(
                "b2",
                "bash",
                json!({"command": "cargo clippy"}),
                json!({"is_error": true}),
            ),
            tool_finished(
                "g1",
                "fs_grep",
                json!({"base_path": ".", "pattern": "font_size"}),
                json!({"returned_count": 3, "matches": [], "truncated": false}),
            ),
            assistant_delta("summary"),
            turn_end(TurnEndReason::Completed),
        ];
        let adapted = adapt(&model(SessionPhase::Idle, items), false, 0);
        let turn = turns(&adapted.transcript)[0];
        let receipt = receipts(turn)[0];
        let statuses: Vec<CallStatus> = receipt.calls.iter().map(|call| call.status).collect();
        assert_eq!(
            statuses,
            [
                CallStatus::Done,
                CallStatus::Done,
                CallStatus::Done,
                CallStatus::Failed,
                CallStatus::Done,
            ]
        );
        std::assert_matches!(
            &receipt.calls[0].body,
            Some(CallBody::Diff(lines)) if lines.iter().any(|line| line.kind == DiffKind::Added));
        std::assert_matches!(
            &receipt.calls[2].body,
            Some(CallBody::Output { lines, omitted: 0 }) if lines == &["ok".to_string()]);
        std::assert_matches!(&receipt.calls[4].body, Some(CallBody::Text(_)));
    }

    #[test]
    fn consecutive_receipts_merge_into_the_first() {
        let run = |id: &str, command: &str| {
            tool_finished(
                id,
                "bash",
                json!({ "command": command }),
                bash_output("ok", 0),
            )
        };
        let items = vec![
            user_message("go"),
            run("b1", "ls"),
            run("b2", "pwd"),
            assistant_delta(""),
            tool_finished(
                "g1",
                "fs_grep",
                json!({"base_path": ".", "pattern": "x"}),
                json!({"returned_count": 1, "matches": [], "truncated": false}),
            ),
            assistant_delta(""),
            run("b3", "make"),
            assistant_delta("between"),
            run("b4", "date"),
            assistant_delta("after"),
            turn_end(TurnEndReason::Completed),
        ];
        let adapted = adapt(&model(SessionPhase::Idle, items), false, 0);
        let turn = turns(&adapted.transcript)[0];
        let receipts = receipts(turn);
        assert_eq!(receipts.len(), 2);
        let merged = receipts[0];
        assert_eq!(merged.key, 1);
        assert_eq!(merged.summary, "Ran 3 commands · 1 search");
        let titles: Vec<String> = merged.calls.iter().map(|call| call.title.clone()).collect();
        assert_eq!(
            titles,
            ["Run ls", "Run pwd", "Search x", "Run make"].map(str::to_string)
        );
        assert_eq!(receipts[1].key, 8);
        assert_eq!(receipts[1].summary, "Ran 1 command");
        std::assert_matches!(turn.parts[0], TurnPart::Receipt(_));
        assert_eq!(turn.parts[1], TurnPart::Text("between".to_string()));
        std::assert_matches!(turn.parts[2], TurnPart::Receipt(_));
        assert_eq!(turn.parts[3], TurnPart::Text("after".to_string()));
    }

    #[test]
    fn a_notice_among_calls_is_after_those_before_it() {
        let run = |id: &str| {
            let input = json!({ "command": "ls" });
            tool_finished(id, "bash", input, bash_output("ok", 0))
        };
        let notice = AgentFrameItem::Notice(Notice {
            warning: true,
            text: "noted".to_string(),
        });
        let compaction = AgentFrameItem::Compaction(Compaction {
            id: "c1".to_string(),
            summary: String::new(),
        });
        let items = vec![
            user_message("go"),
            run("b1"),
            notice,
            run("b2"),
            compaction,
            run("b3"),
            turn_end(TurnEndReason::Completed),
        ];
        let adapted = adapt(&model(SessionPhase::Idle, items), false, 0);
        let parts: Vec<&str> = (turns(&adapted.transcript)[0].parts.iter())
            .map(|part| match part {
                TurnPart::Receipt(receipt) => receipt.summary.as_str(),
                TurnPart::Notice(notice) => notice.text.as_str(),
                part => panic!("{part:?}"),
            })
            .collect();
        // A run of calls is one line, before what came amid it; a
        // compaction ends the run.
        assert_eq!(
            parts,
            [
                "Ran 2 commands",
                "noted",
                "History compacted",
                "Ran 1 command"
            ]
        );
    }

    #[test]
    fn a_pending_approval_rides_its_call_and_the_composer() {
        let items = vec![
            user_message("write it"),
            tool_requested(
                "w1",
                "fs_write",
                json!({"path": "~/.config/x.toml", "content": "a = 1"}),
            ),
            approval_requested("w1"),
        ];
        let adapted = adapt(&model(SessionPhase::RequiresAction, items), false, 0);
        let transcript = &adapted.transcript;
        assert_eq!(transcript.status, Status::WaitingForApproval);
        let turn = turns(transcript)[0];
        assert_eq!(turn.state, TurnState::Running);
        let receipt = receipts(turn)[0];
        let call = &receipt.calls[0];
        assert_eq!(call.title, "Write ~/.config/x.toml");
        assert_eq!(call.status, CallStatus::Running);
        let approval = call
            .approval
            .as_ref()
            .expect("the call carries its approval");
        assert_eq!(approval.reason, "writes a file");
        assert_eq!(
            transcript.composer,
            ComposerMode::Approval {
                id: approval.id.clone()
            }
        );
        let identity = &adapted.approvals[&approval.id];
        assert_eq!(identity.occurrence_id, "w1");
        // What the turn waits on is what it shows it does.
        assert_eq!(turn.live, Some(Live::Approving(approval.clone())));
    }

    #[test]
    fn a_running_turn_thinks_until_text_arrives_or_while_a_thought_streams() {
        let thinking = adapt(
            &model(
                SessionPhase::Running,
                vec![user_message("q"), reasoning_delta("hmm")],
            ),
            false,
            0,
        );
        let turn = turns(&thinking.transcript)[0];
        assert_eq!(turn.parts, vec![]);
        assert_eq!(turn.live, Some(Live::Thinking));
        assert_eq!(thinking.transcript.composer, ComposerMode::Running);

        let answering = adapt(
            &model(
                SessionPhase::Running,
                vec![
                    user_message("q"),
                    reasoning_delta("hmm"),
                    assistant_delta("a"),
                ],
            ),
            false,
            0,
        );
        let turn = turns(&answering.transcript)[0];
        assert_eq!(turn.parts, vec![TurnPart::Text("a".to_string())]);
        assert_eq!(turn.live, Some(Live::Working));

        let thinking_again = adapt(
            &model(
                SessionPhase::Running,
                vec![
                    user_message("q"),
                    assistant_delta("a"),
                    reasoning_delta("then"),
                ],
            ),
            false,
            0,
        );
        let turn = turns(&thinking_again.transcript)[0];
        assert_eq!(turn.parts, vec![TurnPart::Text("a".to_string())]);
        assert_eq!(turn.live, Some(Live::Thinking));

        let waiting = adapt(
            &model(SessionPhase::Running, vec![user_message("q")]),
            false,
            0,
        );
        let turn = turns(&waiting.transcript)[0];
        assert_eq!(turn.state, TurnState::Running);
        assert_eq!(turn.parts, vec![]);
        assert_eq!(turn.live, Some(Live::Thinking));
    }

    /// From a turn's first call to the text that follows its last, what it
    /// does now is the call in flight, or the thinking between two.
    #[test]
    fn a_running_turn_does_its_call_in_flight_and_thinks_between_calls() {
        let mut items = vec![user_message("q")];
        let live = |items: &[AgentFrameItem]| {
            let adapted = adapt(&model(SessionPhase::Running, items.to_vec()), false, 0);
            turns(&adapted.transcript)[0].live.clone()
        };
        items.push(tool_requested("r1", "fs_read", json!({"path": "a.rs"})));
        assert_eq!(live(&items), Some(Live::Calling("Read a.rs".to_string())));
        items.pop();
        items.push(tool_finished(
            "r1",
            "fs_read",
            json!({"path": "a.rs"}),
            json!({"content": "x", "start_line": 1, "end_line": 1, "total_lines": 1}),
        ));
        assert_eq!(live(&items), Some(Live::Thinking));
        items.push(reasoning_delta("next"));
        assert_eq!(live(&items), Some(Live::Thinking));
        items.push(assistant_delta("read it"));
        assert_eq!(live(&items), Some(Live::Working));
    }

    #[test]
    fn turn_end_reasons_map_to_turn_states() {
        for (reason, state) in [
            (TurnEndReason::Completed, TurnState::Done),
            (TurnEndReason::Cancelled, TurnState::Stopped),
            (TurnEndReason::Failed, TurnState::Failed),
            (TurnEndReason::HaltedByIterationCap, TurnState::RequestLimit),
            (TurnEndReason::MaxTokens, TurnState::TokenLimit),
            (TurnEndReason::Refusal, TurnState::Refused),
            // How it ended is not known: it reads as done, with its time.
            (TurnEndReason::Unrecognized, TurnState::Done),
        ] {
            let adapted = adapt(
                &model(
                    SessionPhase::Idle,
                    vec![user_message("q"), assistant_delta("a"), turn_end(reason)],
                ),
                false,
                0,
            );
            assert_eq!(turns(&adapted.transcript)[0].state, state, "{reason:?}");
        }
    }

    #[test]
    fn system_items_read_as_notices_before_the_turn_or_in_it_where_they_came() {
        let items = vec![
            user_message("q"),
            AgentFrameItem::Notice(Notice {
                warning: true,
                text: "Provider rate limited (attempt 2, retrying in 2s)".to_string(),
            }),
            assistant_delta("a"),
            AgentFrameItem::Compaction(Compaction {
                id: "c1".to_string(),
                summary: "## Goal\nWhat the model is sent in the place of the history".to_string(),
            }),
            assistant_delta("b"),
            AgentFrameItem::Error("boom".to_string()),
            turn_end(TurnEndReason::Failed),
            AgentFrameItem::Exited("gone".to_string()),
        ];
        let adapted = adapt(&model(SessionPhase::Terminated, items), false, 0);
        let line = |notice: &crate::agent_display::Notice| (notice.tone, notice.text.clone());
        let units = &adapted.transcript.units;
        let outside: Vec<_> = (units.iter())
            .map(|unit| match unit.as_ref() {
                Unit::Notice(notice) => Some(line(notice)),
                _ => None,
            })
            .collect();
        assert_eq!(
            outside,
            [
                None,
                Some((
                    Tone::Warning,
                    "Provider rate limited (attempt 2, retrying in 2s)".to_string()
                )),
                None,
                Some((Tone::Danger, "gone".to_string())),
            ]
        );
        let within: Vec<_> = (turns(&adapted.transcript)[0].parts.iter())
            .map(|part| match part {
                TurnPart::Notice(notice) => Some(line(notice)),
                _ => None,
            })
            .collect();
        assert_eq!(
            within,
            [
                None,
                Some((Tone::Muted, "History compacted".to_string())),
                None,
                Some((Tone::Danger, "boom".to_string())),
            ]
        );
        assert_eq!(adapted.transcript.status, Status::Terminated);
    }

    #[test]
    fn ended_turns_are_worded_once_and_kept_across_adaptations() {
        let mut items = Vec::new();
        for turn in 0..3 {
            exchange(turn, &mut items);
            items.push(turn_end(TurnEndReason::Completed));
        }
        exchange(3, &mut items);
        let mut model = model(SessionPhase::Running, items);
        let mut settled = SettledUnits::default();

        let first = super::adapt(&model, false, 0, &mut settled);
        assert_eq!(first, adapt(&model, false, 0));
        assert_eq!(settled.len(), 3, "one entry per ended turn");
        let worded: Vec<Rc<Unit>> = (settled.spans.iter())
            .flat_map(|kept| kept.units.iter().cloned())
            .collect();

        // The open turn grows: the ended turns are not worded again, and
        // the result still matches a fresh adaptation.
        model.frame.items.push(assistant_delta("and more"));
        let again = super::adapt(&model, false, 0, &mut settled);
        assert_eq!(again, adapt(&model, false, 0));
        assert_eq!(settled.len(), 3);
        let kept = (settled.spans.iter()).flat_map(|kept| kept.units.iter());
        assert!(
            kept.zip(&worded)
                .all(|(kept, worded)| Rc::ptr_eq(kept, worded))
        );
        assert_ne!(first.transcript.units, again.transcript.units);

        // The open turn ends: it joins the settled ones.
        model.frame.items.push(turn_end(TurnEndReason::Completed));
        model.frame.phase = Some(SessionPhase::Idle);
        let ended = super::adapt(&model, false, 0, &mut settled);
        assert_eq!(ended, adapt(&model, false, 0));
        assert_eq!(settled.len(), 4);
    }

    /// Not a check: a measurement of what one adaptation of a long session
    /// costs, fresh against kept. Run it by hand with `--run-ignored all`
    /// and `--nocapture`.
    #[test]
    #[ignore = "a timing, printed for the reader; not a check"]
    fn adaptation_cost_of_a_long_session() {
        let mut items = Vec::new();
        for turn in 0..400 {
            items.push(user_message(&format!("ask {turn}")));
            for call in 0..3 {
                let id = format!("call-{turn}-{call}");
                items.push(tool_finished(
                    &id,
                    "fs_edit",
                    json!({"path": "/repo/src/lib.rs", "edits": [{"old_string": "fn old() {}\n".repeat(20), "new_string": "fn new() {}\n".repeat(20)}]}),
                    edit_result("/repo/src/lib.rs"),
                ));
                items.push(tool_finished(
                    &format!("{id}-run"),
                    "bash",
                    json!({"command": "cargo test"}),
                    bash_output(&"test result: ok\n".repeat(40), 0),
                ));
            }
            items.push(assistant_delta(&"Done with this step. ".repeat(30)));
            items.push(turn_end(TurnEndReason::Completed));
        }
        items.push(user_message("one more"));
        items.push(assistant_delta("Working"));
        let model = model(SessionPhase::Running, items);

        let rounds = 20;
        let started = std::time::Instant::now();
        for _ in 0..rounds {
            adapt(&model, false, 0);
        }
        let fresh = started.elapsed() / rounds;

        let mut settled = SettledUnits::default();
        super::adapt(&model, false, 0, &mut settled);
        let started = std::time::Instant::now();
        for _ in 0..rounds {
            super::adapt(&model, false, 0, &mut settled);
        }
        let kept = started.elapsed() / rounds;
        println!(
            "{} items, {} units: fresh {fresh:?} per adaptation, with kept ended turns {kept:?}",
            model.frame.items.len(),
            adapt(&model, false, 0).transcript.units.len()
        );
    }

    #[test]
    fn a_moved_settled_revision_rewords_the_ended_turns() {
        let mut items = Vec::new();
        exchange(0, &mut items);
        items.push(turn_end(TurnEndReason::Completed));
        let mut model = model(SessionPhase::Idle, items);
        let mut settled = SettledUnits::default();
        let before = super::adapt(&model, false, 0, &mut settled);

        // A settled item changes without the revision moving: the kept
        // wording is what shows, which is exactly why the fold moves the
        // revision on such a change.
        if let AgentFrameItem::Message(message) = &mut model.frame.items[0] {
            message.text = "edited ask".to_string();
        }
        assert_eq!(
            super::adapt(&model, false, 0, &mut settled),
            before,
            "an unmoved revision keeps the ended turn's wording"
        );
        model.frame.settled_revision += 1;
        let after = super::adapt(&model, false, 0, &mut settled);
        assert_eq!(after, adapt(&model, false, 0));
        assert_ne!(after, before);
        assert_eq!(settled.len(), 1);
    }

    /// A `task` child's approval rides its task's line and the composer, and stays answerable after
    /// the requester's own turn has ended: it waits on the child.
    #[test]
    fn a_task_childs_approval_rides_its_task_line_across_the_requesters_turns() {
        let child = uuid::Uuid::new_v4();
        let mut session = model(
            SessionPhase::Idle,
            vec![
                user_message("look into it"),
                turn_end(TurnEndReason::Completed),
                task_approval_requested(&child.to_string(), "occ-child"),
            ],
        );
        session.subagents.push(Subagent {
            session_id: child.to_string(),
            title: Some("map the module".to_string()),
            waiting: true,
            cancellable: false,
            seen_at_epoch_ms: 0,
        });
        let adapted = adapt(&session, false, 0);
        let task = &adapted.transcript.tasks[0];
        let approval = task.approval.as_ref().expect("the task line carries it");
        assert_eq!(approval.reason, "reads outside the workspace");
        assert_eq!(
            adapted.transcript.composer,
            ComposerMode::Approval {
                id: approval.id.clone()
            }
        );
        assert_eq!(adapted.approvals[&approval.id].occurrence_id, "occ-child");

        // A line of its own when its task has none.
        session.subagents.clear();
        let adapted = adapt(&session, false, 0);
        assert!(adapted.transcript.tasks[0].approval.is_some());
    }

    #[test]
    fn the_model_tasks_and_reachability_come_from_the_session() {
        let mut session = model(SessionPhase::Idle, vec![]);
        session.selection = Some(ModelSelection {
            model: "gpt-x".to_string(),
        });
        session.subagents.push(Subagent {
            session_id: "child-1".to_string(),
            title: Some("cargo build".to_string()),
            waiting: false,
            cancellable: true,
            seen_at_epoch_ms: 1_000,
        });
        let high = crate::agent_model::Choice {
            value: "high".to_string(),
            name: "high".to_string(),
        };
        session.effort = Some(crate::agent_model::EffortSelection {
            config_id: "effort".to_string(),
            current: high.clone(),
            choices: vec![high],
        });
        let adapted = adapt(&session, true, 64_000);
        assert_eq!(adapted.transcript.model, "gpt-x · high");
        assert_eq!(adapted.transcript.status, Status::Unreachable);
        assert_eq!(
            adapted.transcript.tasks,
            vec![Task {
                description: "cargo build".to_string(),
                elapsed: "1m 03s".to_string(),
                activity: "running".to_string(),
                approval: None,
                stop: Some(Stoppable::Subagent("child-1".to_string())),
            }]
        );
        assert_eq!(adapt(&AgentModel::default(), false, 0).transcript.model, "");
    }

    #[test]
    fn a_listed_terminal_has_a_line_that_stops_it_while_it_can_be_stopped() {
        let mut session = AgentModel::default();
        let long = format!("cargo watch -x '{}'\nsecond line", "test ".repeat(30));
        session.terminals = vec![
            BackgroundTerminal {
                terminal_id: "job_1".to_string(),
                command: Some(long),
                cancellable: true,
                seen_at_epoch_ms: 1_000,
            },
            BackgroundTerminal {
                terminal_id: "job_2".to_string(),
                command: Some("make".to_string()),
                cancellable: false,
                seen_at_epoch_ms: 1_000,
            },
        ];
        // Only what the last state listed is shown.
        session.background = vec!["job_1".to_string()];
        let tasks = adapt(&session, false, 6_000).transcript.tasks;
        let [line] = &tasks[..] else {
            panic!("{tasks:?}")
        };
        assert_eq!(line.stop, Some(Stoppable::Terminal("job_1".to_string())));
        assert_eq!(line.activity, "running");
        assert_eq!(line.elapsed, "5s");
        assert!(line.description.starts_with("cargo watch -x"));
        assert!(line.description.ends_with('…'), "{}", line.description);
        assert_eq!(line.description.chars().count(), 80);

        session.background = vec!["job_2".to_string()];
        let tasks = adapt(&session, false, 6_000).transcript.tasks;
        assert_eq!(tasks[0].description, "make");
        assert_eq!(tasks[0].stop, None);
    }
}
