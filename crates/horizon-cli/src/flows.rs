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
            "The flows there are to start by name from this session: each one's name, what it \
             is for, its file, and what keeps one that cannot be started from being started. A \
             flow works in this session's directory, or, where that is in a linked git \
             worktree, in the repository the worktree is of. It is looked for in \
             `.horizon/flows/<name>.toml` of that checkout, then in `flows/<name>.toml` beside \
             Horizon's config.toml; of two of a name, the checkout's is the one.",
            json!({"type": "object", "properties": {}, "additionalProperties": false}),
            true,
        ),
        (
            "flow_start",
            "Start a flow",
            "Starts a flow, which works where `flow_list` says: one of the flows listed, by \
             its `flow` name, or one written out as `definition` (TOML, or JSON as an object), \
             never both. `request` is what the whole flow is asked to do; each step's session \
             is told it. The flow is a session of its own, shown in Horizon's session list, \
             which answers with its id. This session is told in a message of its own, between \
             its turns, where the flow stops and when it has finished: end the turn rather \
             than wait for it. A flow that cannot be carried out is refused with why, and \
             nothing is started.",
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
        (
            "flow_status",
            "Show how a flow stands",
            "How a flow stands: whether it has finished, the steps it is at, each with its \
             state, why it waits or stopped there, and what its session said last.",
            json!({
                "type": "object",
                "properties": {
                    "flow": {"type": "string", "description": "The flow's id, as `flow_start` gave it."}
                },
                "required": ["flow"],
                "additionalProperties": false
            }),
            true,
        ),
        (
            "flow_answer",
            "Answer a flow that stopped",
            "Answers the session of the step a flow stopped at. The flow goes on by how the \
             session's turn after the answer ends. Only a step that stopped is answered, and \
             not one that failed. The session is told that an agent answered, not a person.",
            json!({
                "type": "object",
                "properties": {
                    "flow": {"type": "string", "description": "The flow's id, as `flow_start` gave it."},
                    "step": {"type": "string", "description": "The step it stopped at."},
                    "text": {"type": "string", "description": "What its session is told."}
                },
                "required": ["flow", "step", "text"],
                "additionalProperties": false
            }),
            false,
        ),
    ]
}

/// What an answer given with `flow_answer` begins with: the session it is
/// sent to has it as a user message.
const ANSWERED_BY_AGENT: &str =
    "This answer is from the agent session that started this flow. No person wrote it.";

/// Carries out the tool `name` with `input` for a session working in
/// `dir`, through the Horizon at `socket`: what it answers, or why not.
/// `token` is what the agent extension knows the session by, where it
/// gave one.
pub fn call(
    socket: &Path,
    dir: &Path,
    token: Option<&str>,
    name: &str,
    input: &Value,
) -> Result<Value, String> {
    let directory = dir.display().to_string();
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
    let needed = |key: &str| text(key).ok_or_else(|| format!("`{key}` is needed"));
    match name {
        "flow_list" => {
            let listed = run(socket, "list-flows", &[&directory])?;
            serde_json::from_str(&listed).map_err(|error| error.to_string())
        }
        "flow_status" => {
            let status = run(socket, "flow-status", &[&needed("flow")?])?;
            serde_json::from_str(&status).map_err(|error| error.to_string())
        }
        "flow_answer" => {
            let (flow, step, text) = (needed("flow")?, needed("step")?, needed("text")?);
            let text = format!("{ANSWERED_BY_AGENT}\n\n{text}");
            let answered = run(socket, "answer-flow", &[&flow, &step, &text])?;
            Ok(json!({"answered": answered}))
        }
        "flow_start" => {
            let request = needed("request")?;
            let mut named = json!({"prompt": request});
            if let Some(definition) = text("definition") {
                named["definition"] = Value::String(definition);
            }
            if let Some(token) = token {
                named["token"] = Value::String(token.to_owned());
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

/// Runs the flows extension's command `name` with `arguments`, each a
/// string, through the Horizon at `socket`: the text it answers.
fn run(socket: &Path, name: &str, arguments: &[&str]) -> Result<String, String> {
    let arguments: Vec<String> = arguments.iter().map(|argument| wave(argument)).collect();
    let answered = invoke(
        socket,
        "plugin-command",
        json!({"extension": "flows", "name": name, "arguments": arguments}),
    )?;
    match answered {
        EnvelopeBody::Answered { text } => Ok(text),
        other => Err(unexpected(other)),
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

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use horizon_control::contract::{CONTROL_VERSION, Envelope, HelloAck};
    use horizon_control::wire;

    use super::*;

    /// The session answered has the answer as a user message, which says
    /// itself that no person wrote it.
    #[test]
    fn an_agents_answer_says_no_person_wrote_it() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let horizon = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
            let ack = EnvelopeBody::HelloAck(HelloAck {
                control_version: CONTROL_VERSION,
                binary_id: "test".to_string(),
                capabilities: Vec::new(),
            });
            wire::write_envelope(&mut stream, &Envelope::new(hello.id, ack)).unwrap();
            let asked = wire::read_envelope(&mut reader).unwrap().unwrap();
            let text = "write".to_string();
            let answered = EnvelopeBody::Answered { text };
            wire::write_envelope(&mut stream, &Envelope::new(asked.id, answered)).unwrap();
            asked.body
        });
        let input = json!({"flow": "f1", "step": "write", "text": "on main"});
        let answered = call(&socket, dir.path(), None, "flow_answer", &input);
        assert_eq!(answered, Ok(json!({"answered": "write"})));
        let EnvelopeBody::Invoke(invoke) = horizon.join().unwrap() else {
            panic!("no command");
        };
        assert_eq!(invoke.args["name"], "answer-flow");
        let sent = invoke.args["arguments"][2].as_str().unwrap();
        assert!(sent.contains("No person wrote it"), "{sent}");
        assert!(sent.contains("on main"), "{sent}");
    }
}
