//! A session's messages as ACP's session updates.

use std::path::Path;

use agent_client_protocol_schema::v2;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::{Conversation, EffectiveRole, effective_role};
use serde_json::{Value, json};

use crate::tools::jobs;

/// How a turn ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stop {
    EndTurn,
    Cancelled,
    /// It failed; why, as the person is told.
    Failed(String),
}

/// What a streamed piece of `message` adds: its text and its reasoning,
/// the calls it asks for, and the answers to calls it carries.
pub(crate) fn pieces(message: &Message, root: &Path) -> Vec<v2::SessionUpdate> {
    let calls = (message.content.iter()).filter_map(|content| match content {
        MessageContent::ToolRequest(request) => Some(super::tool_calls::requested(request, root)),
        MessageContent::ToolResponse(response) => Some(super::tool_calls::answered(response)),
        _ => None,
    });
    if !is_assistant(message) {
        // A message the agent says for the person (a continuation's) is
        // shown whole; the person's own are shown as they send them.
        return whole(message).into_iter().chain(calls).collect();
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
        .chain(calls)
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

/// The conversation again, for a client that resumes the session: each
/// message whole, the calls it asked for and answered, and where it was
/// compacted. A message only the model is sent (a cleared result's
/// placeholder) says nothing of its calls.
pub(crate) fn replay(conversation: &Conversation, root: &Path) -> Vec<v2::SessionUpdate> {
    (conversation.iter())
        .flat_map(|message| {
            if message.is_compaction_summary() {
                return vec![compacted(message)];
            }
            let shown = message.is_user_visible();
            let calls = (message.content.iter())
                .filter(|_| shown)
                .filter_map(|content| match content {
                    MessageContent::ToolRequest(request) => {
                        Some(super::tool_calls::requested(request, root))
                    }
                    MessageContent::ToolResponse(response) => {
                        Some(super::tool_calls::answered(response))
                    }
                    _ => None,
                });
            whole(message).into_iter().chain(calls).collect::<Vec<_>>()
        })
        .collect()
}

/// Where the conversation was compacted, with `summary`, the summary the
/// model is sent in its place.
pub(crate) fn compacted(summary: &Message) -> v2::SessionUpdate {
    let id = summary.id.clone().unwrap_or_default();
    v2::SessionUpdate::CompactionUpdate(
        v2::CompactionUpdate::new(id, v2::CompactionStatus::Completed)
            .summary(vec![v2::ContentBlock::from(summary.as_concat_text())]),
    )
}

/// The summary a compacted conversation is sent with; `None` for one that
/// was not compacted.
pub(crate) fn summary_of(conversation: &Conversation) -> Option<&Message> {
    (conversation.iter())
        .rev()
        .find(|message| message.is_compaction_summary() && message.is_agent_visible())
}

/// The session waits for a person.
pub(crate) fn requires_action() -> v2::SessionUpdate {
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::RequiresAction(
        v2::RequiresActionStateUpdate::new(),
    ))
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

/// What the person is told of an MCP server the session goes on without.
pub(crate) fn server_not_started(why: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::Notice(
        v2::Notice::new(
            v2::NoticeSeverity::Warning,
            "An MCP server's tools are not available",
        )
        .description(why.to_string()),
    )
}

/// That a skill file did not read, and so is not offered.
pub(crate) fn skill_unread(unread: &crate::skills::Unread) -> v2::SessionUpdate {
    v2::SessionUpdate::Notice(
        v2::Notice::new(v2::NoticeSeverity::Warning, "A skill is not available")
            .description(format!("{}: {}", unread.path.display(), unread.why)),
    )
}

/// That the session's information changed: the client reads where it
/// works again.
pub(crate) fn moved() -> v2::SessionUpdate {
    v2::SessionUpdate::SessionInfoUpdate(v2::SessionInfoUpdate::new())
}

/// The session's title.
pub(crate) fn titled(title: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::SessionInfoUpdate(v2::SessionInfoUpdate::new().title(title.to_string()))
}

/// What the person is told of a worktree kept when its session ended.
pub(crate) fn worktree_kept(why: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::Notice(
        v2::Notice::new(v2::NoticeSeverity::Info, "The session's worktree is kept")
            .description(why.to_string()),
    )
}

/// The session's config options, whole.
pub(crate) fn options(options: Vec<v2::SessionConfigOption>) -> v2::SessionUpdate {
    v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(options))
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

/// What tells the client of a background job that started: a terminal it
/// can stop (ACP v2's display-only terminals, which the runtime's ACP types
/// do not have).
pub(crate) fn terminal_started(listing: &jobs::Listing) -> Value {
    json!({
        "sessionUpdate": "terminal_update",
        "terminalId": listing.id,
        "command": listing.command,
        "cwd": listing.cwd,
        "capabilities": { "cancel": {} },
    })
}

/// What tells the client of a background job that ended.
pub(crate) fn terminal_ended(id: &str, ending: &jobs::Ending) -> Value {
    let (exit_code, signal) = ending.status();
    json!({
        "sessionUpdate": "terminal_update",
        "terminalId": id,
        "exitStatus": { "exitCode": exit_code, "signal": signal },
        "capabilities": null,
    })
}
