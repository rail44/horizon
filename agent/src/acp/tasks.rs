//! Task children (docs/agent-oikit-runtime-design.md, "task の子"): the
//! `task` tool starts a session of its own for a prompt, and oi-kit's
//! subagent operation waits for it, several at once, and hands its last
//! reply back to the session that started it. A child starts from the
//! prompt alone, on its parent's model, effort and approval mode, in its
//! parent's directory; an `explore` child writes nowhere, a `general` one
//! has its parent's tools. A child starts no child of its own.
//!
//! A child is recorded as a session whose header names its parent; it is
//! not listed. Its parent's client is told of it with `subagent_update`, and
//! its questions to a person are asked under its own session id, which the
//! client shows on its parent's.

use std::sync::Arc;

use agent_client_protocol_schema::v2;
use async_trait::async_trait;
use oi_kit_agent::machine::MachineSession;
use oi_kit_agent::operation::{Emitter, OperationStream};
use oi_kit_agent::subagent::{SubagentOutcome, SubagentRunner, SubagentUpdate};
use oi_kit_agent::tool::ToolProvider;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use rmcp::model::{CallToolRequestParams, CallToolResult, ErrorData, Tool};
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::options::{self, CONTINUATION, MODE};
use super::updates::Stop;
use super::{Agent, Session};
use crate::provider::effort_word;
use crate::record::{Entry, Record, Section, Task, TitleBy};
use crate::tools::{HasPlace, output};
use crate::turn::{EXPLORE, GENERAL, Loaded};

/// The name of the tool.
pub(crate) const TOOL: &str = "task";
/// The key of a `task` result that names the child it started.
const STARTED: &str = "taskSessionId";

/// `task`'s input.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    /// A few words saying what the task is, shown to the person.
    description: String,
    /// The whole task: the child sees nothing but this, so it says
    /// everything the child needs (what to find or do, where, what to
    /// report back).
    prompt: String,
    /// `explore` (the default) reads and searches and writes nowhere;
    /// `general` has this session's tools.
    #[serde(default)]
    role: Option<String>,
}

/// The `task` tool, for a session a person started.
pub(crate) struct Tasks {
    agent: Arc<Agent>,
}

impl Tasks {
    pub(crate) fn new(agent: Arc<Agent>) -> Self {
        Self { agent }
    }
}

fn definition() -> Tool {
    let schema = serde_json::to_value(schemars::schema_for!(Input)).unwrap_or_default();
    let schema = match schema {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    Tool::new(
        TOOL,
        "Start a task: a session of its own that works on `prompt` and reports back. It \
         starts with nothing but the prompt, so say everything it needs. Use it to keep a \
         broad search or a separable piece of work out of this conversation; several `task` \
         calls in one reply run at once. Role `explore` (the default) reads, searches and \
         runs sandboxed commands and writes nowhere; `general` has this session's tools, and \
         works in this session's directory, so give parallel tasks separate files. A task \
         starts no task of its own. Its final reply comes back to you when it ends."
            .to_string(),
        Arc::new(schema),
    )
}

#[async_trait]
impl ToolProvider<Loaded> for Tasks {
    async fn tools(&self, _session: &Loaded) -> anyhow::Result<Vec<Tool>> {
        Ok(vec![definition()])
    }

    async fn call(
        &self,
        session: &Loaded,
        _request_id: &str,
        call: CallToolRequestParams,
        _emit: &Emitter,
    ) -> Result<CallToolResult, ErrorData> {
        if call.name != TOOL {
            return Ok(output::error(format!("no tool `{}`", call.name)).into_result());
        }
        let arguments = Value::Object(call.arguments.unwrap_or_default());
        let input: Input = match serde_json::from_value(arguments) {
            Ok(input) => input,
            Err(error) => {
                return Ok(output::error(format!("invalid task input: {error}")).into_result());
            }
        };
        let role = input.role.clone().unwrap_or_else(|| EXPLORE.to_string());
        if ![EXPLORE, GENERAL].contains(&role.as_str()) {
            let message = format!("no role `{role}`: `explore` or `general`");
            return Ok(output::error(message).into_result());
        }
        let child = match self.agent.start_task(session, &input, &role) {
            Ok(child) => child,
            Err(why) => return Ok(output::error(why).into_result()),
        };
        let body = json!({
            STARTED: child,
            "description": input.description,
            "role": role,
            "message": "The task started; its report comes back when it ends.",
        });
        Ok(output::Response::succeeded(body).into_result())
    }
}

/// Runs the children `task` started, for the session that started them.
pub(crate) struct Children {
    agent: Arc<Agent>,
}

impl Children {
    pub(crate) fn new(agent: Arc<Agent>) -> Self {
        Self { agent }
    }
}

#[async_trait]
impl SubagentRunner<Loaded> for Children {
    fn requested_subagent_session_ids(&self, _parent: &Loaded, message: &Message) -> Vec<String> {
        started(message)
    }

    async fn start(
        &self,
        parent: &Loaded,
        child: &str,
        cancel: CancellationToken,
    ) -> OperationStream<'static, SubagentUpdate> {
        let (agent, parent, child) = (
            self.agent.clone(),
            parent.id().to_string(),
            child.to_string(),
        );
        Box::pin(futures::stream::once(async move {
            SubagentUpdate::Finished(agent.run_task(&parent, &child, cancel).await)
        }))
    }
}

impl Agent {
    /// Records a child of `parent` for `input` in role `role`: its prompt,
    /// and the parent's model, effort and approval mode, the continuation
    /// check off. Its id, or why it was not started.
    fn start_task(&self, parent: &Loaded, input: &Input, role: &str) -> Result<String, String> {
        let models = self.models.as_ref().map_err(Clone::clone)?;
        let selection = options::selection(models, &parent.folded, self.decisions.is_some());
        let id = uuid::Uuid::new_v4().to_string();
        let cwd = parent.place().root().to_path_buf();
        let task = Task {
            parent: parent.id().to_string(),
            role: role.to_string(),
        };
        let record = Record::create_with(&self.dir, &id, &cwd, Some(task))
            .map_err(|error| error.to_string())?;
        let mut sections = crate::turn::first_sections(&cwd);
        sections.push(Section {
            name: "role".to_string(),
            text: Some(role_text(role)),
        });
        let mut entries = vec![
            Entry::Prompt { sections },
            Entry::Title {
                title: input.description.clone(),
                by: TitleBy::Task,
            },
            Entry::ModelChange {
                provider: selection.choice.provider.clone(),
                model: selection.choice.model.clone(),
            },
            Entry::OptionChange {
                config_id: MODE.to_string(),
                value: Value::from(if selection.auto { "auto" } else { "ask" }),
            },
            Entry::OptionChange {
                config_id: CONTINUATION.to_string(),
                value: Value::Bool(false),
            },
        ];
        if let Some(effort) = selection.effort {
            entries.push(Entry::ThinkingLevelChange {
                level: effort_word(effort).to_string(),
            });
        }
        entries.push(Entry::Message {
            message: Message::user()
                .with_text(&input.prompt)
                .with_generated_id_if_missing(),
        });
        record.append(entries).map_err(|error| error.to_string())?;
        // The client is told of the child before anything of it.
        self.tell_task(parent.id(), &id, Some(&input.description), "running");
        Ok(id)
    }

    /// Runs child `child` of `parent` until its turn ends; what it ends
    /// with.
    async fn run_task(
        self: Arc<Self>,
        parent: &str,
        child: &str,
        cancel: CancellationToken,
    ) -> SubagentOutcome {
        let record = Record::at(&self.dir, child);
        let header = match record.header() {
            Ok(header) => header,
            Err(error) => return SubagentOutcome::Failed(error.to_string()),
        };
        // A `general` child works with its parent's client tools.
        let handed = (header.task.as_ref())
            .filter(|task| task.role == GENERAL)
            .and_then(|_| self.held(parent))
            .and_then(|session| session.store.client_tools.clone());
        let session = self.hold_task(child, record, &header.cwd, handed);
        self.tell_task(parent, child, None, "running");
        let stop = self.settle(child, &session, None, &cancel).await;
        let outcome = match stop {
            Stop::EndTurn => SubagentOutcome::Completed(report(&session)),
            Stop::Cancelled => SubagentOutcome::Cancelled,
            Stop::Failed(why) => SubagentOutcome::Failed(why),
        };
        self.tell_task(parent, child, None, "idle");
        self.release(child);
        outcome
    }

    /// Tells `parent`'s client of its child `child`: its description when
    /// it is first told, and its state.
    fn tell_task(&self, parent: &str, child: &str, description: Option<&str>, state: &str) {
        let state = match state {
            "running" => {
                serde_json::to_value(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
            }
            _ => serde_json::to_value(v2::StateUpdate::Idle(v2::IdleStateUpdate::new())),
        }
        .unwrap_or(Value::Null);
        let mut update = json!({
            "sessionUpdate": "subagent_update",
            "sessionId": child,
            "state": state,
        });
        if let Some(description) = description {
            update["title"] = Value::from(description);
        }
        (self.out).notify(
            v2::CLIENT_METHOD_NAMES.session_update,
            json!({ "sessionId": parent, "update": update }),
        );
    }
}

/// The children the `task` results of `message` started.
fn started(message: &Message) -> Vec<String> {
    (message.content.iter())
        .filter_map(|content| match content {
            MessageContent::ToolResponse(response) => response.tool_result.as_ref().ok(),
            _ => None,
        })
        .filter_map(|result| result.structured_content.as_ref()?.get(STARTED)?.as_str())
        .map(str::to_string)
        .collect()
}

/// The child's last reply, as its parent is given it.
fn report(session: &Session) -> String {
    let reply = (session.store.load().ok()).and_then(|loaded| {
        (loaded.folded.conversation.iter())
            .rev()
            .find(|message| {
                message.role == rmcp::model::Role::Assistant
                    && message.is_agent_visible()
                    && !message.as_concat_text().trim().is_empty()
            })
            .map(Message::as_concat_text)
    });
    reply.unwrap_or_else(|| "The task ended without a reply.".to_string())
}

/// What a child is told of its role, as its system prompt's last section.
fn role_text(role: &str) -> String {
    let common = "You are a task another agent session started for the prompt that follows. \
         Work on it alone: no person reads this conversation, and you cannot ask the session \
         that started you anything. Your final reply is all it receives, so make it the \
         complete report: what you found or did, where (paths and lines), and anything left \
         undone.";
    match role {
        EXPLORE => format!(
            "{common} You read, search and run sandboxed commands, and write nowhere: report \
             what you find rather than changing anything."
        ),
        _ => common.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_names_the_child_it_started() {
        let result = output::Response::succeeded(json!({ STARTED: "child-1", "role": "explore" }))
            .into_result();
        let message = Message::user().with_tool_response("call", Ok(result));
        assert_eq!(started(&message), ["child-1"]);
        let other = Message::user().with_tool_response(
            "other",
            Ok(output::Response::succeeded(json!({ "x": 1 })).into_result()),
        );
        assert!(started(&other).is_empty());
    }
}
