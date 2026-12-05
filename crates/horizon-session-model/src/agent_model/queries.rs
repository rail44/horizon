//! Read-only questions over a folded frame.

use super::types::*;

impl AgentFrame {
    /// The execution state: the phase, with a running phase that has a tool
    /// call in progress read as `ToolRunning`.
    pub fn state(&self) -> Option<SessionState> {
        Some(match self.phase? {
            SessionPhase::Running => {
                let tool_running = self.items.iter().any(|item| {
                    matches!(item, AgentFrameItem::ToolCall(call) if call.status == ToolCallStatus::InProgress)
                });
                if tool_running {
                    SessionState::ToolRunning
                } else {
                    SessionState::Running
                }
            }
            SessionPhase::RequiresAction => SessionState::WaitingForApproval,
            SessionPhase::Idle => SessionState::Idle,
            SessionPhase::Unknown => SessionState::Unknown,
            SessionPhase::Busy => SessionState::Busy,
            SessionPhase::Terminated => SessionState::Terminated,
        })
    }

    /// The current state with the retained stop result. A completed,
    /// failed, cancelled or halted result survives idle until the session
    /// runs again; idle without a result reads as starting until the
    /// session has a message.
    pub fn status(&self) -> Option<SessionStatus> {
        Some(match self.state()? {
            // A state not known is shown as busy.
            SessionState::Running | SessionState::Busy => SessionStatus::Running,
            SessionState::ToolRunning => SessionStatus::ToolRunning,
            SessionState::Unknown => SessionStatus::Unknown,
            SessionState::WaitingForApproval => SessionStatus::WaitingForApproval,
            SessionState::Terminated => SessionStatus::Terminated,
            SessionState::Idle => match self.turn_end_reason {
                Some(TurnEndReason::Failed) => SessionStatus::Failed,
                Some(TurnEndReason::Cancelled) => SessionStatus::Cancelled,
                Some(TurnEndReason::HaltedByIterationCap | TurnEndReason::MaxTokens) => {
                    SessionStatus::Paused
                }
                Some(TurnEndReason::Completed) => SessionStatus::Completed,
                // A refusal is not a failure, and an end of no known reason
                // says nothing of how the work went.
                Some(TurnEndReason::Refusal | TurnEndReason::Unrecognized) => {
                    SessionStatus::WaitingForInput
                }
                None if !self
                    .items
                    .iter()
                    .any(|item| matches!(item, AgentFrameItem::Message(_))) =>
                {
                    SessionStatus::Starting
                }
                None => SessionStatus::WaitingForInput,
            },
        })
    }

    /// What the session does or asks, in a line, for whoever lists
    /// sessions: the permission it waits for, the tool it runs, why it
    /// failed, or how its last answer begins.
    pub fn words(&self) -> Option<String> {
        let line = |text: &str| {
            (text.lines().map(str::trim))
                .find(|line| !line.is_empty())
                .map(str::to_string)
        };
        let last = |pick: &dyn Fn(&AgentFrameItem) -> Option<String>| {
            self.items.iter().rev().find_map(pick)
        };
        match self.status()? {
            SessionStatus::WaitingForApproval => last(&|item| match item {
                AgentFrameItem::Permission(asked) if asked.decision.is_none() => {
                    line(&asked.reason)
                }
                _ => None,
            }),
            SessionStatus::ToolRunning => last(&|item| match item {
                AgentFrameItem::ToolCall(call)
                    if matches!(
                        call.status,
                        ToolCallStatus::Pending | ToolCallStatus::InProgress
                    ) =>
                {
                    // What a tool is run on, where its input names it.
                    let on = ["command", "path", "file_path", "pattern", "query"]
                        .iter()
                        .find_map(|key| call.input.get(key)?.as_str())
                        .and_then(line);
                    Some(match on {
                        Some(on) => format!("{}: {on}", call.tool_id),
                        None => call.tool_id.clone(),
                    })
                }
                _ => None,
            }),
            SessionStatus::Failed => last(&|item| match item {
                AgentFrameItem::Error(error) => line(error),
                _ => None,
            }),
            SessionStatus::Completed
            | SessionStatus::WaitingForInput
            | SessionStatus::Paused
            | SessionStatus::Cancelled => last(&|item| match item {
                AgentFrameItem::Message(message) if message.role == MessageRole::Assistant => {
                    line(&message.text)
                }
                _ => None,
            }),
            SessionStatus::Starting
            | SessionStatus::Running
            | SessionStatus::Unknown
            | SessionStatus::Terminated => None,
        }
    }
}

/// Whether a turn is in flight and therefore cancellable: running, running
/// a tool, or waiting on an approval; or in a state not known, which ends
/// no turn.
pub fn state_indicates_turn_in_flight(state: Option<SessionState>) -> bool {
    matches!(
        state,
        Some(
            SessionState::Running
                | SessionState::ToolRunning
                | SessionState::WaitingForApproval
                | SessionState::Unknown
                | SessionState::Busy
        )
    )
}

/// Permission requests still awaiting the shell's answer, oldest first,
/// excluding the session's own whose turn has since ended. A `task`
/// child's approval waits on the child, not on this session's turn, so it
/// stays answerable across them until it is settled.
pub fn actionable_pending_approval_identities_in(
    items: &[AgentFrameItem],
) -> Vec<ToolCallIdentity> {
    let start = items
        .iter()
        .rposition(|item| matches!(item, AgentFrameItem::TurnEnded { .. }))
        .map_or(0, |index| index + 1);
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match item {
            AgentFrameItem::Permission(permission)
                if permission.decision.is_none()
                    && (index >= start || permission.task_session_id.is_some()) =>
            {
                Some(permission.identity.clone())
            }
            _ => None,
        })
        .collect()
}
