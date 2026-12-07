//! The fold from the attachment's inbound traffic into [`AgentModel`].

use std::time::{Duration, Instant};

use agent_client_protocol_schema::MaybeUndefined;
use agent_client_protocol_schema::v2;

use super::types::*;

/// One inbound item for a session, in connection order.
#[derive(Clone, Debug)]
pub enum AgentEvent {
    Update(Box<v2::SessionUpdate>),
    /// The session is no longer running: the client closed it, or the
    /// agent no longer lists it.
    Ended,
    /// A `session/request_permission` the attachment now holds a responder
    /// for, folded, and as the agent sent it.
    PermissionRequested(Permission, Box<v2::RequestPermissionRequest>),
    /// The attachment answered a held permission request.
    PermissionResolved {
        identity: ToolCallIdentity,
        decision: PermissionDecision,
    },
    /// The client sent `session/cancel`.
    CancelSent,
}

/// Turn bookkeeping kept beside the frame so the frame itself stays
/// comparable: when the open turn started.
#[derive(Clone, Debug, Default)]
struct TurnClock {
    started_at: Option<Instant>,
}

/// Everything the pane reads from one attachment's traffic.
#[derive(Clone, Debug, Default)]
pub struct AgentModel {
    pub frame: AgentFrame,
    pub selection: Option<ModelSelection>,
    /// The session's reasoning effort, when its model takes one.
    pub effort: Option<EffortSelection>,
    /// The models the session can be switched to.
    pub models: ModelChoices,
    /// The session's other config options, in the order it gives them.
    pub options: Vec<OtherOption>,
    /// The session's subagents with work under way, in the order they were
    /// first announced.
    pub subagents: Vec<Subagent>,
    /// The terminals the session told of, in the order it did.
    pub terminals: Vec<BackgroundTerminal>,
    /// The ids of the session's background terminals, as the last state
    /// that listed its background work listed them.
    pub background: Vec<String>,
    /// The session's background work, when its last state reported it:
    /// a state that does not leaves it unknown.
    reported: Option<Background>,
    /// The title the agent gives the session (`session_info_update`), once
    /// it has given one.
    pub title: Option<String>,
    /// The commands the agent offers, as it last listed them.
    pub commands: Vec<SlashCommand>,
    /// The session's plans, the one that changed last at the end.
    pub plans: Vec<Plan>,
    /// The session's context and cost, once the agent has reported them.
    pub usage: Option<Usage>,
    /// The id the agent gives the session, when the model was made for one.
    session_id: Option<String>,
    /// The titles of the sessions `subagent_update` told of, kept when
    /// they retire: the messages they sent or were sent are named by them.
    session_titles: std::collections::HashMap<String, String>,
    clock: TurnClock,
}

impl AgentModel {
    /// Starts the fold over for a new bootstrap of the attachment. The
    /// settled revision moves on, so a reader holding units built from the
    /// old items rebuilds them.
    /// Whether the tool call `occurrence_id` names goes on in the
    /// background, as the last state that reported the background said.
    pub fn in_background(&self, occurrence_id: &str) -> bool {
        let Some(reported) = &self.reported else {
            return false;
        };
        (self.frame.items.iter()).any(|item| {
            matches!(item, AgentFrameItem::ToolCall(call)
                if call.occurrence_id == occurrence_id && reported.runs(call))
        }) || reported.tool_calls.iter().any(|id| id == occurrence_id)
    }

    /// The model of the session the agent names `id`.
    pub fn of_session(id: impl Into<String>) -> Self {
        Self {
            session_id: Some(id.into()),
            ..Self::default()
        }
    }

    pub fn restart(&mut self) {
        let revision = self.frame.settled_revision + 1;
        *self = Self {
            session_id: self.session_id.take(),
            ..Self::default()
        };
        self.frame.settled_revision = revision;
    }

    /// Records that the item at `index` is about to change in place or be
    /// removed. Inside a turn that has ended, that moves the settled
    /// revision; the open turn changes freely.
    fn touched(&mut self, index: usize) {
        let settled = self
            .frame
            .items
            .iter()
            .rposition(|item| matches!(item, AgentFrameItem::TurnEnded { .. }))
            .map_or(0, |end| end + 1);
        if index < settled {
            self.frame.settled_revision += 1;
        }
    }

    pub fn apply(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::Update(update) => self.apply_update(*update),
            // What ran on the connection can no longer be told of: the
            // subagents and the terminals are not shown as going on.
            AgentEvent::Ended => {
                self.frame.phase = Some(SessionPhase::Terminated);
                self.subagents.clear();
                self.terminals.clear();
                self.background.clear();
                self.reported = None;
            }
            AgentEvent::PermissionRequested(permission, request) => {
                // A request for this session's tool call says of the call
                // what an update would, before it is shown.
                if permission.task_session_id.is_none()
                    && let Some(v2::RequestPermissionSubject::ToolCall(subject)) = &request.subject
                {
                    self.apply_tool_call(subject.tool_call.clone());
                }
                let existing = self.frame.items.iter().position(|item| {
                    matches!(item, AgentFrameItem::Permission(held) if held.identity == permission.identity)
                });
                match existing {
                    Some(index) => {
                        self.touched(index);
                        self.frame.items[index] = AgentFrameItem::Permission(permission);
                    }
                    None => self
                        .frame
                        .items
                        .push(AgentFrameItem::Permission(permission)),
                }
            }
            AgentEvent::CancelSent => self.mark_cancelled(),
            AgentEvent::PermissionResolved { identity, decision } => {
                let held = self.frame.items.iter().rposition(|item| {
                    matches!(item, AgentFrameItem::Permission(held) if held.identity == identity)
                });
                if let Some(index) = held {
                    self.touched(index);
                    if let AgentFrameItem::Permission(held) = &mut self.frame.items[index] {
                        held.decision = Some(decision);
                    }
                }
            }
        }
    }

    fn apply_update(&mut self, update: v2::SessionUpdate) {
        match update {
            v2::SessionUpdate::UserMessageChunk(chunk) => {
                let id = chunk.message_id.to_string();
                match attachment(&chunk.content) {
                    Some(attached) => {
                        self.append_message(id.clone(), MessageRole::User, "");
                        (self.message_mut(id, MessageRole::User).attachments).push(attached);
                    }
                    None => {
                        let text = block_text(&chunk.content);
                        self.append_message(id, MessageRole::User, &text);
                    }
                }
            }
            v2::SessionUpdate::UserMessage(message) => {
                self.patch_message(
                    message.message_id.to_string(),
                    MessageRole::User,
                    message.content,
                );
            }
            v2::SessionUpdate::AgentMessageChunk(chunk) => {
                let id = chunk.message_id.to_string();
                match drawn(&chunk.content) {
                    Some(url) => {
                        self.append_message(id.clone(), MessageRole::Assistant, "");
                        let message = self.message_mut(id, MessageRole::Assistant);
                        let after = message.text.len();
                        message.pictures.push(Picture { after, url });
                    }
                    None => {
                        let text = block_text(&chunk.content);
                        self.append_message(id, MessageRole::Assistant, &text);
                    }
                }
            }
            v2::SessionUpdate::AgentMessage(message) => {
                self.patch_message(
                    message.message_id.to_string(),
                    MessageRole::Assistant,
                    message.content,
                );
            }
            v2::SessionUpdate::AgentThoughtChunk(chunk) => {
                let text = block_text(&chunk.content);
                let thought = self.thought_mut(chunk.message_id.to_string());
                thought.text.push_str(&text);
            }
            v2::SessionUpdate::AgentThought(thought) => {
                let content = thought.content;
                let entry = self.thought_mut(thought.message_id.to_string());
                match content {
                    MaybeUndefined::Undefined => {}
                    MaybeUndefined::Null => entry.text.clear(),
                    MaybeUndefined::Value(blocks) => entry.text = blocks_text(&blocks),
                }
            }
            v2::SessionUpdate::StateUpdate(state) => {
                self.apply_background(&state);
                self.apply_state(state);
            }
            v2::SessionUpdate::TerminalUpdate(update) => {
                let id = update.terminal_id.to_string();
                apply_terminal(&mut self.terminals, update);
                self.relabel(&Reference::Terminal(id));
            }
            v2::SessionUpdate::Notice(notice) => self.apply_notice(notice),
            v2::SessionUpdate::CompactionUpdate(update) => self.apply_compaction(update),
            v2::SessionUpdate::SubagentUpdate(update) => {
                if let MaybeUndefined::Value(title) = &update.title {
                    self.retitle(update.session_id.to_string(), title.clone());
                }
                apply_subagent(&mut self.subagents, update)
            }
            v2::SessionUpdate::SessionMessage(update) => self.apply_session_message(update),
            v2::SessionUpdate::SessionMessageChunk(chunk) => {
                let message = self.session_message_mut(chunk.message_id.to_string());
                message.text.push_str(&block_text(&chunk.content));
            }
            v2::SessionUpdate::ToolCallUpdate(update) => self.apply_tool_call(update),
            // A chunk adds one item to what the call has produced.
            v2::SessionUpdate::ToolCallContentChunk(chunk) => {
                let content = self.tool_content(chunk.content);
                let call = self.tool_call_mut(chunk.tool_call_id.to_string());
                call.content.extend(content);
            }
            v2::SessionUpdate::CompactionSummaryChunk(chunk) => {
                let compaction = self.compaction_mut(chunk.compaction_id.0.to_string());
                compaction.summary.push_str(&block_text(&chunk.content));
            }
            // The terminal is known from its first chunk; its output is not
            // kept, as nothing shows it.
            v2::SessionUpdate::TerminalOutputChunk(chunk) => {
                terminal_mut(&mut self.terminals, chunk.terminal_id.to_string());
            }
            v2::SessionUpdate::SessionInfoUpdate(update) => match update.title {
                MaybeUndefined::Value(title) => self.title = Some(title),
                MaybeUndefined::Null => self.title = None,
                MaybeUndefined::Undefined => {}
            },
            v2::SessionUpdate::ConfigOptionUpdate(update) => {
                if let Some(selection) = model_selection(&update.config_options) {
                    self.selection = Some(selection);
                }
                if let Some(models) = model_choices(&update.config_options) {
                    self.models = models;
                }
                // Every update carries the whole set: a model that takes
                // no effort comes without the option.
                self.effort = effort_selection(&update.config_options);
                self.options = other_options(&update.config_options);
            }
            // An update replaces the plan of its id, which becomes the
            // one that changed last.
            v2::SessionUpdate::PlanUpdate(update) => {
                let (id, body) = match update.plan {
                    v2::PlanUpdateContent::Items(items) => (
                        items.plan_id.to_string(),
                        PlanBody::Items(
                            (items.entries.into_iter())
                                .map(|entry| PlanItem {
                                    content: entry.content,
                                    status: match entry.status {
                                        v2::PlanEntryStatus::Pending => PlanItemStatus::Pending,
                                        v2::PlanEntryStatus::InProgress => {
                                            PlanItemStatus::InProgress
                                        }
                                        v2::PlanEntryStatus::Completed => PlanItemStatus::Completed,
                                        v2::PlanEntryStatus::Cancelled => PlanItemStatus::Cancelled,
                                        _ => PlanItemStatus::Other,
                                    },
                                })
                                .collect(),
                        ),
                    ),
                    v2::PlanUpdateContent::Markdown(markdown) => (
                        markdown.plan_id.to_string(),
                        PlanBody::Markdown {
                            content: markdown.content,
                            path: markdown.path.map(|path| path.0.display().to_string()),
                        },
                    ),
                    v2::PlanUpdateContent::Other(other) => {
                        (other.plan_id.to_string(), PlanBody::Other)
                    }
                    // (A plan that names no id cannot replace one.)
                    _ => return,
                };
                self.plans.retain(|plan| plan.id != id);
                self.plans.push(Plan { id, body });
            }
            // (One for a plan not known is let be.)
            v2::SessionUpdate::PlanRemoved(removed) => {
                let id = removed.plan_id.to_string();
                self.plans.retain(|plan| plan.id != id);
            }
            v2::SessionUpdate::UsageUpdate(update) => {
                let cost = match update.cost {
                    MaybeUndefined::Undefined => {
                        (self.usage.as_ref()).and_then(|usage| usage.cost.clone())
                    }
                    MaybeUndefined::Null => None,
                    MaybeUndefined::Value(cost) => Some((cost.amount, cost.currency)),
                };
                self.usage = Some(Usage {
                    used: update.used,
                    size: update.size,
                    cost,
                });
            }
            // Every update carries the whole list.
            v2::SessionUpdate::AvailableCommandsUpdate(update) => {
                self.commands = slash_commands(&update.available_commands);
            }
            _ => {}
        }
    }

    fn open_turn(&mut self) {
        self.clock.started_at = Some(Instant::now());
    }

    fn append_message(&mut self, id: String, role: MessageRole, text: &str) {
        let is_new = !self.has_message(&id, role);
        if is_new {
            self.note_new_message(role);
        }
        let message = self.message_mut(id, role);
        message.text.push_str(text);
    }

    fn patch_message(
        &mut self,
        id: String,
        role: MessageRole,
        content: MaybeUndefined<Vec<v2::ContentBlock>>,
    ) {
        if !self.has_message(&id, role) {
            self.note_new_message(role);
        }
        let message = self.message_mut(id, role);
        match content {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => {
                message.text.clear();
                message.attachments.clear();
                message.pictures.clear();
            }
            MaybeUndefined::Value(blocks) if role == MessageRole::User => {
                message.attachments = blocks.iter().filter_map(attachment).collect();
                message.text = (blocks.iter())
                    .filter(|block| attachment(block).is_none())
                    .map(block_text)
                    .collect();
            }
            MaybeUndefined::Value(blocks) => {
                message.text.clear();
                message.pictures.clear();
                for block in &blocks {
                    match drawn(block) {
                        Some(url) => {
                            let after = message.text.len();
                            message.pictures.push(Picture { after, url });
                        }
                        None => message.text.push_str(&block_text(block)),
                    }
                }
            }
        }
    }

    /// A user message opens a turn.
    fn note_new_message(&mut self, role: MessageRole) {
        if role == MessageRole::User {
            self.open_turn();
        }
    }

    /// Whether the frame has the message `id` names among `role`'s: a
    /// user's message and the agent's are told apart by their kind as
    /// well as their id (ACP's "key entities by both type and ID").
    fn has_message(&self, id: &str, role: MessageRole) -> bool {
        self.frame.items.iter().any(|item| {
            matches!(item, AgentFrameItem::Message(message) if message.id == id && message.role == role)
        })
    }

    fn message_mut(&mut self, id: String, role: MessageRole) -> &mut Message {
        let index = self.frame.items.iter().position(|item| {
            matches!(item, AgentFrameItem::Message(message) if message.id == id && message.role == role)
        });
        let index = match index {
            Some(index) => {
                self.touched(index);
                index
            }
            None => {
                self.frame.items.push(AgentFrameItem::Message(Message {
                    id,
                    role,
                    text: String::new(),
                    attachments: Vec::new(),
                    pictures: Vec::new(),
                }));
                self.frame.items.len() - 1
            }
        };
        match &mut self.frame.items[index] {
            AgentFrameItem::Message(message) => message,
            _ => unreachable!("index points at a message"),
        }
    }

    fn thought_mut(&mut self, id: String) -> &mut Thought {
        let index =
            self.frame.items.iter().position(
                |item| matches!(item, AgentFrameItem::Thought(thought) if thought.id == id),
            );
        let index = match index {
            Some(index) => {
                self.touched(index);
                index
            }
            None => {
                self.frame.items.push(AgentFrameItem::Thought(Thought {
                    id,
                    text: String::new(),
                }));
                self.frame.items.len() - 1
            }
        };
        match &mut self.frame.items[index] {
            AgentFrameItem::Thought(thought) => thought,
            _ => unreachable!("index points at a thought"),
        }
    }

    /// A state that lists the background work replaces the list; one
    /// that does not leaves the terminals shown, and the work not known.
    fn apply_background(&mut self, state: &v2::StateUpdate) {
        let listed = match state {
            v2::StateUpdate::Running(state) => state.background.as_ref(),
            v2::StateUpdate::RequiresAction(state) => state.background.as_ref(),
            v2::StateUpdate::Idle(state) => state.background.as_ref(),
            v2::StateUpdate::Unknown(state) => state.background.as_ref(),
            _ => None,
        };
        let Some(listed) = listed else {
            self.reported = None;
            return;
        };
        self.reported = Some(Background {
            terminals: (listed.iter())
                .filter_map(|work| match work {
                    v2::BackgroundWork::Terminal(terminal) => {
                        Some(terminal.terminal_id.to_string())
                    }
                    _ => None,
                })
                .collect(),
            tool_calls: (listed.iter())
                .filter_map(|work| match work {
                    v2::BackgroundWork::ToolCall(call) => Some(call.tool_call_id.to_string()),
                    _ => None,
                })
                .collect(),
        });
        self.background = (self.reported.as_ref())
            .map(|reported| reported.terminals.clone())
            .unwrap_or_default();
        // A terminal no longer listed is not told of again.
        let background = &self.background;
        (self.terminals).retain(|terminal| background.contains(&terminal.terminal_id));
    }

    fn apply_state(&mut self, state: v2::StateUpdate) {
        match state {
            v2::StateUpdate::Running(_) => {
                self.frame.phase = Some(SessionPhase::Running);
                self.frame.turn_end_reason = None;
                if self.clock.started_at.is_none() {
                    self.open_turn();
                }
            }
            v2::StateUpdate::RequiresAction(_) => {
                self.frame.phase = Some(SessionPhase::RequiresAction);
                self.frame.turn_end_reason = None;
            }
            // Idle after work on this attachment ends the work, with a stop
            // reason or none. Idle again, or idle first (as a resumed
            // session is told it), ends nothing: its stop reason only says
            // how the last work ended.
            v2::StateUpdate::Idle(idle) => {
                let worked = matches!(
                    self.frame.phase,
                    Some(
                        SessionPhase::Running
                            | SessionPhase::RequiresAction
                            | SessionPhase::Unknown
                            | SessionPhase::Busy
                    )
                );
                let failure = match &idle.stop_reason {
                    Some(v2::StopReason::Error(stop)) => {
                        stop.error.as_ref().map(|error| error.message.clone())
                    }
                    _ => None,
                };
                self.frame.phase = Some(SessionPhase::Idle);
                let reason = idle.stop_reason.as_ref().map(turn_end_reason);
                if !worked {
                    if reason.is_some() {
                        self.frame.turn_end_reason = reason;
                    }
                    return;
                }
                let reason = reason.unwrap_or(TurnEndReason::Unrecognized);
                self.frame.turn_end_reason = Some(reason);
                if let Some(message) = failure.filter(|message| !message.is_empty()) {
                    self.frame.items.push(AgentFrameItem::Error(message));
                }
                let elapsed = self
                    .clock
                    .started_at
                    .take()
                    .map(|started| started.elapsed())
                    .unwrap_or(Duration::ZERO);
                self.frame.items.push(AgentFrameItem::TurnEnded {
                    reason,
                    elapsed,
                    background: self.reported.clone(),
                });
            }
            // What was shown as going on is no longer confirmed.
            v2::StateUpdate::Unknown(_) => {
                self.frame.phase = Some(SessionPhase::Unknown);
                self.frame.turn_end_reason = None;
            }
            _ => {
                self.frame.phase = Some(SessionPhase::Busy);
                self.frame.turn_end_reason = None;
            }
        }
    }

    /// The client sent `session/cancel`: the open turn's calls that have
    /// not finished are shown cancelled, as a hint the agent's updates may
    /// overwrite, but for those going on in the background.
    fn mark_cancelled(&mut self) {
        let start = (self.frame.items.iter())
            .rposition(|item| matches!(item, AgentFrameItem::TurnEnded { .. }))
            .map_or(0, |end| end + 1);
        let reported = self.reported.clone().unwrap_or_default();
        for item in &mut self.frame.items[start..] {
            if let AgentFrameItem::ToolCall(call) = item
                && call.outcome().is_none()
                && !reported.runs(call)
            {
                call.status = ToolCallStatus::Cancelled;
            }
        }
    }

    /// The tool call `occurrence_id` names: found where it is, or added
    /// at the end, pending and of no kind.
    fn tool_call_mut(&mut self, occurrence_id: String) -> &mut ToolCall {
        let index = self.frame.items.iter().position(
            |item| matches!(item, AgentFrameItem::ToolCall(call) if call.occurrence_id == occurrence_id),
        );
        let index = match index {
            Some(index) => {
                self.touched(index);
                index
            }
            None => {
                self.frame
                    .items
                    .push(AgentFrameItem::ToolCall(Box::new(ToolCall {
                        occurrence_id,
                        tool_id: String::new(),
                        title: String::new(),
                        kind: ToolKind::Other,
                        locations: Vec::new(),
                        content: Vec::new(),
                        status: ToolCallStatus::Pending,
                        input: serde_json::Value::Null,
                        output: None,
                    })));
                self.frame.items.len() - 1
            }
        };
        let AgentFrameItem::ToolCall(call) = &mut self.frame.items[index] else {
            unreachable!("index points at a tool call");
        };
        call
    }

    fn apply_tool_call(&mut self, update: v2::ToolCallUpdate) {
        let named = match (&update.name, &update.title) {
            (MaybeUndefined::Value(name), _) => Some(name.clone()),
            (_, MaybeUndefined::Value(title)) => Some(title.clone()),
            _ => None,
        };
        let content = match update.content {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(Vec::new()),
            MaybeUndefined::Value(content) => Some(
                (content.into_iter())
                    .filter_map(|content| self.tool_content(content))
                    .collect(),
            ),
        };
        let call = self.tool_call_mut(update.tool_call_id.to_string());
        if let Some(named) = named {
            call.tool_id = named;
        }
        match &update.title {
            MaybeUndefined::Value(title) => call.title = title.clone(),
            _ if call.title.is_empty() => call.title = call.tool_id.clone(),
            _ => {}
        }
        if let MaybeUndefined::Value(kind) = &update.kind {
            call.kind = tool_kind(kind);
        }
        match update.locations {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => call.locations.clear(),
            MaybeUndefined::Value(locations) => {
                call.locations = (locations.into_iter())
                    .map(|location| location.path.0.display().to_string())
                    .collect()
            }
        }
        if let Some(content) = content {
            call.content = content;
        }
        match &update.status {
            MaybeUndefined::Undefined => {}
            // A status cleared is the default one.
            MaybeUndefined::Null => call.status = ToolCallStatus::Pending,
            MaybeUndefined::Value(status) => {
                call.status = match status {
                    v2::ToolCallStatus::Pending => ToolCallStatus::Pending,
                    v2::ToolCallStatus::InProgress => ToolCallStatus::InProgress,
                    v2::ToolCallStatus::Paused => ToolCallStatus::Paused,
                    v2::ToolCallStatus::Completed => ToolCallStatus::Completed,
                    v2::ToolCallStatus::Failed => ToolCallStatus::Failed,
                    v2::ToolCallStatus::Cancelled => ToolCallStatus::Cancelled,
                    // A status not known is still in progress.
                    _ => ToolCallStatus::InProgress,
                }
            }
        }
        match update.raw_input {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => call.input = serde_json::Value::Null,
            MaybeUndefined::Value(input) => call.input = input,
        }
        match update.raw_output {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => call.output = None,
            MaybeUndefined::Value(output) => call.output = Some(output),
        }
    }

    /// The message between sessions `id` names: found where it is, or
    /// added at the end with no sender or recipient yet.
    fn session_message_mut(&mut self, id: String) -> &mut SessionMessage {
        let index = self.frame.items.iter().position(
            |item| matches!(item, AgentFrameItem::SessionMessage(message) if message.id == id),
        );
        let index = match index {
            Some(index) => {
                self.touched(index);
                index
            }
            None => {
                let outgoing = self.session_id.is_none();
                self.frame
                    .items
                    .push(AgentFrameItem::SessionMessage(SessionMessage {
                        id,
                        sender: None,
                        recipient: None,
                        outgoing,
                        peer_title: None,
                        text: String::new(),
                    }));
                self.frame.items.len() - 1
            }
        };
        let AgentFrameItem::SessionMessage(message) = &mut self.frame.items[index] else {
            unreachable!("index points at a message between sessions");
        };
        message
    }

    /// An upsert of a message between sessions patches what it names.
    fn apply_session_message(&mut self, update: v2::SessionMessage) {
        let own = self.session_id.clone();
        let titles = self.session_titles.clone();
        let message = self.session_message_mut(update.message_id.to_string());
        let patch = |field: &mut Option<String>, value: MaybeUndefined<v2::SessionId>| match value {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => *field = None,
            MaybeUndefined::Value(id) => *field = Some(id.to_string()),
        };
        patch(&mut message.sender, update.sender_session_id);
        patch(&mut message.recipient, update.recipient_session_id);
        match update.content {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => message.text.clear(),
            MaybeUndefined::Value(blocks) => message.text = blocks_text(&blocks),
        }
        message.outgoing = match &own {
            Some(own) => message.sender.as_ref() == Some(own),
            None => message.sender.is_none(),
        };
        message.peer_title = (message.peer()).and_then(|peer| titles.get(peer).cloned());
    }

    /// A session's title, given again: the messages it sent or was sent
    /// are named by it.
    fn retitle(&mut self, session: String, title: String) {
        let named: Vec<usize> = (self.frame.items.iter().enumerate())
            .filter(|(_, item)| {
                matches!(item, AgentFrameItem::SessionMessage(message)
                    if message.peer() == Some(session.as_str())
                        && message.peer_title.as_ref() != Some(&title))
            })
            .map(|(index, _)| index)
            .collect();
        for index in named {
            self.touched(index);
            if let AgentFrameItem::SessionMessage(message) = &mut self.frame.items[index] {
                message.peer_title = Some(title.clone());
            }
        }
        self.session_titles.insert(session.clone(), title);
        self.relabel(&Reference::Session(session));
    }

    /// One item of a tool call's `content` this client draws: text (a
    /// block that is not text, as what stands for it), a change of files,
    /// or a line naming the terminal or the session it shows.
    fn tool_content(&self, content: v2::ToolCallContent) -> Option<ToolContent> {
        let target = match content {
            v2::ToolCallContent::Terminal(terminal) => {
                Reference::Terminal(terminal.terminal_id.to_string())
            }
            v2::ToolCallContent::Session(session) => {
                Reference::Session(session.session_id.to_string())
            }
            content => return tool_content(content),
        };
        let label = self.label(&target);
        Some(ToolContent::Reference { target, label })
    }

    /// The line that names what a tool call shows: a terminal by its
    /// command, a session by its title, either by its id until those are
    /// known.
    fn label(&self, target: &Reference) -> String {
        match target {
            Reference::Terminal(id) => {
                let command = (self.terminals.iter())
                    .find(|terminal| terminal.terminal_id == *id)
                    .and_then(|terminal| terminal.command.as_deref());
                format!("[terminal: {}]", command.unwrap_or(id))
            }
            Reference::Session(id) => {
                let title = self.session_titles.get(id).map(String::as_str);
                format!("[session: {}]", title.unwrap_or(id))
            }
        }
    }

    /// The lines naming `target` in the tool calls' content, said again
    /// with what is now known of it.
    fn relabel(&mut self, target: &Reference) {
        let label = self.label(target);
        let stale = |content: &ToolContent| {
            matches!(content, ToolContent::Reference { target: named, label: had }
                if named == target && *had != label)
        };
        let named: Vec<usize> = (self.frame.items.iter().enumerate())
            .filter(|(_, item)| {
                matches!(item, AgentFrameItem::ToolCall(call) if call.content.iter().any(stale))
            })
            .map(|(index, _)| index)
            .collect();
        for index in named {
            self.touched(index);
            let AgentFrameItem::ToolCall(call) = &mut self.frame.items[index] else {
                unreachable!("index points at a tool call");
            };
            for content in &mut call.content {
                if stale(content)
                    && let ToolContent::Reference { label: had, .. } = content
                {
                    *had = label.clone();
                }
            }
        }
    }

    /// A notice is a line of the transcript where it arrives; an error
    /// notice is an error line.
    fn apply_notice(&mut self, notice: v2::Notice) {
        let text = match notice
            .description
            .filter(|description| !description.is_empty())
        {
            Some(description) => format!("{} ({description})", notice.title),
            None => notice.title,
        };
        let item = match notice.severity {
            v2::NoticeSeverity::Error => AgentFrameItem::Error(text),
            v2::NoticeSeverity::Warning => AgentFrameItem::Notice(Notice {
                warning: true,
                text,
            }),
            _ => AgentFrameItem::Notice(Notice {
                warning: false,
                text,
            }),
        };
        self.frame.items.push(item);
    }

    /// The compaction `id` names: found where it is, or added at the end
    /// with no summary yet. It keeps the place its first update gave it.
    fn compaction_mut(&mut self, id: String) -> &mut Compaction {
        let index = self.frame.items.iter().position(
            |item| matches!(item, AgentFrameItem::Compaction(compaction) if compaction.id == id),
        );
        let index = match index {
            Some(index) => {
                self.touched(index);
                index
            }
            None => {
                self.frame
                    .items
                    .push(AgentFrameItem::Compaction(Compaction {
                        id,
                        summary: String::new(),
                    }));
                self.frame.items.len() - 1
            }
        };
        let AgentFrameItem::Compaction(compaction) = &mut self.frame.items[index] else {
            unreachable!("index points at a compaction");
        };
        compaction
    }

    /// A later update of a compaction patches its summary.
    fn apply_compaction(&mut self, update: v2::CompactionUpdate) {
        let compaction = self.compaction_mut(update.compaction_id.0.to_string());
        match update.summary {
            MaybeUndefined::Undefined => {}
            MaybeUndefined::Null => compaction.summary.clear(),
            MaybeUndefined::Value(blocks) => compaction.summary = blocks_text(&blocks),
        }
    }
}

fn turn_end_reason(reason: &v2::StopReason) -> TurnEndReason {
    match reason {
        v2::StopReason::EndTurn => TurnEndReason::Completed,
        v2::StopReason::Cancelled => TurnEndReason::Cancelled,
        v2::StopReason::MaxTurnRequests => TurnEndReason::HaltedByIterationCap,
        v2::StopReason::MaxTokens => TurnEndReason::MaxTokens,
        v2::StopReason::Refusal => TurnEndReason::Refusal,
        v2::StopReason::Error(_) => TurnEndReason::Failed,
        _ => TurnEndReason::Unrecognized,
    }
}

/// A block as text: a text block's own, and of any other, a line that
/// says what it is.
fn block_text(block: &v2::ContentBlock) -> String {
    match block {
        v2::ContentBlock::Text(text) => text.text.clone(),
        other => format!("\n{}\n", placeholder(other)),
    }
}

/// What stands for a block this client does not draw: its kind, with
/// what identifies it (a URI, a name, a media type), so that it is not
/// lost without a word (ACP's content, "SHOULD show a placeholder").
fn placeholder(block: &v2::ContentBlock) -> String {
    match block {
        v2::ContentBlock::Text(text) => text.text.clone(),
        v2::ContentBlock::Image(image) => match &image.uri {
            Some(uri) => format!("[image: {uri}]"),
            None => format!("[image: {}]", image.mime_type.0),
        },
        v2::ContentBlock::Audio(audio) => format!("[audio: {}]", audio.mime_type.0),
        v2::ContentBlock::ResourceLink(link) => {
            let name = link.title.as_deref().unwrap_or(&link.name);
            format!("[link: {name} ({})]", link.uri)
        }
        v2::ContentBlock::Resource(resource) => match &resource.resource {
            v2::EmbeddedResourceResource::TextResourceContents(contents) => {
                format!("[resource: {}]", contents.uri)
            }
            v2::EmbeddedResourceResource::BlobResourceContents(contents) => {
                format!("[resource: {}]", contents.uri)
            }
            _ => "[resource]".to_string(),
        },
        v2::ContentBlock::Other(other) => format!("[{}]", other.type_),
        _ => "[content]".to_string(),
    }
}

/// The image a block is, as a URL an `img` draws it from: none for an
/// image in a format none draws, which a placeholder stands for.
fn drawn(block: &v2::ContentBlock) -> Option<std::sync::Arc<str>> {
    match block {
        v2::ContentBlock::Image(_) => attachment(block)?.image,
        _ => None,
    }
}

/// What a block of a user's message attaches: a file it links to or
/// embeds, by its name, or an image, by its bytes. None for text, and for
/// what this client does not draw (which a placeholder stands for).
fn attachment(block: &v2::ContentBlock) -> Option<Attachment> {
    let named = |uri: &str| {
        let path = uri.split(['?', '#']).next().unwrap_or(uri);
        let name = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(path);
        if name.is_empty() {
            uri.to_string()
        } else {
            unescaped(name)
        }
    };
    match block {
        v2::ContentBlock::ResourceLink(link) => Some(Attachment {
            name: link.title.clone().unwrap_or_else(|| link.name.clone()),
            image: None,
        }),
        v2::ContentBlock::Resource(resource) => match &resource.resource {
            v2::EmbeddedResourceResource::TextResourceContents(contents) => Some(Attachment {
                name: named(&contents.uri),
                image: None,
            }),
            v2::EmbeddedResourceResource::BlobResourceContents(contents) => Some(Attachment {
                name: named(&contents.uri),
                image: None,
            }),
            _ => None,
        },
        v2::ContentBlock::Image(image) => Some(Attachment::image(
            image
                .uri
                .as_deref()
                .map_or_else(|| "image".to_string(), named),
            &image.mime_type.0,
            || format!("data:{};base64,{}", image.mime_type.0, image.data).into(),
        )),
        _ => None,
    }
}

/// `name`, a part of a URI's path, with each `%XX` as the byte it stands
/// for; as it is, where that is not UTF-8.
fn unescaped(name: &str) -> String {
    let mut bytes = Vec::with_capacity(name.len());
    let mut rest = name.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = (byte == b'%' && after.len() >= 2)
            .then(|| std::str::from_utf8(&after[..2]).ok())
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| name.to_string())
}

fn blocks_text(blocks: &[v2::ContentBlock]) -> String {
    blocks.iter().map(block_text).collect()
}

fn tool_kind(kind: &v2::ToolKind) -> ToolKind {
    match kind {
        v2::ToolKind::Read => ToolKind::Read,
        v2::ToolKind::Edit => ToolKind::Edit,
        v2::ToolKind::Delete => ToolKind::Delete,
        v2::ToolKind::Move => ToolKind::Move,
        v2::ToolKind::Search => ToolKind::Search,
        v2::ToolKind::Execute => ToolKind::Execute,
        v2::ToolKind::Think => ToolKind::Think,
        v2::ToolKind::Fetch => ToolKind::Fetch,
        _ => ToolKind::Other,
    }
}

/// One item of a tool call's `content` this client draws, of those that
/// name nothing outside it: text (a block that is not text, as what stands
/// for it), or a change of files.
fn tool_content(content: v2::ToolCallContent) -> Option<ToolContent> {
    match content {
        v2::ToolCallContent::Content(content) => match content.content {
            v2::ContentBlock::Text(text) => Some(ToolContent::Text(text.text)),
            other => match drawn(&other) {
                Some(image) => Some(ToolContent::Image(image)),
                None => Some(ToolContent::Text(placeholder(&other))),
            },
        },
        v2::ToolCallContent::Diff(diff) => Some(ToolContent::Diff {
            changes: (diff.changes.into_iter())
                .filter_map(|change| match change.operation {
                    v2::DiffChangeOperation::Add(add) => {
                        Some((add.path.0.display().to_string(), true))
                    }
                    v2::DiffChangeOperation::Modify(change)
                    | v2::DiffChangeOperation::Delete(change) => {
                        Some((change.path.0.display().to_string(), false))
                    }
                    v2::DiffChangeOperation::Move(pair) | v2::DiffChangeOperation::Copy(pair) => {
                        Some((pair.path.0.display().to_string(), false))
                    }
                    _ => None,
                })
                .collect(),
            patch: diff.patch.map(|patch| patch.text),
        }),
        _ => None,
    }
}

/// The select config option of `category` in the set, if it carries one,
/// and its entries in their groups (an option without groups is one group,
/// named as the option is).
fn select_of(
    options: &[v2::SessionConfigOption],
    category: v2::SessionConfigOptionCategory,
) -> Option<(
    &v2::SessionConfigOption,
    &v2::SessionConfigSelect,
    Vec<ChoiceGroup>,
)> {
    let option = (options.iter()).find(|option| option.category.as_ref() == Some(&category))?;
    let v2::SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    let entries = |entries: &[v2::SessionConfigSelectOption]| -> Vec<Choice> {
        (entries.iter())
            .map(|entry| Choice {
                value: entry.value.0.to_string(),
                name: entry.name.clone(),
            })
            .collect()
    };
    let groups = match &select.options {
        v2::SessionConfigSelectOptions::Ungrouped(ungrouped) => vec![ChoiceGroup {
            name: option.name.clone(),
            entries: entries(ungrouped),
        }],
        v2::SessionConfigSelectOptions::Grouped(groups) => (groups.iter())
            .map(|group| ChoiceGroup {
                name: group.name.clone(),
                entries: entries(&group.options),
            })
            .collect(),
        _ => Vec::new(),
    };
    Some((option, select, groups))
}

/// The session's reasoning effort, from its option of the `thought_level`
/// category, if the set carries one.
pub fn effort_selection(options: &[v2::SessionConfigOption]) -> Option<EffortSelection> {
    let (option, select, groups) =
        select_of(options, v2::SessionConfigOptionCategory::ThoughtLevel)?;
    let choices: Vec<Choice> = groups.into_iter().flat_map(|group| group.entries).collect();
    let value = select.current_value.0.to_string();
    let current = (choices.iter())
        .find(|choice| choice.value == value)
        .cloned()
        .unwrap_or(Choice {
            name: value.clone(),
            value,
        });
    Some(EffortSelection {
        config_id: option.config_id.0.to_string(),
        current,
        choices,
    })
}

/// The options of the set that are neither the model's nor the effort's,
/// those of a kind this client can set (a select or a boolean).
/// The slash commands among the commands an agent lists: those of a kind
/// this client does not know are left out.
pub fn slash_commands(commands: &[v2::AvailableCommand]) -> Vec<SlashCommand> {
    (commands.iter())
        .filter_map(|command| match command {
            v2::AvailableCommand::Command(command) => Some(SlashCommand {
                name: command.name.clone(),
                description: command.description.clone(),
            }),
            _ => None,
        })
        .collect()
}

pub fn other_options(options: &[v2::SessionConfigOption]) -> Vec<OtherOption> {
    let taken = [
        v2::SessionConfigOptionCategory::Model,
        v2::SessionConfigOptionCategory::ThoughtLevel,
    ];
    (options.iter())
        .filter(|option| {
            !(option.category.as_ref()).is_some_and(|category| taken.contains(category))
        })
        .filter_map(|option| {
            let value = match &option.kind {
                v2::SessionConfigKind::Select(select) => {
                    let choices: Vec<Choice> = match &select.options {
                        v2::SessionConfigSelectOptions::Ungrouped(entries) => {
                            entries.iter().collect()
                        }
                        v2::SessionConfigSelectOptions::Grouped(groups) => {
                            groups.iter().flat_map(|group| &group.options).collect()
                        }
                        _ => Vec::new(),
                    }
                    .into_iter()
                    .map(|entry| Choice {
                        value: entry.value.0.to_string(),
                        name: entry.name.clone(),
                    })
                    .collect();
                    let value = select.current_value.0.to_string();
                    let current = (choices.iter())
                        .find(|choice| choice.value == value)
                        .cloned()
                        .unwrap_or(Choice {
                            name: value.clone(),
                            value,
                        });
                    OptionValue::Select { current, choices }
                }
                v2::SessionConfigKind::Boolean(boolean) => {
                    OptionValue::Boolean(boolean.current_value)
                }
                _ => return None,
            };
            Some(OtherOption {
                config_id: option.config_id.0.to_string(),
                name: option.name.clone(),
                description: option.description.clone(),
                value,
            })
        })
        .collect()
}

/// What the session's option of the `model` category offers, if the set
/// carries one.
pub fn model_choices(options: &[v2::SessionConfigOption]) -> Option<ModelChoices> {
    let (option, select, groups) = select_of(options, v2::SessionConfigOptionCategory::Model)?;
    Some(ModelChoices {
        config_id: option.config_id.0.to_string(),
        current: Some(select.current_value.0.to_string()),
        groups,
    })
}

/// The session's model, if the set carries an option of the `model`
/// category: its current entry's name (the value id, if no entry has it).
pub fn model_selection(options: &[v2::SessionConfigOption]) -> Option<ModelSelection> {
    let choices = model_choices(options)?;
    let model = match choices.current() {
        Some((_, entry)) => entry.name.clone(),
        None => choices.current.clone()?,
    };
    Some(ModelSelection { model })
}

/// A subagent reported running or waiting on the human is kept, in the
/// order it was first seen; one reported idle, or with its state cleared,
/// is retired. An update that leaves the state alone patches the title.
pub fn apply_subagent(subagents: &mut Vec<Subagent>, update: v2::SubagentUpdate) {
    let id = update.session_id.to_string();
    let index = subagents
        .iter()
        .position(|subagent| subagent.session_id == id);
    let waiting = match &update.state {
        MaybeUndefined::Undefined => index.map(|index| subagents[index].waiting),
        MaybeUndefined::Value(v2::StateUpdate::Running(_)) => Some(false),
        MaybeUndefined::Value(v2::StateUpdate::RequiresAction(_)) => Some(true),
        MaybeUndefined::Value(_) | MaybeUndefined::Null => None,
    };
    let Some(waiting) = waiting else {
        if let Some(index) = index {
            subagents.remove(index);
        }
        return;
    };
    let subagent = match index {
        Some(index) => &mut subagents[index],
        None => {
            subagents.push(Subagent {
                session_id: id,
                title: None,
                waiting,
                cancellable: false,
                seen_at_epoch_ms: epoch_ms(),
            });
            subagents.last_mut().expect("just pushed")
        }
    };
    subagent.waiting = waiting;
    match update.capabilities {
        MaybeUndefined::Undefined => {}
        MaybeUndefined::Null => subagent.cancellable = false,
        MaybeUndefined::Value(capabilities) => {
            subagent.cancellable = capabilities.cancel.is_some();
        }
    }
    match update.title {
        MaybeUndefined::Undefined => {}
        MaybeUndefined::Null => subagent.title = None,
        MaybeUndefined::Value(title) => subagent.title = Some(title),
    }
}

/// The terminal `id` names: found, or added with nothing known of it.
fn terminal_mut(terminals: &mut Vec<BackgroundTerminal>, id: String) -> &mut BackgroundTerminal {
    let index = match (terminals.iter()).position(|terminal| terminal.terminal_id == id) {
        Some(index) => index,
        None => {
            terminals.push(BackgroundTerminal {
                terminal_id: id,
                command: None,
                cancellable: false,
                seen_at_epoch_ms: epoch_ms(),
            });
            terminals.len() - 1
        }
    };
    &mut terminals[index]
}

/// A terminal is kept from its first update; what an update says patches
/// it, and one that exited can no longer be stopped.
pub fn apply_terminal(terminals: &mut Vec<BackgroundTerminal>, update: v2::TerminalUpdate) {
    let terminal = terminal_mut(terminals, update.terminal_id.to_string());
    match update.command {
        MaybeUndefined::Undefined => {}
        MaybeUndefined::Null => terminal.command = None,
        MaybeUndefined::Value(command) => terminal.command = Some(command),
    }
    match update.capabilities {
        MaybeUndefined::Undefined => {}
        MaybeUndefined::Null => terminal.cancellable = false,
        MaybeUndefined::Value(capabilities) => {
            terminal.cancellable = capabilities.cancel.is_some();
        }
    }
    if let MaybeUndefined::Value(_) = update.exit_status {
        terminal.cancellable = false;
    }
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

impl Permission {
    /// Reads a `session/request_permission` the attachment of `session`
    /// received as request `id` into a held permission: one for another
    /// session is a subagent's, shown through this one. `None` when it asks
    /// for neither a tool call nor a command.
    pub fn from_request(
        request: &v2::RequestPermissionRequest,
        session: &v2::SessionId,
        id: &serde_json::Value,
    ) -> Option<Self> {
        let (occurrence_id, command) = match &request.subject {
            Some(v2::RequestPermissionSubject::ToolCall(subject)) => {
                (subject.tool_call.tool_call_id.to_string(), None)
            }
            Some(v2::RequestPermissionSubject::Command(subject)) => {
                let occurrence_id = match &subject.tool_call_id {
                    Some(call) => call.to_string(),
                    None => match id {
                        serde_json::Value::String(id) => format!("command-{id}"),
                        id => format!("command-{id}"),
                    },
                };
                let command = AskedCommand {
                    command: subject.command.clone(),
                    cwd: subject.cwd.0.display().to_string(),
                };
                (occurrence_id, Some(command))
            }
            _ => return None,
        };
        let reason = match &request.description {
            Some(description) if !description.is_empty() => {
                format!("{} — {description}", request.title)
            }
            _ => request.title.clone(),
        };
        Some(Self {
            identity: ToolCallIdentity { occurrence_id },
            reason,
            decision: None,
            task_session_id: (request.session_id != *session)
                .then(|| request.session_id.to_string()),
            options: (request.options.iter())
                .map(|option| PermissionChoice {
                    id: option.option_id.to_string(),
                    name: option.name.clone(),
                    kind: match option.kind {
                        v2::PermissionOptionKind::AllowOnce => PermissionChoiceKind::AllowOnce,
                        v2::PermissionOptionKind::AllowAlways => PermissionChoiceKind::AllowAlways,
                        v2::PermissionOptionKind::RejectOnce => PermissionChoiceKind::RejectOnce,
                        v2::PermissionOptionKind::RejectAlways => {
                            PermissionChoiceKind::RejectAlways
                        }
                        _ => PermissionChoiceKind::Other,
                    },
                })
                .collect(),
            command,
        })
    }

    /// The option an approval, or a denial, answers with: one of that
    /// kind for this time, else for always.
    pub fn answer(&self, allow: bool) -> Option<&PermissionChoice> {
        let kinds = match allow {
            true => [
                PermissionChoiceKind::AllowOnce,
                PermissionChoiceKind::AllowAlways,
            ],
            false => [
                PermissionChoiceKind::RejectOnce,
                PermissionChoiceKind::RejectAlways,
            ],
        };
        (kinds.iter()).find_map(|kind| self.options.iter().find(|option| option.kind == *kind))
    }
}
