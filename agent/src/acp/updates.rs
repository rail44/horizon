//! A session's messages as ACP's session updates.

use agent_client_protocol_schema::v2;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::{Conversation, EffectiveRole, effective_role};

/// How a turn ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stop {
    EndTurn,
    Cancelled,
    /// It failed; why, as the person is told.
    Failed(String),
}

/// What a streamed piece of `message` adds: its text and its reasoning.
pub(crate) fn pieces(message: &Message) -> Vec<v2::SessionUpdate> {
    if !is_assistant(message) {
        return Vec::new();
    }
    let id = message_id(message);
    (message.content.iter())
        .filter_map(|content| match content {
            MessageContent::Text(text) if !text.text.is_empty() => {
                Some(v2::SessionUpdate::AgentMessageChunk(v2::ContentChunk::new(
                    text.text.clone().into(),
                    id.clone(),
                )))
            }
            MessageContent::Thinking(thinking) if !thinking.thinking.is_empty() => {
                Some(v2::SessionUpdate::AgentThoughtChunk(v2::ContentChunk::new(
                    thinking.thinking.clone().into(),
                    v2::MessageId::new(format!("thought-{}", id.0)),
                )))
            }
            _ => None,
        })
        .collect()
}

/// `message` whole, as the person sees it; `None` for one they do not
/// (a tool's response, a message hidden from them, one with no text).
pub(crate) fn whole(message: &Message) -> Option<v2::SessionUpdate> {
    let text = message.as_concat_text();
    if !message.is_user_visible() || text.is_empty() || message.is_tool_response() {
        return None;
    }
    let content = vec![v2::ContentBlock::from(text)];
    let id = message_id(message);
    Some(if is_assistant(message) {
        v2::SessionUpdate::AgentMessage(v2::AgentMessage::new(id).content(content))
    } else {
        v2::SessionUpdate::UserMessage(v2::UserMessage::new(id).content(content))
    })
}

/// The conversation again, for a client that resumes the session.
pub(crate) fn replay(conversation: &Conversation) -> Vec<v2::SessionUpdate> {
    conversation.iter().filter_map(whole).collect()
}

pub(crate) fn running() -> v2::SessionUpdate {
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
}

/// The session at rest; after a turn, how it ended.
pub(crate) fn idle(stop: Option<&Stop>) -> v2::SessionUpdate {
    let mut idle = v2::IdleStateUpdate::new();
    if let Some(stop) = stop {
        idle = idle.stop_reason(match stop {
            Stop::EndTurn => v2::StopReason::EndTurn,
            Stop::Cancelled => v2::StopReason::Cancelled,
            // ACP v2 of this schema has no error stop; the clients of a later
            // one read "error" as a failed turn.
            Stop::Failed(_) => v2::StopReason::Other("error".to_string()),
        });
    }
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle))
}

/// What the person is told of a failure.
pub(crate) fn failure(why: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::Notice(
        v2::Notice::new(v2::NoticeSeverity::Error, "The turn failed").description(why.to_string()),
    )
}

fn message_id(message: &Message) -> v2::MessageId {
    v2::MessageId::new(message.id.clone().unwrap_or_default())
}

fn is_assistant(message: &Message) -> bool {
    effective_role(message) == EffectiveRole::Assistant
}
