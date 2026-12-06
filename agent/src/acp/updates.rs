//! A session's messages as ACP's session updates.

use std::path::{Path, PathBuf};

use agent_client_protocol_schema::v2;
use oi_kit_agent::events::AgentEvent;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::{Conversation, EffectiveRole, effective_role};
use serde_json::{Value, json};

use crate::parts::{Calls, Item, Severity, Shown, Terminal};

use super::rpc::Out;

/// How a turn ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stop {
    EndTurn,
    Cancelled,
    /// It failed; why, as the person is told.
    Failed(String),
}

/// What carries a run's events to the client as the session `id`'s
/// updates, a session working in `root` whose calls are shown as `calls`
/// say, and the work that does, which ends once the sender is dropped.
pub(super) fn forward(
    out: Out,
    id: String,
    root: PathBuf,
    calls: Calls,
) -> (
    tokio::sync::mpsc::UnboundedSender<AgentEvent>,
    tokio::task::JoinHandle<()>,
) {
    let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let forwarding = tokio::spawn(async move {
        while let Some(event) = heard.recv().await {
            match event {
                AgentEvent::Message(message) => {
                    for update in pieces(&message, &root, &calls) {
                        super::send_update(&out, &id, update);
                    }
                }
                AgentEvent::HistoryReplaced(conversation) => {
                    if let Some(summary) = summary_of(&conversation) {
                        super::send_update(&out, &id, compacted(summary));
                    }
                }
                _ => {}
            }
        }
    });
    (events, forwarding)
}

/// What a streamed piece of `message` adds: its text and its reasoning,
/// the calls it asks for, and the answers to calls it carries.
pub(crate) fn pieces(message: &Message, root: &Path, shown: &Calls) -> Vec<v2::SessionUpdate> {
    let calls = (message.content.iter()).filter_map(|content| match content {
        MessageContent::ToolRequest(request) => {
            Some(super::tool_calls::requested(request, root, shown))
        }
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
pub(crate) fn replay(
    conversation: &Conversation,
    root: &Path,
    calls: &Calls,
) -> Vec<v2::SessionUpdate> {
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
                        Some(super::tool_calls::requested(request, root, calls))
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

/// The end of a replay: every update of the conversation before it was sent
/// again.
pub(crate) fn replayed() -> v2::SessionUpdate {
    v2::SessionUpdate::ReplayComplete(v2::ReplayComplete::new())
}

/// Where the conversation was compacted, with `summary`, the summary the
/// model is sent in its place.
pub(crate) fn compacted(summary: &Message) -> v2::SessionUpdate {
    let id = summary.id.clone().unwrap_or_default();
    v2::SessionUpdate::CompactionUpdate(
        v2::CompactionUpdate::new(id)
            .status(v2::CompactionStatus::Completed)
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
            Stop::Failed(_) => v2::StopReason::Error(v2::ErrorStopReason::new()),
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

/// That the session's information changed: the client reads where it
/// works again.
pub(crate) fn moved() -> v2::SessionUpdate {
    v2::SessionUpdate::SessionInfoUpdate(v2::SessionInfoUpdate::new())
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

/// What the client is told of what a part shows: ACP v2's own update for
/// each, given as JSON where the runtime's ACP types do not have it (a
/// display-only terminal, a child session).
pub(crate) fn shown(shown: &Shown) -> Value {
    match shown {
        Shown::Terminal(Terminal::Started { id, command, cwd }) => json!({
            "sessionUpdate": "terminal_update",
            "terminalId": id,
            "command": command,
            "cwd": cwd,
            "capabilities": { "cancel": {} },
        }),
        Shown::Terminal(Terminal::Ended {
            id,
            exit_code,
            signal,
        }) => json!({
            "sessionUpdate": "terminal_update",
            "terminalId": id,
            "exitStatus": { "exitCode": exit_code, "signal": signal },
            "capabilities": null,
        }),
        Shown::Subagent { id, title, running } => {
            let state = match running {
                true => {
                    serde_json::to_value(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
                }
                false => serde_json::to_value(v2::StateUpdate::Idle(v2::IdleStateUpdate::new())),
            }
            .unwrap_or(Value::Null);
            let mut update = json!({
                "sessionUpdate": "subagent_update",
                "sessionId": id,
                "state": state,
                "capabilities": running.then(|| json!({ "cancel": {} })),
            });
            if let Some(title) = title {
                update["title"] = Value::from(title.as_str());
            }
            update
        }
        Shown::Title(title) => typed(v2::SessionUpdate::SessionInfoUpdate(
            v2::SessionInfoUpdate::new().title(title.clone()),
        )),
        Shown::Moved => typed(moved()),
        Shown::Notice {
            severity,
            title,
            description,
        } => {
            let severity = match severity {
                Severity::Info => v2::NoticeSeverity::Info,
                Severity::Warning => v2::NoticeSeverity::Warning,
            };
            typed(v2::SessionUpdate::Notice(
                v2::Notice::new(severity, title.clone()).description(description.clone()),
            ))
        }
        // The list is told with the state it belongs to.
        Shown::Background => Value::Null,
    }
}

/// One entry of a state's background list.
pub(crate) fn item(item: &Item) -> Value {
    match item {
        Item::Terminal(id) => json!({ "type": "terminal", "terminalId": id }),
        Item::Subagent(id) => json!({ "type": "subagent", "sessionId": id }),
    }
}

fn typed(update: v2::SessionUpdate) -> Value {
    serde_json::to_value(update).unwrap_or(Value::Null)
}
