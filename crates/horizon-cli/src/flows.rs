//! Flows started and listed for an agent session, through the running
//! Horizon at its control socket: a flow is a session the flows extension
//! hosts (`docs/task-workflow-design.md`), started as `horizon new flows`
//! starts one, in the directory the agent session works in.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use horizon_control::contract::{EnvelopeBody, Invoke};
use serde_json::{Value, json};

use crate::client::Connection;
use crate::commands::wave;

/// How long the running Horizon may take to answer: a flow is answered
/// once its extension has read and checked it.
const ANSWERED_WITHIN: Duration = Duration::from_secs(30);

/// What an agent is offered: each tool's name, title, description, input
/// schema, and whether it only reads.
pub fn tools() -> Vec<(&'static str, &'static str, &'static str, Value, bool)> {
    vec![
        (
            "flow_list",
            "List flows",
            "The flows there are to start by name in this session's directory: each one's \
             name, what it is for, its file, and what keeps one that cannot be started from \
             being started. A flow is looked for in `.horizon/flows/<name>.toml` of the \
             checkout, then in `flows/<name>.toml` beside Horizon's config.toml; of two of a \
             name, the checkout's is the one.",
            json!({"type": "object", "properties": {}, "additionalProperties": false}),
            true,
        ),
        (
            "flow_start",
            "Start a flow",
            "Starts a flow in this session's directory: one of `flow_list` by its `flow` name, \
             or one written out as `definition` (TOML, or JSON as an object), never both. \
             `request` is what the whole flow is asked to do; each step's session is told it. \
             The flow is a session of its own, shown in Horizon's session list, which answers \
             with its id. A flow that cannot be carried out is refused with why, and nothing \
             is started.",
            json!({
                "type": "object",
                "properties": {
                    "flow": {"type": "string", "description": "The name of a flow to start."},
                    "definition": {
                        "type": "string",
                        "description": "A flow written out, to start in place of a named one."
                    },
                    "request": {"type": "string", "description": "What the flow is asked to do."}
                },
                "required": ["request"],
                "additionalProperties": false
            }),
            false,
        ),
    ]
}

/// Carries out the tool `name` with `input` for a session working in
/// `dir`, through the Horizon at `socket`: what it answers, or why not.
pub fn call(socket: &Path, dir: &Path, name: &str, input: &Value) -> Result<Value, String> {
    let directory = dir.display().to_string();
    match name {
        "flow_list" => {
            let answered = invoke(
                socket,
                "plugin-command",
                json!({
                    "extension": "flows",
                    "name": "list-flows",
                    "arguments": [wave(&directory)],
                }),
            )?;
            match answered {
                EnvelopeBody::Answered { text } => {
                    serde_json::from_str(&text).map_err(|error| error.to_string())
                }
                other => Err(unexpected(other)),
            }
        }
        "flow_start" => {
            let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
            let request = text("request").ok_or("`request` is needed")?;
            let mut named = json!({"prompt": request});
            if let Some(definition) = text("definition") {
                named["definition"] = Value::String(definition);
            }
            let arguments: Vec<String> = text("flow").into_iter().collect();
            let answered = invoke(
                socket,
                "new",
                json!({
                    "plugin": "flows",
                    "arguments": arguments,
                    "named": named,
                    "directory": directory,
                    "activate": false,
                }),
            )?;
            match answered {
                EnvelopeBody::Ok {
                    session_id: Some(id),
                } => Ok(json!({"session_id": id})),
                other => Err(unexpected(other)),
            }
        }
        _ => Err(format!("no tool `{name}`")),
    }
}

/// Asks the Horizon at `socket` to carry out `command` with `args`: its
/// answer, or why there is none. A refusal is its message.
fn invoke(socket: &Path, command: &str, args: Value) -> Result<EnvelopeBody, String> {
    let unreached = |error: String| {
        format!(
            "flows are carried out by the running Horizon, and none answers at {}: {error}",
            socket.display()
        )
    };
    let stream = UnixStream::connect(socket).map_err(|error| unreached(error.to_string()))?;
    let set = stream.set_read_timeout(Some(ANSWERED_WITHIN));
    set.map_err(|error| error.to_string())?;
    let read = stream.try_clone().map_err(|error| error.to_string())?;
    let mut connection = Connection::new(BufReader::new(read), stream);
    connection
        .handshake()
        .map_err(|error| unreached(error.to_string()))?;
    let invoke = Invoke {
        command: command.to_string(),
        args,
    };
    let answered = connection
        .send_request(crate::commands::Request::Invoke(invoke))
        .map_err(|error| error.to_string())?;
    match answered {
        EnvelopeBody::Error(error) => Err(error.message),
        answered => Ok(answered),
    }
}

fn unexpected(answered: EnvelopeBody) -> String {
    format!("an answer of another kind: {answered:?}")
}

/// The control socket a server started by an agent reaches.
pub fn socket() -> PathBuf {
    crate::cli::resolve_socket_path(None, std::env::var("HORIZON_SOCKET").ok())
}
