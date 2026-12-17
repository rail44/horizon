//! A session's messages as ACP's session updates.

use std::path::{Path, PathBuf};

use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema as v2;
use oi_kit_agent::events::AgentEvent;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::{Conversation, EffectiveRole, effective_role};

use crate::parts::{Calls, Item, Severity, Shown, Terminal};
use crate::record::Folded;

use super::rpc::Out;

/// How a turn ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stop {
    EndTurn,
    Cancelled,
    /// It failed; why, as the person is told.
    Failed(String),
    /// It has no model to run on until `rad-agent configure` gives it
    /// one; why, as the person is told.
    Unauthenticated(String),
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
                        out.update(&id, update);
                    }
                }
                AgentEvent::HistoryReplaced(conversation) => {
                    if let Some(summary) = summary_of(&conversation) {
                        out.update(&id, compacted(summary));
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
    // (The person's own, where it carried more than text: as they sent it.)
    let sent = (message.metadata)
        .operation_note(super::prompt::NAME, super::prompt::SENT)
        .and_then(|sent| serde_json::from_value::<Vec<v2::ContentBlock>>(sent.clone()).ok());
    let content = sent.unwrap_or_else(|| vec![v2::ContentBlock::from(text)]);
    let id = message_id(message);
    Some(if is_assistant(message) {
        v2::SessionUpdate::AgentMessage(v2::AgentMessage::new(id).content(content))
    } else {
        v2::SessionUpdate::UserMessage(v2::UserMessage::new(id).content(content))
    })
}

/// The conversation again, for a client that resumes the session: each
/// message whole, the calls it asked for and answered, what the judge
/// decided of each call, and where it was compacted. A message only the
/// model is sent (a cleared result's placeholder) says nothing of its
/// calls.
pub(crate) fn replay(folded: &Folded, root: &Path, calls: &Calls) -> Vec<v2::SessionUpdate> {
    let judged = crate::judge::kept(folded);
    (folded.conversation.iter())
        .flat_map(|message| {
            if message.is_compaction_summary() {
                return vec![compacted(message)];
            }
            let visible = message.is_user_visible();
            let calls = (message.content.iter())
                .filter(|_| visible)
                .flat_map(|content| match content {
                    MessageContent::ToolRequest(request) => {
                        let mut updates = vec![super::tool_calls::requested(request, root, calls)];
                        if let Some(verdict) = judged.get(&request.id) {
                            let title = crate::judge::title_of(request, calls);
                            updates.extend(shown(&verdict.shown(&title)));
                        }
                        updates
                    }
                    MessageContent::ToolResponse(response) => {
                        vec![super::tool_calls::answered(response)]
                    }
                    _ => Vec::new(),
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
            Stop::Failed(why) => {
                let mut failed = v2::ErrorStopReason::new();
                failed.error = Some(Box::new(v2::Error::new(-32603, why.clone())));
                v2::StopReason::Error(failed)
            }
            Stop::Unauthenticated(why) => {
                let mut failed = v2::ErrorStopReason::new();
                let mut error = v2::Error::auth_required();
                error.message.clone_from(why);
                failed.error = Some(Box::new(error));
                v2::StopReason::Error(failed)
            }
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

/// What the person is told of a changed configuration file the agent
/// cannot use: the settings from before are used.
pub(crate) fn configuration_not_used(why: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::Notice(
        v2::Notice::new(
            v2::NoticeSeverity::Warning,
            "The agent's configuration is not used",
        )
        .description(format!("{why} -- the settings from before are used")),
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

fn message_id(message: &Message) -> v2::MessageId {
    v2::MessageId::new(message.id.clone().unwrap_or_default())
}

fn is_assistant(message: &Message) -> bool {
    effective_role(message) == EffectiveRole::Assistant
}

/// What the client is told of what a part shows; nothing for a change of
/// the background list, which is told with the state it belongs to.
pub(crate) fn shown(shown: &Shown) -> Option<v2::SessionUpdate> {
    Some(match shown {
        Shown::Terminal(Terminal::Started { id, command, cwd }) => {
            v2::SessionUpdate::TerminalUpdate(
                v2::TerminalUpdate::new(id.as_str())
                    .command(command.as_str())
                    .cwd(v2::AbsolutePath::new(cwd.clone()))
                    .capabilities(
                        v2::TerminalCapabilities::new()
                            .cancel(v2::TerminalCancelCapabilities::new()),
                    ),
            )
        }
        Shown::Terminal(Terminal::Ended {
            id,
            exit_code,
            signal,
        }) => v2::SessionUpdate::TerminalUpdate(
            v2::TerminalUpdate::new(id.as_str())
                .exit_status(
                    v2::TerminalExitStatus::new()
                        .exit_code(exit_code.map(i64::from))
                        .signal(signal.clone()),
                )
                .capabilities(MaybeUndefined::Null),
        ),
        Shown::Subagent { id, title, running } => {
            let (state, capabilities) = match running {
                true => (
                    v2::StateUpdate::Running(v2::RunningStateUpdate::new()),
                    MaybeUndefined::Value(
                        v2::SubagentSessionCapabilities::new()
                            .cancel(v2::SessionCancelCapabilities::new()),
                    ),
                ),
                false => (
                    v2::StateUpdate::Idle(v2::IdleStateUpdate::new()),
                    MaybeUndefined::Null,
                ),
            };
            let mut update = v2::SubagentUpdate::new(id.as_str())
                .state(state)
                .capabilities(capabilities);
            if let Some(title) = title {
                update = update.title(title.as_str());
            }
            v2::SessionUpdate::SubagentUpdate(update)
        }
        Shown::Title(title) => {
            v2::SessionUpdate::SessionInfoUpdate(v2::SessionInfoUpdate::new().title(title.clone()))
        }
        Shown::Moved => moved(),
        Shown::Call {
            id,
            call,
            state,
            input,
            text,
        } => super::tool_calls::own(id, call, *state, input, text.as_deref()),
        Shown::Notice {
            severity,
            title,
            description,
        } => {
            let severity = match severity {
                Severity::Info => v2::NoticeSeverity::Info,
                Severity::Warning => v2::NoticeSeverity::Warning,
            };
            v2::SessionUpdate::Notice(
                v2::Notice::new(severity, title.clone()).description(description.clone()),
            )
        }
        Shown::Background => return None,
    })
}

/// One entry of a state's background list.
pub(crate) fn item(item: &Item) -> v2::BackgroundWork {
    match item {
        Item::Terminal(id) => {
            v2::BackgroundWork::Terminal(v2::BackgroundTerminal::new(id.as_str()))
        }
        Item::Subagent(id) => {
            v2::BackgroundWork::Subagent(v2::BackgroundSubagent::new(id.as_str()))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn told(shown: Shown) -> serde_json::Value {
        serde_json::to_value(super::shown(&shown).unwrap()).unwrap()
    }

    #[test]
    fn a_terminal_that_ended_and_a_child_at_rest_say_they_cannot_be_stopped() {
        let ended = told(Shown::Terminal(Terminal::Ended {
            id: "t".into(),
            exit_code: Some(4),
            signal: None,
        }));
        assert_eq!(
            ended,
            json!({ "sessionUpdate": "terminal_update", "terminalId": "t",
                    "exitStatus": { "exitCode": 4 }, "capabilities": null })
        );
        let child = |running| {
            told(Shown::Subagent {
                id: "s".into(),
                title: None,
                running,
            })
        };
        assert_eq!(
            child(false),
            json!({ "sessionUpdate": "subagent_update", "sessionId": "s",
                    "state": { "state": "idle" }, "capabilities": null })
        );
        assert_eq!(child(true)["capabilities"], json!({ "cancel": {} }));
    }

    #[test]
    fn a_change_of_the_background_list_is_no_update_of_its_own() {
        assert_eq!(shown(&Shown::Background), None);
    }
}
