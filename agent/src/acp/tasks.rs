//! Task children (docs/agent-oikit-runtime-design.md, "task の子"): the
//! `task` tool starts a session of its own for a prompt, which runs in the
//! background, apart from its parent's turns; its last reply is told to the
//! parent as background work that ended (`tools::jobs`), and `task_stop`
//! stops it. A child starts from the prompt alone, on its parent's model,
//! effort and approval mode, in its parent's directory; an `explore` child
//! writes nowhere, a `general` one has its parent's tools. A child starts no
//! child of its own.
//!
//! A child is recorded as a session whose header names its parent; it is
//! not listed. Its parent's client is told of it with `subagent_update`, and
//! lists it in the parent's background work while it runs; its questions to
//! a person are asked under its own session id, which the client shows on
//! its parent's.

use std::sync::Arc;

use agent_client_protocol_schema::v2;
use async_trait::async_trait;
use oi_kit_agent::machine::MachineSession;
use oi_kit_agent::operation::Emitter;
use oi_kit_agent::tool::ToolProvider;
use oi_kit_provider_types::conversation::message::Message;
use rmcp::model::{CallToolRequestParams, CallToolResult, ErrorData, Tool};
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::options::{self, CONTINUATION, MODE};
use super::updates::Stop;
use super::{Agent, Session};
use crate::provider::effort_word;
use crate::record::{Entry, Record, Section, Task};
use crate::titles;
use crate::tools::jobs::{TASK_TAG, TaskEnding};
use crate::tools::{HasPlace, output};
use crate::turn::{EXPLORE, GENERAL, Loaded};

/// The name of the tool.
pub(crate) const TOOL: &str = "task";
/// The tool that stops a child.
const STOP_TOOL: &str = "task_stop";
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

/// `task_stop`'s input.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StopInput {
    /// The task to stop, as `task` named it.
    task_id: String,
}

/// The `task` and `task_stop` tools, for a session a person started.
pub(crate) struct Tasks {
    agent: Arc<Agent>,
}

impl Tasks {
    pub(crate) fn new(agent: Arc<Agent>) -> Self {
        Self { agent }
    }
}

fn schema<T: JsonSchema>() -> Arc<serde_json::Map<String, Value>> {
    match serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default() {
        Value::Object(map) => Arc::new(map),
        _ => Arc::default(),
    }
}

fn definitions() -> Vec<Tool> {
    vec![
        Tool::new(
            TOOL,
            format!(
                "Start a task: a session of its own that works on `prompt` in the background \
                 and reports back. It starts with nothing but the prompt, so say everything it \
                 needs. Use it to keep a broad search or a separable piece of work out of this \
                 conversation; several tasks run at once. Role `explore` (the default) reads, \
                 searches and runs sandboxed commands and writes nowhere; `general` has this \
                 session's tools, and works in this session's directory, so give parallel \
                 tasks separate files. A task starts no task of its own. The call returns at \
                 once; the task's final reply comes to you in a <{TASK_TAG}> message when it \
                 ends, and wakes you if you have ended your turn. Do not wait or poll for it, \
                 or do its work yourself: go on with what does not need it, or tell the person \
                 what you started and end your turn. `task_stop` stops a task."
            ),
            schema::<Input>(),
        ),
        Tool::new(
            STOP_TOOL,
            "Stop a task `task` started, by its id. You are not told of it again.".to_string(),
            schema::<StopInput>(),
        ),
    ]
}

#[async_trait]
impl ToolProvider<Loaded> for Tasks {
    async fn tools(&self, _session: &Loaded) -> anyhow::Result<Vec<Tool>> {
        Ok(definitions())
    }

    async fn call(
        &self,
        session: &Loaded,
        _request_id: &str,
        call: CallToolRequestParams,
        _emit: &Emitter,
    ) -> Result<CallToolResult, ErrorData> {
        let arguments = Value::Object(call.arguments.unwrap_or_default());
        if call.name == STOP_TOOL {
            let input: StopInput = match serde_json::from_value(arguments) {
                Ok(input) => input,
                Err(error) => {
                    let message = format!("invalid task_stop input: {error}");
                    return Ok(output::error(message).into_result());
                }
            };
            let id = input.task_id;
            let stopped = session.place().jobs().stop_task(&id).await;
            let answer = match stopped {
                true => output::Response::succeeded(json!({
                    "stopped": id,
                    "message": format!("{id} was stopped; you will not be told of it again"),
                })),
                false => output::error(format!("no task {id} is running")),
            };
            return Ok(answer.into_result());
        }
        if call.name != TOOL {
            return Ok(output::error(format!("no tool `{}`", call.name)).into_result());
        }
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
        let jobs = session.place().jobs().clone();
        let id = uuid::Uuid::new_v4().to_string();
        if let Err(why) = self.agent.start_task(session, &id, &input, &role) {
            return Ok(output::error(why).into_result());
        }
        let (agent, parent) = (self.agent.clone(), session.id().to_string());
        // Kept once the client was told of it, which is before it is listed.
        let child = match jobs.adopt_task(&id, &input.description) {
            Ok(child) => child,
            Err(why) => {
                agent.tell_task(&parent, &id, None, "idle");
                return Ok(output::error(why).into_result());
            }
        };
        // The list of the parent's background work, with the child.
        agent.repeat_state(&parent);
        let child_id = id.clone();
        tokio::spawn(async move {
            let stop = child.stop.clone();
            let ending = agent.clone().run_task(&parent, &child_id, stop).await;
            jobs.task_ended(child, &child_id, ending);
        });
        let body = json!({
            STARTED: id,
            "description": input.description,
            "role": role,
            "message": format!(
                "The task runs in the background as {id}. Its final reply comes to you in a \
                 <{TASK_TAG}> message when it ends; do not wait or poll for it. Stop it with \
                 `task_stop`."
            ),
        });
        Ok(output::Response::succeeded(body).into_result())
    }
}

impl Agent {
    /// Records child `id` of `parent` for `input` in role `role`: its
    /// prompt, and the parent's model, effort and approval mode, the
    /// continuation check off; or why it was not started.
    fn start_task(
        &self,
        parent: &Loaded,
        id: &str,
        input: &Input,
        role: &str,
    ) -> Result<(), String> {
        let models = self.models.as_ref().map_err(Clone::clone)?;
        let selection = options::selection(models, &parent.folded, self.decisions.is_some());
        let cwd = parent.place().root().to_path_buf();
        let task = Task {
            parent: parent.id().to_string(),
            role: role.to_string(),
        };
        let record = Record::create_with(&self.dir, id, &cwd, Some(task))
            .map_err(|error| error.to_string())?;
        let mut sections = crate::turn::first_sections(&cwd);
        sections.push(Section {
            name: "role".to_string(),
            text: Some(role_text(role)),
        });
        let mut entries = vec![
            Entry::Prompt { sections },
            Entry::from(
                titles::Given {
                    title: input.description.clone(),
                    by: titles::By::Task,
                }
                .state(),
            ),
            Entry::ModelChange {
                provider: selection.choice.provider.clone(),
                model: selection.choice.model.clone(),
            },
            Entry::OptionChange {
                config_id: MODE.to_string(),
                value: Value::from(selection.mode.id()),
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
        self.tell_task(parent.id(), id, Some(&input.description), "running");
        Ok(())
    }

    /// Runs child `child` of `parent` until its turn ends; how it ended, or
    /// `None` when `cancel` stopped it.
    async fn run_task(
        self: Arc<Self>,
        parent: &str,
        child: &str,
        cancel: CancellationToken,
    ) -> Option<TaskEnding> {
        let record = Record::at(&self.dir, child);
        let header = match record.header() {
            Ok(header) => header,
            Err(error) => return Some(TaskEnding::Failed(error.to_string())),
        };
        // A `general` child works with its parent's client tools.
        let handed = (header.task.as_ref())
            .filter(|task| task.role == GENERAL)
            .and_then(|_| self.held(parent))
            .and_then(|session| session.store.client_tools.clone());
        let session = self.hold_task(child, record, &header.cwd, handed);
        self.tell_task(parent, child, None, "running");
        let stop = self.settle(child, &session, None, &cancel).await;
        let ending = match stop {
            _ if cancel.is_cancelled() => None,
            Stop::EndTurn => Some(TaskEnding::Completed(report(&session))),
            Stop::Cancelled => Some(TaskEnding::Failed("it was cancelled".to_string())),
            Stop::Failed(why) => Some(TaskEnding::Failed(why)),
        };
        self.tell_task(parent, child, None, "idle");
        self.release(child);
        ending
    }

    /// Tells `parent`'s client of its child `child`: its description when
    /// it is first told, and its state; a running child can be stopped.
    pub(super) fn tell_task(
        &self,
        parent: &str,
        child: &str,
        description: Option<&str>,
        state: &str,
    ) {
        let running = state == "running";
        let state = match running {
            true => serde_json::to_value(v2::StateUpdate::Running(v2::RunningStateUpdate::new())),
            false => serde_json::to_value(v2::StateUpdate::Idle(v2::IdleStateUpdate::new())),
        }
        .unwrap_or(Value::Null);
        let mut update = json!({
            "sessionUpdate": "subagent_update",
            "sessionId": child,
            "state": state,
            "capabilities": running.then(|| json!({ "cancel": {} })),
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
