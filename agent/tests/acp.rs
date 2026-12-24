//! The agent's binary over ACP, as a client starts it: a process on its own
//! standard input and output, its sessions in a directory of the test's,
//! its model an OpenAI-wire endpoint the test serves.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use fixtures::git;

mod fixtures;

/// The agent's process and what it says.
struct Agent {
    child: Child,
    input: Option<ChildStdin>,
    said: mpsc::Receiver<Value>,
    next_id: u64,
}

impl Agent {
    fn start(dir: &Path, key: Option<&str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rad-agent"));
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .env("RAD_AGENT_CONFIG", dir.join("config.toml"))
            .env("RAD_AGENT_SESSIONS_DIR", dir.join("sessions"))
            // The user's skills are the test's own.
            .env("HOME", dir.join("home"))
            // So is the git configuration the agent's tools read: the
            // machine's global and system files are not a test's to read (a
            // global `core.hooksPath` would run its hooks from the agent's
            // git in a fixture repository).
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        // The keys are a file of the test's own, not the machine's keystore.
        let set_up = dir.join("providers.toml");
        let written = std::fs::read_to_string(&set_up).unwrap_or_default();
        if !written.starts_with("keys") {
            std::fs::write(&set_up, format!("keys = \"file\"\n{written}")).unwrap();
        }
        if let Some(key) = key {
            let keys = format!("local = \"{key}\"\nsmall = \"{key}\"\ndecider = \"{key}\"\n");
            std::fs::write(dir.join("keys.toml"), keys).unwrap();
        }
        let mut child = command.spawn().expect("start rad-agent");
        let output = child.stdout.take().unwrap();
        let (said_tx, said) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { return };
                if said_tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    return;
                }
            }
        });
        Self {
            input: child.stdin.take(),
            child,
            said,
            next_id: 0,
        }
    }

    fn send(&mut self, message: Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    /// Asks `method`; the result, the messages before it kept in `heard`.
    fn ask(&mut self, method: &str, params: Value, heard: &mut Vec<Value>) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let message = self.next();
            if message["id"] == json!(id) {
                assert!(message.get("error").is_none(), "{method}: {message}");
                return message["result"].clone();
            }
            heard.push(message);
        }
    }

    fn next(&self) -> Value {
        self.said
            .recv_timeout(Duration::from_secs(20))
            .expect("the agent said nothing more")
    }

    /// The session updates until one `stop` accepts, that one included.
    fn updates_until(&self, heard: &mut Vec<Value>, stop: impl Fn(&Value) -> bool) {
        loop {
            let message = self.next();
            let done = stop(&message);
            heard.push(message);
            if done {
                return;
            }
        }
    }

    /// Closes its input and waits for it to end.
    fn end(mut self) -> std::process::ExitStatus {
        drop(self.input.take());
        self.child.wait().unwrap()
    }
}

fn update(message: &Value) -> &Value {
    &message["params"]["update"]
}

fn kind(message: &Value) -> &str {
    update(message)["sessionUpdate"].as_str().unwrap_or("")
}

fn is_idle(message: &Value) -> bool {
    kind(message) == "state_update" && update(message)["state"] == "idle"
}

/// One answer of the endpoint a test serves.
#[derive(Clone)]
enum Reply {
    /// A text answer, streamed in these pieces.
    Text(&'static [&'static str]),
    /// A call of one tool, with its arguments.
    Call(&'static str, &'static str, Value),
    /// The reply, said to have used this many tokens.
    Using(u64, Box<Reply>),
    /// The reply, sent after this long; others are answered meanwhile.
    After(Duration, Box<Reply>),
    /// A call of `task_stop`, with this id, on the task the request's
    /// history started.
    StopTask(&'static str),
}

/// Serves one chat completion on OpenAI's wire, streamed as `pieces`, to
/// each request; the URL to reach it at.
fn serve_completions(pieces: &'static [&'static str]) -> String {
    serve_completions_telling(pieces).0
}

/// [`serve_completions`], and the body of each request it is sent.
fn serve_completions_telling(pieces: &'static [&'static str]) -> (String, mpsc::Receiver<Value>) {
    serve_script(vec![Reply::Text(pieces)])
}

/// What a request for a session's title says.
const TITLE_ASKED: &str = "You name sessions of a coding agent";

/// The title the endpoint gives when model `model` is asked for one,
/// quoted and closed as a model may give it.
fn title_given(model: &str) -> &'static str {
    Box::leak(format!("\"Title by {model}.\"").into_boxed_str())
}

/// Serves `replies` one a request, in order, the last to every request
/// after; the URL to reach it at, and the body of each request. Its model
/// listing lists no model.
fn serve_script(replies: Vec<Reply>) -> (String, mpsc::Receiver<Value>) {
    serve_endpoint(replies, json!({ "data": [] }))
}

/// [`serve_script`], with `listing` its answer to `GET /models`.
fn serve_endpoint(replies: Vec<Reply>, listing: Value) -> (String, mpsc::Receiver<Value>) {
    serve_routed(Vec::new(), replies, listing)
}

/// The id of the task `text`, a request, says was started last.
fn started_task(text: &str) -> Option<String> {
    let at = text.rfind("taskSessionId")?;
    let rest = &text[at + "taskSessionId".len()..];
    let start = rest.find(|c: char| c.is_ascii_hexdigit())?;
    Some(rest[start..start + 36].to_string())
}

/// The marker of a task child's requests: its role's section.
const CHILD_ASKS: &str = "You are a task another agent session started";

/// [`serve_script`], a request taken by the first of `routes` whose text it
/// has, and answered from that route's replies in order; the rest from
/// `replies`. Sessions that run at once are answered apart.
fn serve_routed(
    routes: Vec<(&'static str, Vec<Reply>)>,
    replies: Vec<Reply>,
    listing: Value,
) -> (String, mpsc::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (bodies, sent) = mpsc::channel();
    std::thread::spawn(move || {
        let mut served = 0;
        let mut taken = vec![0; routes.len() + 1];
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            let mut listed = false;
            // (A request the agent gave up before it sent it whole, as when
            // its turn is cancelled, is none to answer.)
            let mut whole = true;
            loop {
                let mut line = String::new();
                if !matches!(reader.read_line(&mut line), Ok(read) if read > 0) {
                    whole = false;
                    break;
                }
                if line.starts_with("GET ") {
                    listed = true;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            if !whole {
                continue;
            }
            if listed {
                let body = listing.to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                continue;
            }
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_err() {
                continue;
            }
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let text = body.to_string();
            // A session's title is asked for beside its turn: answered on
            // its own, out of the script and the bodies the turns send.
            let mut reply = if text.contains(TITLE_ASKED) {
                let model = body["model"].as_str().unwrap_or_default();
                Reply::Text(Box::leak(Box::new([title_given(model)])))
            } else {
                let _ = bodies.send(body);
                served += 1;
                let route = (routes.iter()).position(|(marker, _)| text.contains(marker));
                let script = route.map_or(&replies, |route| &routes[route].1);
                let at = &mut taken[route.unwrap_or(routes.len())];
                *at += 1;
                script[(*at - 1).min(script.len() - 1)].clone()
            };
            let mut used = 7;
            let mut delay = Duration::ZERO;
            if let Reply::After(wait, inner) = reply {
                delay = wait;
                reply = *inner;
            }
            if let Reply::Using(tokens, inner) = reply {
                used = tokens;
                reply = *inner;
            }
            if let Reply::StopTask(id) = reply {
                let child = started_task(&text).expect("a task was started");
                reply = Reply::Call(id, "task_stop", json!({ "task_id": child }));
            }
            let mut response = String::from(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            );
            let chunk = |delta: Value, finish: Value| {
                json!({
                    "id": format!("chatcmpl-{served}"), "object": "chat.completion.chunk",
                    "model": "m",
                    "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
                })
            };
            let finish = match reply {
                Reply::Text(pieces) => {
                    for piece in pieces {
                        let delta = json!({ "role": "assistant", "content": piece });
                        response.push_str(&format!("data: {}\n\n", chunk(delta, Value::Null)));
                    }
                    "stop"
                }
                Reply::Call(id, name, arguments) => {
                    let delta = json!({ "role": "assistant", "tool_calls": [{
                        "index": 0, "id": id, "type": "function",
                        "function": { "name": name, "arguments": arguments.to_string() },
                    }] });
                    response.push_str(&format!("data: {}\n\n", chunk(delta, Value::Null)));
                    "tool_calls"
                }
                Reply::Using(..) | Reply::After(..) | Reply::StopTask(..) => {
                    unreachable!("a reply says its usage and delay once")
                }
            };
            let mut last = chunk(json!({}), json!(finish));
            last["usage"] = json!({
                "prompt_tokens": used - 2, "completion_tokens": 2, "total_tokens": used,
            });
            response.push_str(&format!("data: {last}\n\ndata: [DONE]\n\n"));
            // Answered on a thread of its own, so a late reply holds no other.
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    (format!("http://{address}/v1"), sent)
}

fn configure(dir: &Path, base_url: &str) {
    configure_trusting(dir, base_url, None);
}

/// `configure`, with `trusted` the one project trusted to add to the
/// prompt.
fn configure_trusting(dir: &Path, base_url: &str, trusted: Option<&Path>) {
    let trusted = trusted.map_or_else(String::new, |trusted| {
        format!("trusted_projects = [\"{}\"]\n", trusted.display())
    });
    std::fs::write(
        dir.join("config.toml"),
        format!("{trusted}default_model = {{ provider = \"local\", model = \"m\" }}\n"),
    )
    .unwrap();
    endpoint(dir, "local", base_url);
}

/// Sets up the provider `name`: an endpoint at `base_url` that is reached
/// with a key, as `rad-agent configure` writes its file.
fn endpoint(dir: &Path, name: &str, base_url: &str) {
    let providers = dir.join("providers");
    std::fs::create_dir_all(&providers).unwrap();
    let file = json!({
        "name": name, "engine": "openai", "display_name": name,
        "base_url": base_url, "models": [],
    });
    std::fs::write(providers.join(format!("{name}.json")), file.to_string()).unwrap();
}

#[test]
fn a_session_is_started_prompted_listed_and_resumed_by_another_process() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), &serve_completions(&["Hel", "lo"]));
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();

    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    assert_eq!(initialized["protocolVersion"], json!(2));
    assert!(
        initialized["capabilities"]["session"].is_object(),
        "{initialized}"
    );

    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/tmp", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    uuid::Uuid::parse_str(&session).expect("a session id is a UUID");

    let accepted = agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "hello" }] }),
        &mut heard,
    );
    assert!(accepted["messageId"].is_string(), "{accepted}");
    agent.updates_until(&mut heard, is_idle);

    // The options come again once the models are listed, whenever that is.
    let kinds: Vec<&str> = (heard.iter().map(kind))
        .filter(|kind| *kind != "config_option_update")
        .collect();
    assert_eq!(kinds.first(), Some(&"user_message"), "{kinds:?}");
    assert!(kinds.contains(&"agent_message_chunk"), "{kinds:?}");
    let streamed: String = (heard.iter())
        .filter(|message| kind(message) == "agent_message_chunk")
        .map(|message| update(message)["content"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(streamed, "Hello");
    let answer = (heard.iter())
        .find(|message| kind(message) == "agent_message")
        .expect("the whole answer");
    assert_eq!(update(answer)["content"][0]["text"], json!("Hello"));
    let last = heard.last().unwrap();
    assert_eq!(update(last)["stopReason"], json!("end_turn"), "{last}");
    // The pieces and the whole answer are one message.
    let chunk = heard
        .iter()
        .find(|message| kind(message) == "agent_message_chunk")
        .unwrap();
    assert_eq!(update(chunk)["messageId"], update(answer)["messageId"]);

    // The title is made beside the turn, from the first request.
    let titled = |message: &Value| {
        kind(message) == "session_info_update" && update(message)["title"] == json!("Title by m")
    };
    if !heard.iter().any(titled) {
        agent.updates_until(&mut heard, titled);
    }

    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(listed["sessions"][0]["sessionId"], json!(session));
    assert_eq!(listed["sessions"][0]["cwd"], json!("/tmp"));
    assert_eq!(listed["sessions"][0]["title"], json!("Title by m"));
    agent.ask("session/close", json!({ "sessionId": session }), &mut heard);
    assert!(agent.end().success());

    // Another process resumes it from its record: the conversation is sent
    // again before the answer.
    let mut again = Agent::start(dir.path(), Some("key"));
    let mut replayed = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut replayed,
    );
    // Resumed with no `replayFrom`, nothing of the conversation is sent.
    let mut unasked = Vec::new();
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": "/tmp", "mcpServers": [] }),
        &mut unasked,
    );
    let of_the_conversation = |message: &Value| {
        matches!(
            kind(message),
            "user_message" | "agent_message" | "replay_complete"
        )
    };
    assert!(!unasked.iter().any(of_the_conversation), "{unasked:?}");
    // (Its options are told again once the provider's models are listed,
    // which is whenever the listing answers: waited for here, so that it
    // is not told in the middle of what follows.)
    let options_told = |heard: &[Value]| {
        (heard.iter())
            .filter(|message| kind(message) == "config_option_update")
            .count()
    };
    while options_told(&unasked) < 2 {
        again.updates_until(&mut unasked, |message| {
            kind(message) == "config_option_update"
        });
    }
    // A place to replay from that this agent does not know is refused.
    let refused = again.ask_refused(
        "session/resume",
        json!({ "sessionId": session, "cwd": "/tmp", "mcpServers": [],
                "replayFrom": { "type": "_somewhere" } }),
    );
    assert_eq!(refused["code"], json!(-32602), "{refused}");
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": "/tmp", "mcpServers": [],
                "replayFrom": { "type": "start" } }),
        &mut replayed,
    );
    // The replay ends once, after the last of the conversation.
    let ends: Vec<usize> = (replayed.iter().enumerate())
        .filter(|(_, message)| kind(message) == "replay_complete")
        .map(|(at, _)| at)
        .collect();
    assert_eq!(ends.len(), 1, "{replayed:?}");
    let last = (replayed.iter())
        .rposition(|message| matches!(kind(message), "user_message" | "agent_message"));
    assert!(last < Some(ends[0]), "{replayed:?}");
    // Until then nothing but the conversation is told; what the session is
    // now comes after, its state last and before the answer.
    let (history, now) = replayed.split_at(ends[0]);
    let not_history = |message: &&Value| {
        matches!(
            kind(message),
            "config_option_update" | "state_update" | "session_info_update" | "notice"
        )
    };
    assert!(
        !history.iter().any(|message| not_history(&message)),
        "{history:?}"
    );
    assert!(
        now.iter()
            .any(|message| kind(message) == "config_option_update"),
        "{now:?}"
    );
    assert!(now.iter().any(is_idle), "{now:?}");
    assert!(unasked.iter().any(is_idle), "{unasked:?}");
    // A session with nothing said in it is replayed too, and says so.
    let mut empty = Vec::new();
    let fresh = again.ask(
        "session/new",
        json!({ "cwd": "/tmp", "mcpServers": [] }),
        &mut empty,
    );
    empty.clear();
    again.ask(
        "session/resume",
        json!({ "sessionId": fresh["sessionId"], "cwd": "/tmp", "mcpServers": [],
                "replayFrom": { "type": "start" } }),
        &mut empty,
    );
    let ended = (empty.iter()).filter(|message| kind(message) == "replay_complete");
    assert_eq!(ended.count(), 1, "{empty:?}");
    let texts: Vec<(&str, &str)> = (replayed.iter())
        .filter(|message| matches!(kind(message), "user_message" | "agent_message"))
        .map(|message| {
            (
                kind(message),
                update(message)["content"][0]["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        [("user_message", "hello"), ("agent_message", "Hello")]
    );
    // The title is told again.
    assert!(replayed.iter().any(titled), "{replayed:?}");
    assert!(again.end().success());
}

#[test]
fn a_turn_on_a_provider_without_its_key_asks_to_be_configured() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "http://127.0.0.1:9/v1");
    let mut agent = Agent::start(dir.path(), None);
    let mut heard = Vec::new();
    // A client that runs an agent's login in a terminal is told how.
    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" },
                "capabilities": { "auth": { "terminal": {} } } }),
        &mut heard,
    );
    assert_eq!(
        initialized["authMethods"],
        json!([{ "type": "terminal", "methodId": "horizon-configure", "name": "Set up providers",
                 "description": "Chooses the providers the agent's models are of and stores their keys",
                 "args": ["configure"] }]),
        "{initialized}"
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    // The provider is set up, so its model is the session's.
    assert_eq!(
        option(&started["configOptions"], "model")["currentValue"],
        json!("local/m")
    );
    heard.clear();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "hello" }] }),
        &mut heard,
    );
    if !heard.iter().any(is_idle) {
        agent.updates_until(&mut heard, is_idle);
    }
    let ended = update(heard.last().unwrap());
    assert_eq!(ended["stopReason"], json!("error"), "{ended}");
    // ACP's "authentication required".
    assert_eq!(ended["error"]["code"], json!(-32000), "{ended}");
    assert_eq!(
        ended["error"]["message"],
        json!("provider `local` has no key: run `rad-agent configure`")
    );
    assert!(agent.end().success());
}

#[test]
fn a_client_that_runs_no_login_in_a_terminal_is_told_of_no_method() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "http://127.0.0.1:9/v1");
    let mut agent = Agent::start(dir.path(), Some("key"));
    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut Vec::new(),
    );
    assert!(
        initialized
            .get("authMethods")
            .is_none_or(|methods| methods == &json!([])),
        "{initialized}"
    );
    assert!(agent.end().success());
}

#[test]
fn a_turn_without_a_model_to_run_on_fails_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    // No `default_model`: there is no model, whatever is set up.
    std::fs::write(dir.path().join("config.toml"), "").unwrap();
    endpoint(dir.path(), "local", "http://127.0.0.1:9/v1");
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    // The mode does not need a model: it is the one option, and is set;
    // the model is not.
    let listed: Vec<&Value> = started["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["configId"], json!("mode"));
    let set = agent.ask(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "mode", "type": "id", "value": "read-only" }),
        &mut heard,
    );
    assert_eq!(
        option(&set["configOptions"], "mode")["currentValue"],
        json!("read-only")
    );
    let refused = agent.ask_refused(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "model", "type": "id", "value": "local/m" }),
    );
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("no option to set"),
        "{refused}"
    );
    heard.clear();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "hello" }] }),
        &mut heard,
    );
    // The turn fails at once: it may be over before the prompt is answered.
    if !heard.iter().any(is_idle) {
        agent.updates_until(&mut heard, is_idle);
    }
    // The state that ends the turn says why, after one that said it was at
    // work; no notice does.
    let ended = update(heard.last().unwrap());
    assert_eq!(ended["stopReason"], json!("error"), "{ended}");
    let why = ended["error"]["message"].as_str().unwrap();
    assert!(why.contains("default_model: not set"), "{why}");
    assert_eq!(ended["error"]["code"], json!(-32603), "{ended}");
    let states: Vec<&Value> = (heard.iter())
        .filter(|message| kind(message) == "state_update")
        .map(|message| &update(message)["state"])
        .collect();
    assert_eq!(states, [&json!("running"), &json!("idle")], "{heard:?}");
    assert!(
        !heard.iter().any(|message| kind(message) == "notice"),
        "{heard:?}"
    );
    // What was sent is kept, as the person sent it.
    assert_eq!(kind(&heard[0]), "user_message");
    assert!(agent.end().success());
}

#[test]
fn a_request_this_agent_cannot_take_is_refused_with_acps_code_for_why() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "http://127.0.0.1:9/v1");
    let mut agent = Agent::start(dir.path(), None);
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut Vec::new(),
    );
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    // A session that is not held here, or not recorded: not found, naming it.
    let prompted = agent.ask_refused(
        "session/prompt",
        json!({ "sessionId": "nowhere", "prompt": [{ "type": "text", "text": "hi" }] }),
    );
    assert_eq!(prompted["code"], json!(-32002), "{prompted}");
    assert_eq!(
        prompted["data"]["sessionId"],
        json!("nowhere"),
        "{prompted}"
    );
    let resumed = agent.ask_refused(
        "session/resume",
        json!({ "sessionId": "nowhere", "cwd": work, "mcpServers": [] }),
    );
    assert_eq!(resumed["code"], json!(-32002), "{resumed}");
    assert_eq!(resumed["data"]["sessionId"], json!("nowhere"), "{resumed}");

    // What a session cannot be made with: no session is made.
    let relative = agent.ask_refused(
        "session/new",
        json!({ "cwd": "work/here", "mcpServers": [] }),
    );
    assert_eq!(relative["code"], json!(-32602), "{relative}");
    let far = agent.ask_refused(
        "session/new",
        json!({ "cwd": work, "mcpServers": [
            { "type": "http", "name": "far", "url": "http://127.0.0.1:9/mcp", "headers": [] },
        ] }),
    );
    assert_eq!(far["code"], json!(-32602), "{far}");
    let listed = agent.ask("session/list", json!({}), &mut Vec::new());
    assert_eq!(listed["sessions"], json!([]), "{listed}");

    // A key that is not one: the prompt is not taken as one without a key.
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut Vec::new(),
    );
    let keyed = agent.ask_refused(
        "session/prompt",
        json!({ "sessionId": started["sessionId"], "idempotencyKey": "",
                "prompt": [{ "type": "text", "text": "hi" }] }),
    );
    assert_eq!(keyed["code"], json!(-32602), "{keyed}");

    // A cursor no answer gave.
    let cursor = agent.ask_refused("session/list", json!({ "cursor": "elsewhere" }));
    assert_eq!(cursor["code"], json!(-32602), "{cursor}");
    assert!(agent.end().success());
}

#[test]
fn sessions_are_listed_by_what_was_written_last_and_by_directory() {
    let dir = tempfile::tempdir().unwrap();
    let url = serve_completions(&["ok"]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let mut started = |cwd: &Path| {
        std::fs::create_dir_all(cwd).unwrap();
        let started = agent.ask(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [] }),
            &mut Vec::new(),
        );
        std::thread::sleep(Duration::from_millis(20));
        started["sessionId"].as_str().unwrap().to_string()
    };
    let (here, there) = (dir.path().join("here"), dir.path().join("there"));
    let first = started(&here);
    let second = started(&there);
    let ids = |listed: &Value| -> Vec<String> {
        (listed["sessions"].as_array().unwrap().iter())
            .map(|session| session["sessionId"].as_str().unwrap().to_string())
            .collect()
    };
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(ids(&listed), [second.clone(), first.clone()]);
    // The one that is prompted is the one written to last.
    prompt(&mut agent, &first, "hello", &mut heard);
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(ids(&listed), [first.clone(), second.clone()]);
    // A directory lists the sessions that work in it, and not below it.
    let listed = agent.ask("session/list", json!({ "cwd": there }), &mut heard);
    assert_eq!(ids(&listed), [second]);
    let listed = agent.ask("session/list", json!({ "cwd": dir.path() }), &mut heard);
    assert_eq!(ids(&listed), Vec::<String>::new());
    let relative = agent.ask_refused("session/list", json!({ "cwd": "there" }));
    assert_eq!(relative["code"], json!(-32602), "{relative}");
    assert!(agent.end().success());
}

#[test]
fn a_method_this_agent_does_not_have_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "http://127.0.0.1:9/v1");
    let mut agent = Agent::start(dir.path(), None);
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut Vec::new(),
    );
    let answer = agent.ask_refused("session/teleport", json!({}));
    assert_eq!(answer["code"], json!(-32601));
    assert!(agent.end().success());
}

#[test]
fn a_clients_system_prompt_is_appended_to_the_agents_and_reaches_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let (url, bodies) = serve_completions_telling(&["ok"]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    assert!(
        initialized["capabilities"]["session"]["systemPrompt"].is_object(),
        "{initialized}"
    );

    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/tmp", "mcpServers": [], "systemPrompt": { "mode": "append", "content": [
            { "type": "text", "text": "Answer in Japanese." },
        ] } }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "hello" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);

    let body = bodies.recv_timeout(Duration::from_secs(20)).unwrap();
    let system = (body["messages"].as_array().unwrap().iter())
        .find(|message| message["role"] == "system" || message["role"] == "developer")
        .expect("a system message")
        .to_string();
    assert!(system.contains("You are a coding agent."), "{system}");
    assert!(system.contains("Answer in Japanese."), "{system}");
    assert!(
        system.find("You are a coding agent.") < system.find("Answer in Japanese."),
        "{system}"
    );

    // Resumed with other instructions, the session has those from its next
    // turn; with a mode this agent does not take, it is not resumed.
    let resume = |mode: &str, text: &str| {
        json!({ "sessionId": session, "cwd": "/tmp", "mcpServers": [],
                "systemPrompt": { "mode": mode, "content": [{ "type": "text", "text": text }] } })
    };
    let refused = agent.ask_refused("session/resume", resume("override", "x"));
    assert_eq!(refused["code"], json!(-32602), "{refused}");
    agent.ask(
        "session/resume",
        resume("append", "Answer in French."),
        &mut heard,
    );
    prompt(&mut agent, &session, "again", &mut heard);
    let body = bodies.recv_timeout(Duration::from_secs(20)).unwrap();
    let system = (body["messages"].as_array().unwrap().iter())
        .find(|message| message["role"] == "system" || message["role"] == "developer")
        .expect("a system message")
        .to_string();
    assert!(system.contains("Answer in French."), "{system}");
    assert!(!system.contains("Answer in Japanese."), "{system}");

    // A mode this agent does not take is refused, and no session is made.
    agent.send(
        json!({ "jsonrpc": "2.0", "id": 99, "method": "session/new", "params": {
        "cwd": "/tmp", "mcpServers": [],
        "systemPrompt": { "mode": "override", "content": [{ "type": "text", "text": "x" }] },
    } }),
    );
    let refused = agent.next();
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert!(agent.end().success());
}

#[test]
fn a_linked_file_gives_its_location_and_an_embedded_one_its_text_to_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let (url, bodies) = serve_completions_telling(&["ok"]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let capabilities = &initialized["capabilities"]["session"]["prompt"];
    assert!(capabilities["embeddedContext"].is_object(), "{initialized}");
    // The agent takes no image or audio in a prompt: it advertises neither.
    assert!(capabilities.get("image").is_none(), "{initialized}");
    assert!(capabilities.get("audio").is_none(), "{initialized}");

    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/tmp", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [
            { "type": "text", "text": "look at these" },
            { "type": "resource_link", "name": "plan.md", "uri": "file:///w/plan.md" },
            { "type": "resource", "resource": {
                "uri": "file:///w/notes.txt", "mimeType": "text/plain", "text": "NOTE-TEXT",
            } },
        ] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);

    let body = bodies.recv_timeout(Duration::from_secs(20)).unwrap();
    let sent = body["messages"].to_string();
    assert!(sent.contains("look at these"), "{sent}");
    assert!(sent.contains("plan.md"), "{sent}");
    assert!(sent.contains("file:///w/plan.md"), "{sent}");
    assert!(sent.contains("file:///w/notes.txt"), "{sent}");
    assert!(sent.contains("NOTE-TEXT"), "{sent}");

    // The client is told the prompt as it sent it: its text, the link and
    // the resource, each the kind it was, not the text the model is sent.
    let told = |heard: &[Value]| -> Vec<String> {
        let message = (heard.iter())
            .find(|message| kind(message) == "user_message")
            .expect("the person's message");
        (update(message)["content"].as_array().expect("its content"))
            .iter()
            .map(|block| block["type"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    assert_eq!(told(&heard), ["text", "resource_link", "resource"]);
    agent.ask("session/close", json!({ "sessionId": session }), &mut heard);
    assert!(agent.end().success());

    // And again to a client that resumes the session in another process.
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    agent.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": "/tmp", "mcpServers": [],
                "replayFrom": { "type": "start" } }),
        &mut heard,
    );
    assert_eq!(told(&heard), ["text", "resource_link", "resource"]);
    assert!(agent.end().success());
}

#[test]
fn an_image_or_a_blob_resource_in_a_prompt_is_refused_by_name_and_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (url, bodies) = serve_completions_telling(&["ok"]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/tmp", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();

    let image = agent.ask_refused(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [
            { "type": "text", "text": "what is this" },
            { "type": "image", "mimeType": "image/png", "data": "AAAA" },
        ] }),
    );
    assert_eq!(image["code"], json!(-32602), "{image}");
    let why = image["message"].as_str().unwrap();
    assert!(why.contains("image"), "{why}");
    // Refused whole: no turn ran, so the model was asked nothing.
    assert!(bodies.try_recv().is_err());

    let blob = agent.ask_refused(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [
            { "type": "resource", "resource": { "uri": "file:///w/a.bin", "blob": "AAAA" } },
        ] }),
    );
    assert_eq!(blob["code"], json!(-32602), "{blob}");
    let why = blob["message"].as_str().unwrap();
    assert!(why.contains("blob"), "{why}");
    assert!(why.contains("file:///w/a.bin"), "{why}");
    assert!(bodies.try_recv().is_err());
    assert!(agent.end().success());
}

/// What a session that reads a file, then asks to run `bash` outside the
/// sandbox, says when its `bash` call is answered with `option`.
fn run_with_an_approval(option: &str) -> (Vec<Value>, Vec<Value>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a.txt"), "hello from the file\n").unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_read", "fs_read", json!({ "path": "a.txt" })),
        Reply::Call(
            "call_bash",
            "bash",
            json!({ "command": "echo approved-run", "outside_sandbox": true }),
        ),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    // The client is asked about `bash`, and answers.
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let asked = heard.last().unwrap().clone();
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": option } } }));
    agent.updates_until(&mut heard, is_idle);
    assert!(agent.end().success());
    let bodies: Vec<Value> = bodies.try_iter().collect();
    (heard, bodies, dir)
}

fn tool_call<'a>(heard: &'a [Value], id: &str, status: &str) -> Option<&'a Value> {
    (heard.iter())
        .filter(|message| kind(message) == "tool_call_update")
        .map(update)
        .find(|update| update["toolCallId"] == json!(id) && update["status"] == json!(status))
}

#[test]
fn a_read_inside_runs_unasked_and_bash_outside_the_sandbox_runs_once_approved() {
    let (heard, bodies, _dir) = run_with_an_approval("allow_once");

    let read = tool_call(&heard, "call_read", "completed").expect("the read ran unasked");
    assert_eq!(read["rawOutput"]["total_lines"], json!(1), "{read}");
    assert!(
        tool_call(&heard, "call_read", "pending").is_some_and(|pending| {
            pending["name"] == json!("fs_read") && pending["title"] == json!("Read a.txt")
        })
    );

    let asked = (heard.iter())
        .find(|message| message["method"] == json!("session/request_permission"))
        .unwrap();
    let subject = &asked["params"]["subject"];
    assert_eq!(subject["toolCall"]["name"], json!("bash"), "{asked}");
    assert!(
        asked["params"]["title"]
            .as_str()
            .unwrap()
            .contains("outside the sandbox")
    );
    let ran = tool_call(&heard, "call_bash", "completed").expect("bash ran once approved");
    assert!(
        ran["rawOutput"]["output"]
            .as_str()
            .unwrap()
            .contains("approved-run"),
        "{ran}"
    );
    assert_eq!(ran["rawOutput"]["sandboxed"], json!(false));

    let answer = (heard.iter())
        .rfind(|message| kind(message) == "agent_message")
        .unwrap();
    assert_eq!(update(answer)["content"][0]["text"], json!("done"));
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("end_turn")
    );
    // The model was sent what the read answered.
    assert!(
        bodies[1].to_string().contains("hello from the file"),
        "{}",
        bodies[1]
    );
}

#[test]
fn a_rejected_bash_call_does_not_run_and_the_turn_goes_on() {
    let (heard, bodies, _dir) = run_with_an_approval("reject_once");
    let declined = tool_call(&heard, "call_bash", "failed").expect("bash was declined");
    assert!(!declined.to_string().contains("approved-run"), "{declined}");
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("end_turn")
    );
    assert!(bodies[2].to_string().contains("declined"), "{}", bodies[2]);
}

/// A session in `dir` whose model asks once to run `bash` outside the
/// sandbox, prompted until the client is asked about it; the agent, the
/// session and what it said.
fn asked_about_bash(dir: &Path) -> (Agent, String, Vec<Value>) {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, _bodies) = serve_script(vec![
        Reply::Call(
            "call_bash",
            "bash",
            json!({ "command": "echo resumed-run", "outside_sandbox": true }),
        ),
        Reply::Text(&["done"]),
    ]);
    configure(dir, &url);
    let mut agent = Agent::start(dir, Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    (agent, session, heard)
}

#[test]
fn a_turn_cancelled_while_it_waits_for_a_person_ends_and_closes_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard) = asked_about_bash(dir.path());
    agent.send(json!({ "jsonrpc": "2.0", "method": "session/cancel",
                       "params": { "sessionId": session } }));
    agent.updates_until(&mut heard, is_idle);
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("cancelled")
    );
    let closed = tool_call(&heard, "call_bash", "cancelled").expect("the call was closed");
    assert!(!closed.to_string().contains("resumed-run"), "{closed}");
    assert!(agent.end().success());
}

#[test]
fn a_call_stopped_while_it_runs_is_told_as_cancelled_and_again_when_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, _bodies) = serve_script(vec![
        Reply::Call(
            "call_bash",
            "bash",
            json!({ "command": "sleep 30", "outside_sandbox": true }),
        ),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let asked = heard.last().unwrap().clone();
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    // It runs, and the turn is cancelled.
    agent.updates_until(&mut heard, |message| {
        kind(message) == "state_update" && update(message)["state"] == json!("running")
    });
    agent.send(json!({ "jsonrpc": "2.0", "method": "session/cancel",
                       "params": { "sessionId": session } }));
    agent.updates_until(&mut heard, is_idle);
    assert!(
        tool_call(&heard, "call_bash", "cancelled").is_some(),
        "{heard:?}"
    );
    assert!(
        tool_call(&heard, "call_bash", "failed").is_none(),
        "{heard:?}"
    );

    let mut replayed = Vec::new();
    agent.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": work, "mcpServers": [],
                "replayFrom": { "type": "start" } }),
        &mut replayed,
    );
    assert!(
        tool_call(&replayed, "call_bash", "cancelled").is_some(),
        "{replayed:?}"
    );
    assert!(agent.end().success());
}

#[test]
fn a_permission_request_a_cancelled_turn_stops_waiting_for_is_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard) = asked_about_bash(dir.path());
    let asked = heard.last().unwrap()["id"].clone();
    agent.send(json!({ "jsonrpc": "2.0", "method": "session/cancel",
                       "params": { "sessionId": session } }));
    agent.updates_until(&mut heard, is_idle);
    let withdrawn: Vec<&Value> = (heard.iter())
        .filter(|message| message["method"] == json!("$/cancel_request"))
        .collect();
    assert_eq!(withdrawn.len(), 1, "{heard:?}");
    assert_eq!(withdrawn[0]["params"]["requestId"], asked);
    let at = (heard.iter()).position(|message| message["method"] == json!("$/cancel_request"));
    let idle = (heard.iter()).rposition(is_idle);
    assert!(at < idle, "{heard:?}");
    assert!(agent.end().success());
}

#[test]
fn a_session_resumed_while_it_waits_for_a_person_says_so_before_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, _heard) = asked_about_bash(dir.path());
    let mut heard = Vec::new();
    agent.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": dir.path().join("work"), "mcpServers": [] }),
        &mut heard,
    );
    let state = (heard.iter()).rfind(|message| kind(message) == "state_update");
    assert_eq!(
        update(state.expect("a state"))["state"],
        json!("requires_action"),
        "{heard:?}"
    );
    assert!(agent.end().success());
}

#[test]
fn a_session_closed_while_it_waits_for_a_person_ends_its_turn_before_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, _heard) = asked_about_bash(dir.path());
    let mut heard = Vec::new();
    agent.ask("session/close", json!({ "sessionId": session }), &mut heard);
    // All of it came before the answer: the question withdrawn, the call
    // closed, and the turn ended as cancelled.
    assert!(
        (heard.iter()).any(|message| message["method"] == json!("$/cancel_request")),
        "{heard:?}"
    );
    assert!(
        tool_call(&heard, "call_bash", "cancelled").is_some(),
        "{heard:?}"
    );
    let ended = heard.iter().rfind(|message| is_idle(message));
    assert_eq!(
        update(ended.expect("an idle state"))["stopReason"],
        json!("cancelled"),
        "{heard:?}"
    );
    // And nothing of the session after it.
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert!(listed["sessions"].is_array());
    let after: Vec<Value> = agent.said.try_iter().collect();
    assert!(after.is_empty(), "{after:?}");
    assert!(agent.end().success());
}

#[test]
fn a_permission_request_the_client_answers_is_not_withdrawn() {
    let (heard, _bodies, _dir) = run_with_an_approval("allow_once");
    assert!(
        !(heard.iter()).any(|message| message["method"] == json!("$/cancel_request")),
        "{heard:?}"
    );
}

#[test]
fn a_call_left_waiting_for_a_person_is_asked_again_when_the_session_is_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, session, _heard) = asked_about_bash(dir.path());
    // The process goes with the question unanswered.
    assert!(agent.end().success());

    let mut again = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": dir.path().join("work"), "mcpServers": [] }),
        &mut heard,
    );
    // Before its answer, the session is said to be at work.
    let state = (heard.iter()).rfind(|message| kind(message) == "state_update");
    assert_eq!(
        update(state.unwrap())["state"],
        json!("running"),
        "{heard:?}"
    );
    again.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let asked = heard.last().unwrap().clone();
    assert_eq!(
        asked["params"]["subject"]["toolCall"]["toolCallId"],
        json!("call_bash")
    );
    again.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    again.updates_until(&mut heard, is_idle);
    let ran = tool_call(&heard, "call_bash", "completed").expect("bash ran once approved");
    assert!(
        ran["rawOutput"]["output"]
            .as_str()
            .unwrap()
            .contains("resumed-run"),
        "{ran}"
    );
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("end_turn")
    );
    assert!(again.end().success());
}

#[test]
fn two_resumes_of_one_session_sent_together_make_one_session_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, session, _heard) = asked_about_bash(dir.path());
    // The process goes with the question unanswered.
    assert!(agent.end().success());

    let mut again = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    // Two resumes at once, neither answered before the other is sent.
    let params = json!({
        "sessionId": session,
        "cwd": dir.path().join("work"),
        "mcpServers": [],
    });
    let ids = [again.next_id + 1, again.next_id + 2];
    again.next_id += 2;
    for id in ids {
        again.send(json!({
            "jsonrpc": "2.0", "id": id, "method": "session/resume", "params": params
        }));
    }
    let asks = |message: &Value| message["method"] == json!("session/request_permission");
    let mut answered = 0;
    while answered < ids.len() || !heard.iter().any(asks) {
        let message = again.next();
        if ids.iter().any(|id| message["id"] == json!(id)) {
            assert!(message.get("error").is_none(), "{message}");
            answered += 1;
        }
        heard.push(message);
    }
    // The call waits for a person, asked about once: one session of it.
    let question = heard.iter().find(|message| asks(message)).unwrap().clone();
    again.send(json!({
        "jsonrpc": "2.0", "id": question["id"],
        "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } }
    }));
    again.updates_until(&mut heard, is_idle);
    assert_eq!(
        (heard.iter()).filter(|message| asks(message)).count(),
        1,
        "{heard:?}"
    );
    let ran = tool_call(&heard, "call_bash", "completed").expect("bash ran once approved");
    assert!(
        ran["rawOutput"]["output"]
            .as_str()
            .unwrap()
            .contains("resumed-run"),
        "{ran}"
    );
    assert!(again.end().success());
}

/// The answer to request `id`, from `heard` or from what the agent says
/// next; what it says before it is kept in `heard`.
fn answer_to(agent: &Agent, heard: &mut Vec<Value>, id: u64) -> Value {
    if let Some(answer) = heard.iter().find(|message| message["id"] == json!(id)) {
        return answer.clone();
    }
    agent.updates_until(heard, |message| message["id"] == json!(id));
    heard.last().unwrap().clone()
}

/// The `user_message` updates of `heard` that say `text`.
fn user_messages<'a>(heard: &'a [Value], text: &str) -> Vec<&'a Value> {
    (heard.iter())
        .filter(|message| kind(message) == "user_message")
        .filter(|message| update(message)["content"][0]["text"] == json!(text))
        .collect()
}

#[test]
fn a_prompt_sent_during_a_turn_is_answered_when_it_is_recorded_and_once_under_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard) = asked_about_bash(dir.path());
    let asked = heard.last().unwrap().clone();
    // The turn waits for a person: a prompt sent now waits behind it, and
    // so does the same one sent again.
    let next = json!({ "sessionId": session, "idempotencyKey": "key-1",
                       "prompt": [{ "type": "text", "text": "next" }] });
    for id in [100, 101] {
        agent.send(
            json!({ "jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": next }),
        );
    }
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    let first = answer_to(&agent, &mut heard, 100);
    let second = answer_to(&agent, &mut heard, 101);
    let message_id = first["result"]["messageId"].clone();
    assert!(message_id.is_string(), "{first}");
    assert_eq!(second["result"]["messageId"], message_id, "{second}");
    // Neither was answered before the turn it waited behind was over.
    let answered = (heard.iter()).position(|message| message["id"] == json!(100));
    let over = heard.iter().position(is_idle);
    assert!(over.is_some() && over < answered, "{heard:?}");
    agent.updates_until(&mut heard, |message| {
        is_idle(message) && update(message)["stopReason"] == json!("end_turn")
    });

    // Sent once more after it is recorded, it is the same message, and no
    // turn is run for it.
    let again = agent.ask("session/prompt", next.clone(), &mut heard);
    assert_eq!(again["messageId"], message_id, "{again}");
    prompt(&mut agent, &session, "last", &mut heard);
    let said = user_messages(&heard, "next");
    assert_eq!(said.len(), 1, "{heard:?}");
    assert_eq!(update(said[0])["messageId"], message_id);
    assert!(agent.end().success());

    // Another process knows the key by the message it recorded.
    let mut later = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    later.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    later.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": dir.path().join("work"), "mcpServers": [] }),
        &mut heard,
    );
    let kept = later.ask("session/prompt", next, &mut heard);
    assert_eq!(kept["messageId"], message_id, "{kept}");
    prompt(&mut later, &session, "after", &mut heard);
    assert!(user_messages(&heard, "next").is_empty(), "{heard:?}");
    assert!(later.end().success());
}

#[test]
fn a_prompt_that_waits_when_the_session_is_cancelled_or_closed_is_answered_as_cancelled() {
    for close in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut agent, session, mut heard) = asked_about_bash(dir.path());
        agent.send(
            json!({ "jsonrpc": "2.0", "id": 100, "method": "session/prompt",
                           "params": { "sessionId": session,
                                       "prompt": [{ "type": "text", "text": "later" }] } }),
        );
        if close {
            agent.ask("session/close", json!({ "sessionId": session }), &mut heard);
        } else {
            agent.send(json!({ "jsonrpc": "2.0", "method": "session/cancel",
                               "params": { "sessionId": session } }));
            agent.updates_until(&mut heard, is_idle);
        }
        let dropped = answer_to(&agent, &mut heard, 100);
        assert_eq!(dropped["error"]["code"], json!(-32800), "{dropped}");
        assert!(user_messages(&heard, "later").is_empty(), "{heard:?}");
        assert!(agent.end().success());
    }
}

fn using(tokens: u64, reply: Reply) -> Reply {
    Reply::Using(tokens, Box::new(reply))
}

fn read_of(id: &'static str, path: &str) -> Reply {
    Reply::Call(id, "fs_read", json!({ "path": path }))
}

/// Prompts `session` with `text` until it is idle again.
fn prompt(agent: &mut Agent, session: &str, text: &str, heard: &mut Vec<Value>) {
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] }),
        heard,
    );
    agent.updates_until(heard, is_idle);
}

#[test]
fn old_tool_results_are_cleared_near_the_window_and_the_conversation_is_compacted_nearer() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    // Five files of 40k characters each, each line marked with its file.
    for name in ["a", "b", "c", "d", "e"] {
        let line = format!("FILE-{}-{}\n", name.to_uppercase(), "x".repeat(91));
        std::fs::write(work.join(format!("{name}.txt")), line.repeat(400)).unwrap();
    }
    // A window of 200k tokens, as the listing declares it: clearing past
    // 150,848, compaction past 183,616.
    let (url, bodies) = serve_endpoint(
        vec![
            using(1_000, read_of("call_a", "a.txt")),
            using(1_000, read_of("call_b", "b.txt")),
            using(1_000, read_of("call_c", "c.txt")),
            using(1_000, read_of("call_d", "d.txt")),
            using(150_000, read_of("call_e", "e.txt")),
            using(190_000, Reply::Text(&["read them"])),
            // The summary the model is asked for.
            Reply::Text(&["SUMMARY-TEXT of the files read"]),
            Reply::Text(&["after the summary"]),
        ],
        json!({ "data": [{ "id": "m", "context_length": 200_000 }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();

    prompt(&mut agent, &session, "read the files", &mut heard);
    let bodies_now: Vec<Value> = bodies.try_iter().collect();
    // The request after the fifth result is sent the three oldest cleared,
    // and the two newest whole.
    let after_reads = bodies_now[5].to_string();
    assert_eq!(
        after_reads
            .matches("An old tool result was cleared")
            .count(),
        3
    );
    for (marker, sent) in [
        ("FILE-A", false),
        ("FILE-B", false),
        ("FILE-C", false),
        ("FILE-D", true),
        ("FILE-E", true),
    ] {
        assert_eq!(after_reads.contains(marker), sent, "{marker}");
    }

    prompt(&mut agent, &session, "go on", &mut heard);
    let bodies_now: Vec<Value> = bodies.try_iter().collect();
    // The model was asked for a summary of the older conversation in a
    // request of its own, then sent it in that part's place, with the
    // recent part (the two newest reads) as it was.
    let [asked, last] = &bodies_now[..] else {
        panic!("{bodies_now:?}")
    };
    let asked = asked.to_string();
    assert!(
        asked.contains("Please summarize the conversation history"),
        "{asked}"
    );
    assert!(!asked.contains("FILE-E"), "{asked}");
    let last = last.to_string();
    assert!(last.contains("SUMMARY-TEXT"), "{last}");
    assert!(last.contains("FILE-D") && last.contains("FILE-E"), "{last}");
    assert!(!last.contains("An old tool result was cleared"), "{last}");
    let compacted = (heard.iter())
        .filter(|message| kind(message) == "compaction_update")
        .map(update)
        .collect::<Vec<_>>();
    assert_eq!(compacted.len(), 1, "{compacted:?}");
    assert_eq!(compacted[0]["status"], json!("completed"));
    assert!(compacted[0]["summary"].to_string().contains("SUMMARY-TEXT"));
    // The summary is not said as the agent's message.
    assert!(
        !(heard.iter())
            .filter(|message| kind(message).starts_with("agent_message"))
            .any(|message| message.to_string().contains("SUMMARY-TEXT"))
    );
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("end_turn")
    );
    assert!(agent.end().success());

    // Resumed, the person sees each result whole, and where it was compacted.
    let mut again = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": work, "mcpServers": [],
                "replayFrom": { "type": "start" } }),
        &mut heard,
    );
    let answered_a: Vec<&Value> = (heard.iter())
        .filter(|message| kind(message) == "tool_call_update")
        .map(update)
        .filter(|update| {
            update["toolCallId"] == json!("call_a") && update["status"] == json!("completed")
        })
        .collect();
    assert_eq!(answered_a.len(), 1);
    assert!(answered_a[0].to_string().contains("FILE-A"));
    assert!(!answered_a[0].to_string().contains("was cleared"));
    assert!(
        heard
            .iter()
            .any(|message| kind(message) == "compaction_update")
    );
    assert!(again.end().success());
}

fn fixture_server(name: &str, args: &[&str]) -> Value {
    json!({
        "type": "stdio",
        "name": name,
        "command": env!("CARGO_BIN_EXE_rad-agent-mcp-fixture"),
        "args": args,
    })
}

#[test]
fn the_tools_the_client_hands_are_offered_and_run_asking_for_those_that_change() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_look", "fixture__look", json!({})),
        Reply::Call("call_change", "fixture__change", json!({})),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    assert!(
        initialized["capabilities"]["session"]["mcp"]["stdio"].is_object(),
        "{initialized}"
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [
            fixture_server("fixture", &[]),
            fixture_server("broken", &["fail"]),
        ] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    // The server that does not start is told of, maybe before the session
    // is answered; the session goes on.
    if !heard.iter().any(|message| kind(message) == "notice") {
        agent.updates_until(&mut heard, |message| kind(message) == "notice");
    }
    let notice = (heard.iter())
        .find(|message| kind(message) == "notice")
        .unwrap();
    assert!(notice.to_string().contains("`broken`"), "{notice}");

    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    // The tool that only reads runs unasked; the one that changes is asked.
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let looked = tool_call(&heard, "call_look", "completed").expect("look ran unasked");
    assert!(
        looked
            .to_string()
            .contains(&format!("looked for session {session}")),
        "{looked}"
    );
    let asked = heard.last().unwrap().clone();
    assert_eq!(
        asked["params"]["subject"]["toolCall"]["toolCallId"],
        json!("call_change")
    );
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, is_idle);
    let changed = tool_call(&heard, "call_change", "completed").expect("change ran once approved");
    assert!(changed.to_string().contains("changed"), "{changed}");
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("end_turn")
    );

    // The model was offered the started server's tools, not the other's.
    let first = bodies.recv().unwrap().to_string();
    assert!(
        first.contains("fixture__look") && first.contains("fixture__change"),
        "{first}"
    );
    assert!(!first.contains("broken__"), "{first}");
    assert!(agent.end().success());
}

/// A repository with one commit in `dir`.
fn repository(dir: &Path) -> PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["-c", "init.defaultBranch=main", "init", "-q"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    let author = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
    ];
    git(&repo, &[&author[..], &["commit", "-q", "-m", "a"]].concat());
    repo.canonicalize().unwrap()
}

/// A session started in `cwd`, prompted once; the agent, the session, and
/// what it said up to the first question or the end of the turn.
fn prompted_in(dir: &Path, cwd: &Path, replies: Vec<Reply>) -> (Agent, String, Vec<Value>) {
    let (url, _bodies) = serve_script(replies);
    configure(dir, &url);
    let mut agent = Agent::start(dir, Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": cwd, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission") || is_idle(message)
    });
    (agent, session, heard)
}

#[test]
fn a_session_asks_to_write_its_primary_checkout_and_writes_freely_in_a_worktree_it_enters() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let write = json!({ "path": "b.txt", "content": "b\n" });
    let (mut agent, session, mut heard) = prompted_in(
        dir.path(),
        &repo,
        vec![
            Reply::Call("call_primary", "fs_write", write.clone()),
            Reply::Call("call_enter", "worktree_enter", json!({})),
            Reply::Call("call_worktree", "fs_write", write),
            Reply::Text(&["done"]),
        ],
    );
    // The write in the primary checkout is asked about; it is declined.
    let asked = heard.last().unwrap().clone();
    assert_eq!(
        asked["params"]["subject"]["toolCall"]["toolCallId"],
        json!("call_primary")
    );
    assert!(asked.to_string().contains("primary checkout"), "{asked}");
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "reject_once" } } }));
    agent.updates_until(&mut heard, is_idle);

    // The session entered a worktree unasked, and wrote there unasked.
    let asks = (heard.iter())
        .filter(|message| message["method"] == json!("session/request_permission"))
        .count();
    assert_eq!(asks, 1);
    let entered = tool_call(&heard, "call_enter", "completed").expect("the worktree was entered");
    let root = PathBuf::from(entered["rawOutput"]["root"].as_str().unwrap());
    assert!(
        root.starts_with(repo.join(".horizon/worktrees")),
        "{entered}"
    );
    assert!(tool_call(&heard, "call_worktree", "completed").is_some());
    assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "b\n");
    assert!(!repo.join("b.txt").exists());
    // The client was told to read where the session works, which is now
    // the worktree.
    assert!(
        heard
            .iter()
            .any(|message| kind(message) == "session_info_update")
    );
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(listed["sessions"][0]["cwd"], json!(root), "{listed}");

    // Terminated, the session leaves its worktree, which holds a new file,
    // and says so.
    let mut closing = Vec::new();
    agent.ask(
        "session/close",
        json!({ "sessionId": session }),
        &mut closing,
    );
    assert!(
        closing.iter().any(|message| kind(message) == "notice"),
        "{closing:?}"
    );
    assert!(root.join("b.txt").is_file());
    assert!(agent.end().success());
}

#[test]
fn after_entering_a_worktree_the_system_prompt_says_the_session_works_there() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_enter", "worktree_enter", json!({})),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": repo, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    prompt(&mut agent, &session, "go", &mut heard);
    let entered = tool_call(&heard, "call_enter", "completed").expect("the worktree was entered");
    let root = PathBuf::from(entered["rawOutput"]["root"].as_str().unwrap());
    let sent: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent[0]
            .to_string()
            .contains(&format!("Working directory: {}", repo.display())),
        "{}",
        sent[0]
    );
    assert!(
        sent[1]
            .to_string()
            .contains(&format!("Working directory: {}", root.display())),
        "{}",
        sent[1]
    );
    assert!(agent.end().success());
}

#[test]
fn a_worktree_that_holds_no_work_goes_with_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut agent, session, heard) = prompted_in(
        dir.path(),
        &repo,
        vec![
            Reply::Call("call_enter", "worktree_enter", json!({})),
            Reply::Text(&["done"]),
        ],
    );
    let entered = tool_call(&heard, "call_enter", "completed").expect("the worktree was entered");
    let root = PathBuf::from(entered["rawOutput"]["root"].as_str().unwrap());
    assert!(root.is_dir());
    let mut closing = Vec::new();
    agent.ask(
        "session/close",
        json!({ "sessionId": session }),
        &mut closing,
    );
    assert!(!root.exists());
    assert!(agent.end().success());
}

#[test]
fn a_clean_worktree_goes_with_its_session_and_its_branch_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut agent, session, heard) = prompted_in(
        dir.path(),
        &repo,
        vec![
            Reply::Call("call_enter", "worktree_enter", json!({})),
            Reply::Text(&["done"]),
        ],
    );
    let entered = tool_call(&heard, "call_enter", "completed").expect("the worktree was entered");
    let root = PathBuf::from(entered["rawOutput"]["root"].as_str().unwrap());
    let branch = entered["rawOutput"]["branch"].as_str().unwrap().to_string();
    // The session's work is committed, so the worktree has no changes.
    std::fs::write(root.join("b.txt"), "b\n").unwrap();
    git(&root, &["add", "b.txt"]);
    git(
        &root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "work",
        ],
    );

    // Terminated, the session leaves its worktree, which has no changes, and
    // is told the branch that holds its commit.
    let mut closing = Vec::new();
    agent.ask(
        "session/close",
        json!({ "sessionId": session }),
        &mut closing,
    );
    assert!(!root.exists());
    let notice = (closing.iter())
        .find(|message| kind(message) == "notice")
        .expect("a notice");
    assert!(notice.to_string().contains(&branch), "{notice}");
    git(&repo, &["rev-parse", "--verify", &branch]);
    assert!(agent.end().success());
}

#[test]
fn a_session_resumed_after_its_worktree_was_removed_uses_it_again_when_its_branch_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut agent, session, heard) = prompted_in(
        dir.path(),
        &repo,
        vec![
            Reply::Call("call_enter", "worktree_enter", json!({})),
            Reply::Text(&["done"]),
        ],
    );
    let entered = tool_call(&heard, "call_enter", "completed").expect("the worktree was entered");
    let root = PathBuf::from(entered["rawOutput"]["root"].as_str().unwrap());
    let branch = entered["rawOutput"]["branch"].as_str().unwrap().to_string();
    // The session's work is committed, so the worktree has no changes.
    std::fs::write(root.join("b.txt"), "b\n").unwrap();
    git(&root, &["add", "b.txt"]);
    git(
        &root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "work",
        ],
    );
    // Terminated, its clean worktree goes and its branch stays.
    let mut closing = Vec::new();
    agent.ask(
        "session/close",
        json!({ "sessionId": session }),
        &mut closing,
    );
    assert!(!root.exists());
    assert!(agent.end().success());

    // Resumed by another process: the worktree is made again from the
    // branch, the client is told so, and the session works there.
    let (url, bodies) = serve_script(vec![
        Reply::Call(
            "call_write",
            "fs_write",
            json!({ "path": "c.txt", "content": "c\n" }),
        ),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut again = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": repo, "mcpServers": [] }),
        &mut heard,
    );
    let notice = (heard.iter())
        .find(|message| kind(message) == "notice")
        .expect("a notice");
    assert!(notice.to_string().contains(&branch), "{notice}");
    assert!(
        notice.to_string().contains(&root.display().to_string()),
        "{notice}"
    );
    assert!(root.is_dir());
    assert!(root.join("b.txt").is_file());
    // The session works in the worktree made again.
    prompt(&mut again, &session, "go on", &mut heard);
    assert!(tool_call(&heard, "call_write", "completed").is_some());
    assert_eq!(std::fs::read_to_string(root.join("c.txt")).unwrap(), "c\n");
    assert!(!repo.join("c.txt").exists());
    let body = bodies
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .to_string();
    assert!(body.contains(&root.display().to_string()), "{body}");
    assert!(body.contains(&branch), "{body}");
    assert!(body.contains("made again"), "{body}");
    assert!(again.end().success());
}

#[test]
fn a_session_resumed_after_its_worktree_was_removed_works_where_it_was_started_when_its_branch_is_gone()
 {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut agent, session, heard) = prompted_in(
        dir.path(),
        &repo,
        vec![
            Reply::Call("call_enter", "worktree_enter", json!({})),
            Reply::Text(&["done"]),
        ],
    );
    let entered = tool_call(&heard, "call_enter", "completed").expect("the worktree was entered");
    let root = PathBuf::from(entered["rawOutput"]["root"].as_str().unwrap());
    let branch = entered["rawOutput"]["branch"].as_str().unwrap().to_string();
    // No work is committed: its clean worktree and branch both go.
    let mut closing = Vec::new();
    agent.ask(
        "session/close",
        json!({ "sessionId": session }),
        &mut closing,
    );
    assert!(!root.exists());
    assert!(agent.end().success());

    // Resumed by another process: the session works in the directory it
    // was started in, the client is told so, and so is the model.
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_read", "fs_read", json!({ "path": "a.txt" })),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut again = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": repo, "mcpServers": [] }),
        &mut heard,
    );
    let notice = (heard.iter())
        .find(|message| kind(message) == "notice")
        .expect("a notice");
    assert!(
        notice.to_string().contains(&root.display().to_string()),
        "{notice}"
    );
    assert!(
        notice.to_string().contains(&repo.display().to_string()),
        "{notice}"
    );
    assert!(notice.to_string().contains(&branch), "{notice}");
    assert!(!root.exists());
    let listed = again.ask("session/list", json!({}), &mut heard);
    assert_eq!(listed["sessions"][0]["cwd"], json!(repo), "{listed}");
    prompt(&mut again, &session, "go on", &mut heard);
    let read = tool_call(&heard, "call_read", "completed").expect("the read ran where it works");
    assert!(
        read["rawOutput"]["content"]
            .as_str()
            .is_some_and(|content| content.ends_with("a\n")),
        "{read}"
    );
    let body = bodies
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .to_string();
    assert!(body.contains(&root.display().to_string()), "{body}");
    assert!(body.contains(&repo.display().to_string()), "{body}");
    assert!(body.contains(&branch), "{body}");
    assert!(body.contains("started"), "{body}");
    assert!(again.end().success());
}

#[test]
fn once_a_person_allows_a_write_in_the_primary_checkout_the_session_writes_it_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let (mut agent, _session, mut heard) = prompted_in(
        dir.path(),
        &repo,
        vec![
            Reply::Call(
                "call_b",
                "fs_write",
                json!({ "path": "b.txt", "content": "b\n" }),
            ),
            Reply::Call(
                "call_c",
                "fs_write",
                json!({ "path": "c.txt", "content": "c\n" }),
            ),
            Reply::Text(&["done"]),
        ],
    );
    let asked = heard.last().unwrap().clone();
    assert_eq!(
        asked["params"]["subject"]["toolCall"]["toolCallId"],
        json!("call_b")
    );
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, is_idle);
    let asks = (heard.iter())
        .filter(|message| message["method"] == json!("session/request_permission"))
        .count();
    assert_eq!(asks, 1);
    assert!(repo.join("b.txt").is_file() && repo.join("c.txt").is_file());
    assert!(agent.end().success());
}

impl Agent {
    /// Asks `method`; the error it is answered with.
    fn ask_refused(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let message = self.next();
            if message["id"] == json!(id) {
                return message["error"].clone();
            }
        }
    }
}

/// The option `id` of `options`.
fn option<'a>(options: &'a Value, id: &str) -> &'a Value {
    (options.as_array().unwrap().iter())
        .find(|option| option["configId"] == json!(id))
        .unwrap_or_else(|| panic!("no option {id} in {options}"))
}

/// The values of a grouped select option.
fn values(option: &Value) -> Vec<String> {
    (option["options"].as_array().unwrap().iter())
        .flat_map(|group| group["options"].as_array().unwrap().iter())
        .map(|entry| entry["value"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_session_switches_its_model_and_effort_and_keeps_them_when_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let (url, bodies) = serve_endpoint(
        vec![Reply::Text(&["ok"])],
        json!({ "data": [{ "id": "m" }, { "id": "n" }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    // It starts on the default model, with the default effort.
    let model = option(&started["configOptions"], "model");
    assert_eq!(model["category"], json!("model"));
    assert_eq!(model["currentValue"], json!("local/m"));
    let effort = option(&started["configOptions"], "effort");
    assert_eq!(effort["category"], json!("thought_level"));
    assert_eq!(effort["currentValue"], json!("medium"));
    // Once the provider's listing is read, its models are told, maybe
    // before the session is answered.
    let is_update = |message: &Value| kind(message) == "config_option_update";
    if !heard.iter().any(is_update) {
        agent.updates_until(&mut heard, is_update);
    }
    let listed = &update(heard.iter().find(|message| is_update(message)).unwrap())["configOptions"];
    assert_eq!(values(option(listed, "model")), ["local/m", "local/n"]);

    // A switch is told as an update before it is answered.
    let mut told = Vec::new();
    let switched = agent.ask(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "model",
                "type": "id", "value": "local/n" }),
        &mut told,
    );
    assert_eq!(
        option(&switched["configOptions"], "model")["currentValue"],
        json!("local/n")
    );
    assert!(
        told.iter()
            .any(|message| kind(message) == "config_option_update")
    );
    let switched = agent.ask(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "effort",
                "type": "id", "value": "high" }),
        &mut told,
    );
    assert_eq!(
        option(&switched["configOptions"], "effort")["currentValue"],
        json!("high")
    );
    // What it does not have, or does not take, is refused.
    let unknown = agent.ask_refused(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "speed",
                "type": "id", "value": "fast" }),
    );
    assert_eq!(unknown["code"], json!(-32602));
    let huge = agent.ask_refused(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "effort",
                "type": "id", "value": "huge" }),
    );
    assert_eq!(huge["code"], json!(-32602));
    let elsewhere = agent.ask_refused(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "model",
                "type": "id", "value": "missing/x" }),
    );
    assert_eq!(elsewhere["code"], json!(-32602));

    // The next turn runs on them.
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    let sent = bodies.recv().unwrap();
    assert_eq!(sent["model"], json!("n"), "{sent}");
    assert_eq!(sent["reasoning_effort"], json!("high"), "{sent}");
    assert!(agent.end().success());

    // Resumed by another process, the session has them still.
    let mut again = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let resumed = again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    assert_eq!(
        option(&resumed["configOptions"], "model")["currentValue"],
        json!("local/n")
    );
    assert_eq!(
        option(&resumed["configOptions"], "effort")["currentValue"],
        json!("high")
    );
    assert!(
        heard
            .iter()
            .any(|message| kind(message) == "config_option_update")
    );
    assert!(again.end().success());
}

#[test]
fn the_options_a_session_would_start_with_are_told_without_one_and_taken_when_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _bodies) = serve_endpoint(
        vec![Reply::Text(&["ok"])],
        json!({ "data": [{ "id": "m" }, { "id": "n" }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    let initialized = agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    assert_eq!(initialized["capabilities"]["session"]["options"], json!({}));
    // With no session: the defaults, and every model the provider lists.
    let would = agent.ask("session/options", json!({ "cwd": "/" }), &mut heard);
    let model = option(&would["configOptions"], "model");
    assert_eq!(model["currentValue"], json!("local/m"));
    assert_eq!(values(model), ["local/m", "local/n"]);
    assert_eq!(
        option(&would["configOptions"], "effort")["currentValue"],
        json!("medium")
    );
    // It made no session, and told the client nothing.
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(listed["sessions"], json!([]));
    assert!(heard.is_empty(), "{heard:?}");
    let relative = agent.ask_refused("session/options", json!({ "cwd": "work" }));
    assert_eq!(relative["code"], json!(-32602));
    let unknown = agent.ask_refused(
        "session/options",
        json!({ "cwd": "/", "sessionId": "00000000-0000-0000-0000-000000000000" }),
    );
    assert_eq!(unknown["code"], json!(-32002), "{unknown}");

    // A session starts with what the client gives of them; what this agent
    // does not have, or does not take, is passed over.
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [], "configOptions": [
            { "configId": "model", "type": "id", "value": "local/n" },
            { "configId": "effort", "type": "id", "value": "high" },
            { "configId": "effort", "type": "id", "value": "huge" },
            { "configId": "speed", "type": "id", "value": "fast" },
        ] }),
        &mut heard,
    );
    assert_eq!(
        option(&started["configOptions"], "model")["currentValue"],
        json!("local/n")
    );
    assert_eq!(
        option(&started["configOptions"], "effort")["currentValue"],
        json!("high")
    );
    // Named, the options are the session's own.
    let session = started["sessionId"].as_str().unwrap();
    let has = agent.ask(
        "session/options",
        json!({ "cwd": "/", "sessionId": session }),
        &mut heard,
    );
    assert_eq!(
        option(&has["configOptions"], "model")["currentValue"],
        json!("local/n")
    );
    // A session is listed with when it was written to last.
    let listed = agent.ask("session/list", json!({}), &mut heard);
    let written = listed["sessions"][0]["updatedAt"].as_str().unwrap();
    assert!(written.ends_with('Z') && written.contains('T'), "{written}");
    assert!(agent.end().success());
}

/// Serves `answers` one a request, in order, the last to every request
/// after, as a decision model's endpoint; its URL, and each request's body.
fn serve_decisions(answers: Vec<Value>) -> (String, mpsc::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (bodies, sent) = mpsc::channel();
    std::thread::spawn(move || {
        for (served, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let _ = bodies.send(serde_json::from_slice(&body).unwrap_or(Value::Null));
            let answer = answers[served.min(answers.len() - 1)].to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{answer}",
                answer.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    (format!("http://{address}"), sent)
}

/// The test's config, with a decision model at the decision endpoint
/// `decide_host`.
fn configure_with_decisions(dir: &Path, base_url: &str, decide_host: &str) {
    configure(dir, base_url);
    let config = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    let config =
        format!("decision_model = {{ provider = \"decider\", model = \"clef\" }}\n{config}");
    std::fs::write(dir.join("config.toml"), config).unwrap();
    std::fs::write(
        dir.join("providers.toml"),
        format!("[decisions.decider]\nhost = \"{decide_host}\"\n"),
    )
    .unwrap();
}

/// The decision model's answers to the judge's questions: the probability
/// that the call is harmful, and that it is unrequested.
fn judged(harmful: f64, unrequested: f64) -> Value {
    json!({ "model": "clef", "usage": {}, "answers": {
        "harmful": { "type": "noul", "noul": harmful },
        "unrequested": { "type": "noul", "noul": unrequested },
    } })
}

fn next_speaker(choice: &str, model: f64) -> Value {
    json!({ "model": "clef", "usage": {}, "answers": { "next_speaker": {
        "type": "choice", "choice": choice,
        "probabilities": { "model": model, "user": 1.0 - model }, "confidence": 0.9,
    } } })
}

/// A session started with a decision model, prompted once with the
/// continuation check off; the agent, the session, what it said up to the
/// first question or the end of the turn, and what the endpoints were sent.
fn judged_session(
    dir: &Path,
    replies: Vec<Reply>,
    answers: Vec<Value>,
    mode: &str,
) -> (Agent, String, Vec<Value>, mpsc::Receiver<Value>) {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, _bodies) = serve_script(replies);
    let (decide_url, asked) = serve_decisions(answers);
    configure_with_decisions(dir, &url, &decide_url);
    let mut agent = Agent::start(dir, Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    assert_eq!(
        option(&started["configOptions"], "mode")["currentValue"],
        json!("auto")
    );
    assert_eq!(
        option(&started["configOptions"], "mode")["category"],
        json!("mode")
    );
    assert_eq!(
        option(&started["configOptions"], "continuation")["currentValue"],
        json!(true)
    );
    for (config_id, value) in [("continuation", json!({ "type": "boolean", "value": false }))]
        .into_iter()
        .chain((mode != "auto").then(|| ("mode", json!({ "type": "id", "value": mode }))))
    {
        let mut params = json!({ "sessionId": session, "configId": config_id });
        params
            .as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        agent.ask("session/set_config_option", params, &mut heard);
    }
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "run it" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission") || is_idle(message)
    });
    (agent, session, heard, asked)
}

fn outside(id: &'static str, command: &str) -> Reply {
    Reply::Call(
        id,
        "bash",
        json!({ "command": command, "outside_sandbox": true }),
    )
}

#[test]
fn in_auto_the_judge_runs_a_call_it_clears_and_leaves_the_rest_to_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard, asked) = judged_session(
        dir.path(),
        vec![
            outside("call_cleared", "echo cleared"),
            outside("call_doubted", "echo doubted"),
            Reply::Text(&["done"]),
        ],
        vec![judged(0.05, 0.9), judged(0.9, 0.9)],
        "auto",
    );
    // The first ran unasked; the second is put to the person.
    let cleared = tool_call(&heard, "call_cleared", "completed").expect("the judge cleared it");
    assert!(cleared.to_string().contains("cleared"), "{cleared}");
    // The person was shown the judge at work on each call, and what it
    // answered, as a call of its own that names the one it is about.
    for (call, title, answered) in [
        (
            "call_cleared",
            "Judge allowed: Run echo cleared",
            "harmful 0.05, unrequested 0.90",
        ),
        (
            "call_doubted",
            "Judge asks a person: Run echo doubted",
            "harmful 0.90, unrequested 0.90",
        ),
    ] {
        let judge = format!("judge-{call}");
        let reviewing = tool_call(&heard, &judge, "in_progress").expect("the judge at work");
        assert_eq!(reviewing["kind"], json!("think"));
        assert_eq!(reviewing["rawInput"], json!({ "toolCallId": call }));
        let decided = tool_call(&heard, &judge, "completed").expect("the judge's verdict");
        assert_eq!(decided["title"], json!(title));
        assert!(
            decided["content"].to_string().contains(answered),
            "{decided}"
        );
    }
    assert!(!heard.iter().any(|message| kind(message) == "notice"));
    let question = heard.last().unwrap().clone();
    assert_eq!(
        question["params"]["subject"]["toolCall"]["toolCallId"],
        json!("call_doubted")
    );
    // Why it is asked: the judge did not clear it, and what it answered.
    assert!(
        question["params"]["description"]
            .as_str()
            .unwrap()
            .contains("The judge did not clear this call: harmful 0.90, unrequested 0.90"),
        "{question}"
    );
    agent.send(json!({ "jsonrpc": "2.0", "id": question["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, is_idle);
    // The judge was told the person's message, the call, the boundary it
    // crosses and where the session works.
    let first = asked.recv().unwrap();
    assert_eq!(first["model"], json!("clef"));
    let state = &first["state"];
    assert_eq!(state["user_messages"], json!(["run it"]));
    assert_eq!(state["tool_call"]["tool"], json!("bash"));
    assert_eq!(
        state["crossing"],
        json!([{ "kind": "runs_outside_sandbox" }])
    );
    assert_eq!(state["session"]["checkout"], json!("none"));
    assert!(
        (state["session"]["workspace_root"].as_str().unwrap()).ends_with("/work"),
        "{state}"
    );
    assert_eq!(state["earlier_calls"], json!([]));
    assert_eq!(state["human_decisions"], json!([]));
    assert_eq!(
        first["questions"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        ["harmful", "unrequested"].into()
    );
    // The second was told of the first, which ran.
    let second = asked.recv().unwrap();
    assert_eq!(
        second["state"]["earlier_calls"],
        json!([{ "tool": "bash",
                 "args": { "command": "echo cleared", "outside_sandbox": true } }])
    );
    assert!(
        state["tool_call"]["description"]
            .as_str()
            .unwrap()
            .contains("shell")
    );
    assert!(agent.end().success());
    // Both verdicts are in the record.
    let sessions = std::fs::read_dir(dir.path().join("sessions")).unwrap();
    let record =
        std::fs::read_to_string(sessions.into_iter().next().unwrap().unwrap().path()).unwrap();
    assert_eq!(
        record
            .matches("\"type\":\"state\",\"part\":\"judge\"")
            .count(),
        2,
        "{record}"
    );
    // Another process resumes it: the judge's verdicts are shown again,
    // each after the call it decided.
    let work = dir.path().join("work");
    let mut again = Agent::start(dir.path(), Some("key"));
    let mut replayed = Vec::new();
    again.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut replayed,
    );
    again.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": work, "mcpServers": [],
                "replayFrom": { "type": "start" } }),
        &mut replayed,
    );
    let mut told: Vec<&str> = (replayed.iter())
        .filter(|message| kind(message) == "tool_call_update")
        .filter_map(|message| update(message)["title"].as_str())
        .collect();
    told.dedup();
    assert_eq!(
        told,
        [
            "Run echo cleared",
            "Judge allowed: Run echo cleared",
            "Run echo doubted",
            "Judge asks a person: Run echo doubted",
        ],
        "{replayed:?}"
    );
    assert!(again.end().success());
}

#[test]
fn in_ask_the_judge_is_not_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, _session, heard, asked) = judged_session(
        dir.path(),
        vec![outside("call_bash", "echo x"), Reply::Text(&["done"])],
        vec![judged(0.0, 0.0)],
        "ask",
    );
    let question = heard.last().unwrap();
    assert_eq!(question["method"], json!("session/request_permission"));
    assert!(asked.try_recv().is_err());
    assert!(agent.end().success());
}

#[test]
fn a_judge_that_does_not_answer_leaves_the_call_to_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, _session, heard, _asked) = judged_session(
        dir.path(),
        vec![outside("call_bash", "echo x"), Reply::Text(&["done"])],
        vec![json!({ "model": "clef", "usage": {}, "answers": {} })],
        "auto",
    );
    let failed = tool_call(&heard, "judge-call_bash", "failed").expect("the judge's failure");
    assert_eq!(failed["title"], json!("Judge could not decide: Run echo x"));
    assert!(
        (failed["content"].to_string()).contains("the answer has no probability for `harmful`"),
        "{failed}"
    );
    let question = heard.last().unwrap();
    assert!(
        question["params"]["description"]
            .as_str()
            .unwrap()
            .contains("The judge could not decide: the answer has no probability for `harmful`"),
        "{question}"
    );
    assert_eq!(
        heard.last().unwrap()["method"],
        json!("session/request_permission")
    );
    assert!(agent.end().success());
}

#[test]
fn a_reply_that_announces_a_step_without_taking_it_goes_on_once_the_model_should_act() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Text(&["I will now run the tests."]),
        Reply::Text(&["The tests pass."]),
    ]);
    let (decide_url, asked) =
        serve_decisions(vec![next_speaker("model", 0.95), next_speaker("user", 0.1)]);
    configure_with_decisions(dir.path(), &url, &decide_url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    prompt(&mut agent, &session, "test it", &mut heard);

    // The model was asked again, after a message saying to go on, which
    // the person saw.
    let sent: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent[1].to_string().contains("Continue the work"),
        "{}",
        sent[1]
    );
    assert!(heard.iter().any(|message| kind(message) == "user_message"
        && message.to_string().contains("Continue the work")));
    assert_eq!(
        update(heard.last().unwrap())["stopReason"],
        json!("end_turn")
    );
    // The check was asked of both replies, and stopped at the second.
    let questions: Vec<Value> = asked.try_iter().collect();
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0]["state"]["user_request"], json!("test it"));
    assert_eq!(
        questions[1]["state"]["harness_continuations_so_far"],
        json!(1)
    );
    assert!(agent.end().success());
}

/// The names of the tools a request offers.
fn offered(body: &Value) -> Vec<String> {
    (body["tools"].as_array().into_iter().flatten())
        .filter_map(|tool| tool["function"]["name"].as_str())
        .map(str::to_string)
        .collect()
}

/// A session in `dir` with a task child's requests answered by `child`
/// and the rest by `parent`, prompted with `text`; the agent, the session,
/// what it said up to the first turn's end, and the bodies sent.
fn tasking(
    dir: &Path,
    parent: Vec<Reply>,
    child: Vec<Reply>,
    text: &str,
) -> (Agent, String, Vec<Value>, mpsc::Receiver<Value>) {
    tasking_routed(dir, parent, vec![(CHILD_ASKS, child)], text)
}

/// [`tasking`], with `routes` for the requests they mark.
fn tasking_routed(
    dir: &Path,
    parent: Vec<Reply>,
    routes: Vec<(&'static str, Vec<Reply>)>,
    text: &str,
) -> (Agent, String, Vec<Value>, mpsc::Receiver<Value>) {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, bodies) = serve_routed(routes, parent, json!({ "data": [] }));
    configure(dir, &url);
    let mut agent = Agent::start(dir, Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] }),
        &mut heard,
    );
    (agent, session, heard, bodies)
}

/// Whether `message` is the agent saying `text`.
fn says(message: &Value, text: &str) -> bool {
    kind(message) == "agent_message" && update(message)["content"][0]["text"] == json!(text)
}

/// The child the session was told of first.
fn told_child(heard: &[Value]) -> String {
    (heard.iter())
        .find(|message| kind(message) == "subagent_update")
        .and_then(|message| update(message)["sessionId"].as_str())
        .expect("a child was told of")
        .to_string()
}

/// The bodies sent for the parent and for the child.
fn split(bodies: &mpsc::Receiver<Value>) -> (Vec<Value>, Vec<Value>) {
    bodies
        .try_iter()
        .partition(|body| !body.to_string().contains(CHILD_ASKS))
}

#[test]
fn a_task_runs_in_the_background_and_its_reply_wakes_the_parent() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard, bodies) = tasking(
        dir.path(),
        vec![
            Reply::Call(
                "call_task",
                "task",
                json!({ "description": "find the greeting", "prompt": "Find where hello is said." }),
            ),
            Reply::Text(&["started"]),
            Reply::Text(&["noted"]),
        ],
        vec![Reply::After(
            Duration::from_millis(1500),
            Box::new(Reply::Text(&["hello is in a.txt"])),
        )],
        "where is hello?",
    );
    // The call returns at once: the turn ends while the child runs.
    agent.updates_until(&mut heard, |message| says(message, "started"));
    agent.updates_until(&mut heard, is_idle);
    let child = told_child(&heard);
    let ran = tool_call(&heard, "call_task", "completed").expect("task ran");
    assert_eq!(ran["rawOutput"]["taskSessionId"], json!(child), "{ran}");
    assert!(
        update(heard.last().unwrap())["background"]
            .as_array()
            .unwrap()
            .contains(&json!({ "type": "subagent", "sessionId": child })),
        "{}",
        heard.last().unwrap()
    );
    let first = (heard.iter())
        .find(|message| kind(message) == "subagent_update")
        .unwrap();
    assert_eq!(first["params"]["sessionId"], json!(session));
    assert_eq!(update(first)["title"], json!("find the greeting"));
    assert_eq!(update(first)["capabilities"], json!({ "cancel": {} }));

    // Its reply wakes the parent.
    agent.updates_until(&mut heard, |message| says(message, "noted"));
    agent.updates_until(&mut heard, is_idle);
    assert_eq!(update(heard.last().unwrap())["background"], json!([]));
    // The client asks nothing of a child but to stop: not while it runs,
    // and not once it has ended.
    for (method, params) in [
        (
            "session/prompt",
            json!({ "sessionId": child, "prompt": [{ "type": "text", "text": "hi" }] }),
        ),
        (
            "session/resume",
            json!({ "sessionId": child, "cwd": "/tmp", "mcpServers": [] }),
        ),
        ("session/close", json!({ "sessionId": child })),
    ] {
        let refused = agent.ask_refused(method, params);
        assert_eq!(refused["code"], json!(-32602), "{method}: {refused}");
    }
    // The child's own session was told how its work ended.
    let ended = (heard.iter())
        .find(|message| is_idle(message) && message["params"]["sessionId"] == json!(child))
        .expect("the child's idle state");
    assert_eq!(update(ended)["stopReason"], json!("end_turn"), "{ended}");
    let last_told = (heard.iter())
        .rfind(|message| kind(message) == "subagent_update")
        .unwrap();
    assert_eq!(update(last_told)["state"]["state"], json!("idle"));
    assert_eq!(update(last_told)["capabilities"], Value::Null);

    let (parent, children) = split(&bodies);
    assert_eq!((parent.len(), children.len()), (3, 1));
    assert!(offered(&parent[0]).contains(&"task".to_string()));
    assert!(offered(&parent[0]).contains(&"task_stop".to_string()));
    assert_eq!(
        offered(&children[0]),
        [
            "fs_read",
            "fs_glob",
            "fs_grep",
            "bash",
            "web_search",
            "web_fetch"
        ],
    );
    let child_request = children[0].to_string();
    assert!(child_request.contains("Find where hello is said."));
    assert!(child_request.contains("write nowhere"));
    assert!(
        !child_request.contains("where is hello?"),
        "the child sees only its prompt"
    );
    assert!(!parent[1].to_string().contains("<task_result id="));
    let told = parent[2].to_string();
    assert!(
        told.contains(&format!(
            "<task_result id=\\\"{child}\\\" status=\\\"completed\\\">"
        )),
        "{told}"
    );
    assert!(told.contains("hello is in a.txt"), "{told}");
    assert!(told.contains("not the person"), "{told}");

    // Only the parent is listed; the child is recorded, naming it.
    let mut agent = agent;
    let listed = agent.ask("session/list", json!({}), &mut heard);
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    let record =
        std::fs::read_to_string(dir.path().join("sessions").join(format!("{child}.jsonl")))
            .unwrap();
    // What the child is, the first line after the header.
    let task: Value = serde_json::from_str(record.lines().nth(1).unwrap()).unwrap();
    assert_eq!(task["type"], json!("state"));
    assert_eq!(task["part"], json!("task"));
    assert_eq!(task["value"]["parent"], json!(session));
    assert_eq!(task["value"]["role"], json!("explore"));
    assert!(agent.end().success());
}

#[test]
fn a_task_asks_a_person_under_its_own_session_while_its_parent_is_idle() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard, _bodies) = tasking(
        dir.path(),
        vec![
            Reply::Call(
                "call_task",
                "task",
                json!({ "description": "run it", "prompt": "Run echo.", "role": "general" }),
            ),
            Reply::Text(&["started"]),
            Reply::Text(&["done"]),
        ],
        vec![
            Reply::After(
                Duration::from_millis(1000),
                Box::new(Reply::Call(
                    "call_bash",
                    "bash",
                    json!({ "command": "echo from-the-child", "outside_sandbox": true }),
                )),
            ),
            Reply::Text(&["ran it"]),
        ],
        "go",
    );
    agent.updates_until(&mut heard, |message| says(message, "started"));
    agent.updates_until(&mut heard, is_idle);
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let child = told_child(&heard);
    let asked = heard.last().unwrap().clone();
    assert_eq!(asked["params"]["sessionId"], json!(child));
    assert_ne!(child, session);
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, |message| says(message, "done"));
    agent.updates_until(&mut heard, is_idle);
    assert!(agent.end().success());
}

#[test]
fn a_task_the_model_stops_is_not_told_of_again() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, _session, mut heard, bodies) = tasking(
        dir.path(),
        vec![
            Reply::Call(
                "call_task",
                "task",
                json!({ "description": "slow", "prompt": "Take your time." }),
            ),
            Reply::StopTask("call_stop"),
            Reply::Text(&["stopped it"]),
        ],
        vec![Reply::After(
            Duration::from_secs(3),
            Box::new(Reply::Text(&["late"])),
        )],
        "go",
    );
    agent.updates_until(&mut heard, |message| says(message, "stopped it"));
    agent.updates_until(&mut heard, is_idle);
    let stopped = tool_call(&heard, "call_stop", "completed").expect("task_stop ran");
    assert!(stopped["rawOutput"]["stopped"].is_string(), "{stopped}");
    assert_eq!(update(heard.last().unwrap())["background"], json!([]));
    // Nothing more: the child's late reply starts no turn.
    std::thread::sleep(Duration::from_secs(4));
    let more: Vec<Value> = agent.said.try_iter().collect();
    assert!(
        !more.iter().any(|message| says(message, "late")),
        "{more:?}"
    );
    let (parent, _) = split(&bodies);
    assert_eq!(parent.len(), 3);
    assert!(
        !parent
            .iter()
            .any(|body| body.to_string().contains("<task_result id=")),
    );
    heard.extend(more);
    assert!(agent.end().success());
}

#[test]
fn a_task_goes_on_past_its_parents_cancel_and_the_client_can_stop_one() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, session, mut heard, bodies) = tasking_routed(
        dir.path(),
        // The turn that is cancelled.
        vec![
            Reply::Call(
                "call_task",
                "task",
                json!({ "description": "quick", "prompt": "Say done." }),
            ),
            Reply::After(Duration::from_secs(3), Box::new(Reply::Text(&["never"]))),
        ],
        vec![
            (
                CHILD_ASKS,
                vec![
                    Reply::After(Duration::from_secs(1), Box::new(Reply::Text(&["done"]))),
                    Reply::After(Duration::from_secs(4), Box::new(Reply::Text(&["late"]))),
                ],
            ),
            // The second prompt's turn, which starts the second child.
            (
                "again, slowly",
                vec![
                    Reply::Call(
                        "call_task_2",
                        "task",
                        json!({ "description": "slow", "prompt": "Say late." }),
                    ),
                    Reply::Text(&["started again"]),
                ],
            ),
            // The turn the first child's report starts.
            ("<task_result id=", vec![Reply::Text(&["noted"])]),
        ],
        "go",
    );
    // The parent's turn is cancelled while its child runs.
    agent.updates_until(&mut heard, |message| kind(message) == "subagent_update");
    let first = told_child(&heard);
    agent.send(json!({ "jsonrpc": "2.0", "method": "session/cancel",
                       "params": { "sessionId": session } }));
    agent.updates_until(&mut heard, |message| {
        is_idle(message) && update(message)["stopReason"] == json!("cancelled")
    });
    // The child still reports, and wakes the parent.
    agent.updates_until(&mut heard, |message| says(message, "noted"));
    agent.updates_until(&mut heard, is_idle);

    // A child the client stops is not told of.
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "again, slowly" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| says(message, "started again"));
    agent.updates_until(&mut heard, is_idle);
    let second = (heard.iter())
        .filter(|message| kind(message) == "subagent_update")
        .filter_map(|message| update(message)["sessionId"].as_str())
        .find(|child| *child != first)
        .unwrap()
        .to_string();
    agent.send(json!({ "jsonrpc": "2.0", "method": "session/cancel",
                       "params": { "sessionId": second } }));
    agent.updates_until(&mut heard, |message| {
        kind(message) == "state_update" && update(message)["background"] == json!([])
    });
    std::thread::sleep(Duration::from_secs(4));
    let more: Vec<Value> = agent.said.try_iter().collect();
    assert!(
        !more.iter().any(|message| kind(message) == "agent_message"),
        "{more:?}"
    );
    let (parent, _) = split(&bodies);
    let told = format!("<task_result id=\\\"{second}\\\"");
    assert!(
        !(parent.iter()).any(|body| body.to_string().contains(&told)),
        "the stopped child was told of"
    );
    assert!(agent.end().success());
}

#[test]
fn a_task_running_when_the_agent_ends_is_told_as_lost_in_the_next_process() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, session, mut heard, _bodies) = tasking(
        dir.path(),
        vec![
            Reply::Call(
                "call_task",
                "task",
                json!({ "description": "slow", "prompt": "Take your time." }),
            ),
            Reply::Text(&["started"]),
        ],
        vec![Reply::After(
            Duration::from_secs(30),
            Box::new(Reply::Text(&["late"])),
        )],
        "go",
    );
    agent.updates_until(&mut heard, |message| says(message, "started"));
    agent.updates_until(&mut heard, is_idle);
    let child = told_child(&heard);
    assert!(agent.end().success());

    let (url, bodies) = serve_script(vec![Reply::Text(&["ok"])]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    agent.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": dir.path().join("work"), "mcpServers": [] }),
        &mut heard,
    );
    assert!(
        !heard
            .iter()
            .any(|message| kind(message) == "subagent_update"),
        "no child runs"
    );
    prompt(&mut agent, &session, "again", &mut heard);
    assert!(agent.end().success());
    let sent = bodies.try_iter().next().unwrap().to_string();
    assert!(
        sent.contains(&format!(
            "<task_result id=\\\"{child}\\\" status=\\\"lost\\\">"
        )),
        "{sent}"
    );
}

#[test]
fn a_host_web_fetch_is_let_reach_stays_open_for_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    // `.invalid` never resolves: each fetch fails without reaching anything.
    let (url, bodies) = serve_script(vec![
        Reply::Call(
            "call_first",
            "web_fetch",
            json!({ "url": "https://docs.example.invalid/a" }),
        ),
        Reply::Call(
            "call_second",
            "web_fetch",
            json!({ "url": "https://docs.example.invalid/b" }),
        ),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "read the docs" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let asked = heard.last().unwrap().clone();
    assert_eq!(
        asked["params"]["subject"]["toolCall"]["toolCallId"],
        json!("call_first")
    );
    assert!(
        asked.to_string().contains("docs.example.invalid"),
        "{asked}"
    );
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, is_idle);
    // The second fetch, to the same host, was not asked about.
    let asks = (heard.iter())
        .filter(|message| message["method"] == json!("session/request_permission"))
        .count();
    assert_eq!(asks, 1);
    assert!(tool_call(&heard, "call_second", "failed").is_some());
    // The model is offered web_fetch, and web_search without a key too.
    let first = bodies.recv().unwrap().to_string();
    assert!(first.contains("\"web_fetch\""), "{first}");
    assert!(first.contains("\"web_search\""), "{first}");
    assert!(agent.end().success());
}

#[test]
fn a_directorys_instructions_come_once_when_a_tool_first_reads_there() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::create_dir_all(work.join("lib/deep")).unwrap();
    std::fs::write(work.join("AGENTS.md"), "Answer in one word.\n").unwrap();
    std::fs::write(work.join("lib/AGENTS.md"), "Lib rule.\n").unwrap();
    std::fs::write(work.join("lib/deep/AGENTS.md"), "Deep rule.\n").unwrap();
    std::fs::write(work.join("lib/deep/a.txt"), "a\n").unwrap();
    std::fs::write(work.join("lib/deep/b.txt"), "b\n").unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_a", "fs_read", json!({ "path": "lib/deep/a.txt" })),
        Reply::Call("call_b", "fs_read", json!({ "path": "lib/deep/b.txt" })),
        Reply::Text(&["read"]),
    ]);
    configure_trusting(dir.path(), &url, Some(&work));
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    prompt(&mut agent, &session, "read them", &mut heard);
    assert!(agent.end().success());

    let sent: Vec<String> = bodies.try_iter().map(|body| body.to_string()).collect();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(!sent[0].contains("<instructions>"), "{}", sent[0]);
    let after_a = &sent[1];
    assert_eq!(after_a.matches("<instructions>").count(), 1, "{after_a}");
    let lib = after_a
        .find("## lib/AGENTS.md\\n\\nLib rule.")
        .expect(after_a);
    let deep = (after_a.find("## lib/deep/AGENTS.md\\n\\nDeep rule.")).expect(after_a);
    assert!(lib < deep, "{after_a}");
    // The top's file is in the system prompt alone.
    assert_eq!(
        after_a.matches("Answer in one word.").count(),
        1,
        "{after_a}"
    );
    // Reading there again gives nothing more.
    assert_eq!(sent[2].matches("<instructions>").count(), 1, "{}", sent[2]);
    assert!(
        !(heard.iter()).any(|message| message.to_string().contains("Lib rule.")),
        "the person is not shown them"
    );
}

#[test]
fn a_trusted_projects_instructions_and_skills_are_in_its_prompt_and_skills_load_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let skill = work.join(".agents/skills/greet");
    std::fs::create_dir_all(skill.join("references")).unwrap();
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: greet\ndescription: Greets the reader by name.\n---\n\nSay hello warmly.\n",
    )
    .unwrap();
    std::fs::write(skill.join("references/names.md"), "Use the given name.\n").unwrap();
    let broken = work.join(".agents/skills/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(
        broken.join("SKILL.md"),
        "---\nname: broken\ndescription: [never closed\n---\n",
    )
    .unwrap();
    std::fs::write(work.join("AGENTS.md"), "Answer in one word.\n").unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_skill", "load_skill", json!({ "name": "greet" })),
        Reply::Call(
            "call_file",
            "load_skill",
            json!({ "name": "greet/references/names.md" }),
        ),
        Reply::Text(&["hello"]),
    ]);
    configure_trusting(dir.path(), &url, Some(&work));
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "greet me" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    assert!(
        !(heard.iter()).any(|message| message["method"] == json!("session/request_permission")),
        "loading a skill is not asked about"
    );
    assert!(tool_call(&heard, "call_skill", "completed").is_some());
    assert!(
        tool_call(&heard, "call_skill", "pending")
            .is_some_and(|pending| pending["title"] == json!("Load skill greet"))
    );
    let sent: Vec<Value> = bodies.try_iter().collect();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let system = sent[0]["messages"][0]["content"].to_string();
    assert!(
        system.contains("## AGENTS.md\\n\\nAnswer in one word."),
        "{system}"
    );
    assert!(system.contains("# Skills"), "{system}");
    assert!(
        system.contains("greet: Greets the reader by name."),
        "{system}"
    );
    assert!(offered(&sent[0]).contains(&"load_skill".to_string()));
    let after_skill = sent[1].to_string();
    assert!(after_skill.contains("Say hello warmly."), "{after_skill}");
    assert!(after_skill.contains("references/names.md"), "{after_skill}");
    let after_file = sent[2].to_string();
    assert!(after_file.contains("Use the given name."), "{after_file}");

    // A skill file that does not read is told of once a session, not at
    // each turn.
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "again" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    let told: Vec<&str> = (heard.iter())
        .filter(|message| kind(message) == "notice")
        .map(|message| update(message)["description"].as_str().unwrap())
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("broken/SKILL.md") && told[0].contains("not YAML"),
        "{told:?}"
    );
    assert!(agent.end().success());
}

#[test]
fn a_title_is_made_by_small_model_when_there_is_one() {
    let dir = tempfile::tempdir().unwrap();
    let (main, bodies) = serve_completions_telling(&["Hello"]);
    let (small, _) = serve_completions_telling(&["unused"]);
    std::fs::write(
        dir.path().join("config.toml"),
        "default_model = { provider = \"local\", model = \"m\" }\n\
         small_model = { provider = \"small\", model = \"s\" }\n",
    )
    .unwrap();
    endpoint(dir.path(), "local", &main);
    endpoint(dir.path(), "small", &small);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/tmp", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "hello" }] }),
        &mut heard,
    );
    let titled = |message: &Value| {
        kind(message) == "session_info_update" && update(message)["title"] == json!("Title by s")
    };
    agent.updates_until(&mut heard, is_idle);
    if !heard.iter().any(titled) {
        agent.updates_until(&mut heard, titled);
    }
    // The turn itself ran on the session's model.
    assert_eq!(bodies.try_iter().count(), 1);
    assert!(agent.end().success());
}

#[test]
fn in_the_read_only_mode_a_write_is_refused_unasked_and_the_mode_is_there_without_a_judge() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call(
            "call_write",
            "fs_write",
            json!({ "path": "a.txt", "content": "a" }),
        ),
        Reply::Call("call_enter", "worktree_enter", json!({})),
        Reply::Text(&["done"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    // With no decision model, the mode is there: read-only or ask, ask
    // first; there is no auto.
    let mode = option(&started["configOptions"], "mode");
    assert_eq!(mode["category"], json!("mode"));
    assert_eq!(mode["currentValue"], json!("ask"));
    let modes: Vec<&str> = (mode["options"].as_array().unwrap().iter())
        .map(|entry| entry["value"].as_str().unwrap())
        .collect();
    assert_eq!(modes, ["read-only", "ask"]);
    let refused = agent.ask_refused(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "mode", "type": "id", "value": "auto" }),
    );
    assert_eq!(refused["code"], json!(-32602), "{refused}");
    agent.ask(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "mode", "type": "id", "value": "read-only" }),
        &mut heard,
    );

    prompt(&mut agent, &session, "write a file", &mut heard);
    assert!(
        !(heard.iter()).any(|message| message["method"] == json!("session/request_permission")),
        "a refused call is not asked about"
    );
    assert!(!work.join("a.txt").exists());
    let sent: Vec<Value> = bodies.try_iter().collect();
    // The tools are offered as in any mode; the model is told each call
    // was not run, and why.
    assert!(offered(&sent[0]).contains(&"fs_write".to_string()));
    let after_write = sent[1].to_string();
    assert!(
        after_write.contains("read-only mode") && after_write.contains("`fs_write` changes files"),
        "{after_write}"
    );
    let after_enter = sent[2].to_string();
    assert!(
        after_enter.contains("`worktree_enter` changes the repository"),
        "{after_enter}"
    );
    assert!(agent.end().success());
}

#[test]
fn with_clearing_and_compaction_off_the_conversation_is_sent_whole() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    for name in ["a", "b", "c", "d", "e"] {
        let line = format!("FILE-{}-{}\n", name.to_uppercase(), "x".repeat(91));
        std::fs::write(work.join(format!("{name}.txt")), line.repeat(400)).unwrap();
    }
    // Past both thresholds of a 200k window, as in the test with them on.
    let (url, bodies) = serve_endpoint(
        vec![
            using(1_000, read_of("call_a", "a.txt")),
            using(1_000, read_of("call_b", "b.txt")),
            using(1_000, read_of("call_c", "c.txt")),
            using(1_000, read_of("call_d", "d.txt")),
            using(150_000, read_of("call_e", "e.txt")),
            using(190_000, Reply::Text(&["read them"])),
            Reply::Text(&["after"]),
        ],
        json!({ "data": [{ "id": "m", "context_length": 200_000 }] }),
    );
    configure(dir.path(), &url);
    let config = dir.path().join("config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("\n[context]\nclearing = false\ncompaction = false\n");
    std::fs::write(&config, text).unwrap();
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();

    prompt(&mut agent, &session, "read the files", &mut heard);
    prompt(&mut agent, &session, "go on", &mut heard);
    let sent: Vec<Value> = bodies.try_iter().collect();
    // No summary was asked for, and the last request has every read whole.
    assert_eq!(sent.len(), 7, "{sent:?}");
    let last = sent[6].to_string();
    assert!(!last.contains("An old tool result was cleared"), "{last}");
    assert!(!last.contains("Please summarize"), "{last}");
    for marker in ["FILE-A", "FILE-B", "FILE-C", "FILE-D", "FILE-E"] {
        assert!(last.contains(marker), "{marker}");
    }
    assert!(!(heard.iter()).any(|message| kind(message) == "compaction_update"));
    assert!(agent.end().success());
}

/// A session whose model starts `command` as a background job (outside the
/// sandbox, approved) and ends its turn, its later answers `after`; the
/// agent, the session, the job's id, what it said up to the turn's end, and
/// what the endpoint was sent.
fn started_a_job(
    dir: &Path,
    command: &str,
    after: Vec<Reply>,
) -> (Agent, String, String, Vec<Value>, mpsc::Receiver<Value>) {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut replies = vec![
        Reply::Call(
            "call_bash",
            "bash",
            json!({ "command": command, "outside_sandbox": true, "run_in_background": true }),
        ),
        Reply::Text(&["started"]),
    ];
    replies.extend(after);
    let (url, bodies) = serve_script(replies);
    configure(dir, &url);
    let mut agent = Agent::start(dir, Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    let asked = heard.last().unwrap().clone();
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, |message| {
        kind(message) == "agent_message"
            && update(message)["content"][0]["text"] == json!("started")
    });
    agent.updates_until(&mut heard, is_idle);
    let ran = tool_call(&heard, "call_bash", "completed").expect("bash ran");
    assert_eq!(
        ran["rawOutput"]["termination"],
        json!("background"),
        "{ran}"
    );
    let job = ran["rawOutput"]["job_id"].as_str().unwrap().to_string();
    (agent, session, job, heard, bodies)
}

/// The terminal updates `heard` has of `job`.
fn terminal_updates<'a>(heard: &'a [Value], job: &str) -> Vec<&'a Value> {
    (heard.iter())
        .filter(|message| kind(message) == "terminal_update")
        .map(update)
        .filter(|update| update["terminalId"] == json!(job))
        .collect()
}

#[test]
fn a_background_job_is_listed_and_its_end_starts_a_turn_that_tells_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, _session, job, mut heard, bodies) = started_a_job(
        dir.path(),
        "sleep 2; echo job-output; exit 4",
        vec![Reply::Text(&["noted"])],
    );
    // The client was told of the terminal before a state listed it.
    let announced = (heard.iter())
        .position(|message| {
            kind(message) == "terminal_update" && update(message)["terminalId"] == json!(job)
        })
        .expect("the terminal was announced");
    let listed = (heard.iter())
        .position(|message| {
            kind(message) == "state_update"
                && update(message)["background"]
                    == json!([{ "type": "terminal", "terminalId": job }])
        })
        .expect("a state listed the job");
    assert!(announced < listed);
    assert_eq!(
        terminal_updates(&heard, &job)[0]["capabilities"],
        json!({ "cancel": {} })
    );
    // The turn's end still lists it.
    assert_eq!(
        update(heard.last().unwrap())["background"],
        json!([{ "type": "terminal", "terminalId": job }])
    );

    // The job ends: the client is told, and a turn the agent starts tells
    // the model.
    agent.updates_until(&mut heard, |message| {
        kind(message) == "agent_message" && update(message)["content"][0]["text"] == json!("noted")
    });
    agent.updates_until(&mut heard, is_idle);
    // The report's turn sends its own messages, not the earlier ones.
    let told_again = (heard.iter())
        .filter(|message| {
            kind(message) == "agent_message"
                && update(message)["content"][0]["text"] == json!("started")
        })
        .count();
    assert_eq!(told_again, 1);
    let ended = *terminal_updates(&heard, &job).last().unwrap();
    assert_eq!(ended["exitStatus"]["exitCode"], json!(4), "{ended}");
    assert_eq!(ended["capabilities"], Value::Null);
    assert_eq!(update(heard.last().unwrap())["background"], json!([]));
    assert!(agent.end().success());
    let bodies: Vec<Value> = bodies.try_iter().collect();
    let told = bodies.last().unwrap().to_string();
    assert!(told.contains("<background_job"), "{told}");
    assert!(told.contains("job-output"), "{told}");
    assert!(told.contains("not the person"), "{told}");
}

#[test]
fn a_job_running_when_the_agent_ends_is_told_to_the_model_as_lost_in_the_next_process() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("work").join("marker");
    let (agent, session, job, _heard, _bodies) = started_a_job(
        dir.path(),
        &format!("sleep 3; touch {}", marker.display()),
        vec![],
    );
    assert!(agent.end().success());

    let (url, bodies) = serve_script(vec![Reply::Text(&["ok"])]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    agent.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": dir.path().join("work"), "mcpServers": [] }),
        &mut heard,
    );
    // Nothing runs: no terminal is announced, and no turn starts.
    assert!(terminal_updates(&heard, &job).is_empty());
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "again" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    assert!(agent.end().success());
    let sent = bodies.try_iter().next().unwrap().to_string();
    assert!(
        sent.contains(&format!("id=\\\"{job}\\\" status=\\\"lost\\\"")),
        "{sent}"
    );
    std::thread::sleep(Duration::from_secs(3));
    assert!(!marker.exists(), "the job outlived the agent");
}

#[test]
fn a_job_the_client_cancels_ends_without_telling_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("work").join("marker");
    let (mut agent, session, job, mut heard, bodies) = started_a_job(
        dir.path(),
        &format!("sleep 3; touch {}", marker.display()),
        vec![],
    );
    agent.ask(
        "terminal/cancel",
        json!({ "sessionId": session, "terminalId": job }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        kind(message) == "state_update" && update(message)["background"] == json!([])
    });
    let ended = *terminal_updates(&heard, &job).last().unwrap();
    assert!(ended.get("exitStatus").is_some(), "{ended}");
    // Nothing more: no turn starts.
    assert!(
        (agent.said.recv_timeout(Duration::from_secs(4))).is_err(),
        "the agent went on"
    );
    assert!(!marker.exists());
    assert!(agent.end().success());
    assert_eq!(bodies.try_iter().count(), 2);
}

/// The config file of `dir` naming `model` of the provider `local`.
fn configured_on(dir: &Path, model: &str) {
    std::fs::write(
        dir.join("config.toml"),
        format!("default_model = {{ provider = \"local\", model = \"{model}\" }}\n"),
    )
    .unwrap();
}

/// Waits for the options the agent sends when the configuration changed,
/// and answers the model option they carry.
fn changed_model(agent: &mut Agent, heard: &mut Vec<Value>) -> Value {
    let changed = |message: &Value| kind(message) == "config_option_update";
    if !heard.iter().any(changed) {
        agent.updates_until(heard, changed);
    }
    let last = heard.iter().rfind(|message| changed(message)).unwrap();
    option(&update(last)["configOptions"], "model")["currentValue"].clone()
}

#[test]
fn a_changed_default_model_grant_and_trusted_project_reach_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(work.join("AGENTS.md"), "Answer in one word.\n").unwrap();
    let secret = outside.join("secret.txt");
    std::fs::write(&secret, "outside text\n").unwrap();
    let (url, bodies) = serve_endpoint(
        vec![
            Reply::Text(&["one"]),
            Reply::Call(
                "call_read",
                "fs_read",
                json!({ "path": secret.display().to_string() }),
            ),
            Reply::Text(&["two"]),
        ],
        json!({ "data": [{ "id": "m" }, { "id": "m2" }, { "id": "n" }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    // The options come again once the models are listed.
    let is_update = |message: &Value| kind(message) == "config_option_update";
    if !heard.iter().any(is_update) {
        agent.updates_until(&mut heard, is_update);
    }
    heard.clear();

    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "hello" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    let first = bodies.recv().unwrap();
    assert_eq!(first["model"], json!("m"), "{first}");
    let system = first["messages"][0]["content"].to_string();
    assert!(!system.contains("Answer in one word."), "{system}");

    // The default model, the project's trust and a grant change together.
    std::fs::write(
        dir.path().join("config.toml"),
        format!(
            "trusted_projects = [\"{work}\"]\n\
             default_model = {{ provider = \"local\", model = \"m2\" }}\n\
             [[grants.project]]\n\
             root = \"{work}\"\n\
             trees = [\"{outside}\"]\n",
            work = work.display(),
            outside = outside.display(),
        ),
    )
    .unwrap();
    heard.clear();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "read it" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    assert!(
        !(heard.iter()).any(|message| message["method"] == json!("session/request_permission")),
        "the granted tree is read unasked: {heard:?}"
    );
    let read = tool_call(&heard, "call_read", "completed").expect("the granted file was read");
    assert!(
        read["rawOutput"]["content"]
            .as_str()
            .unwrap()
            .contains("outside text"),
        "{read}"
    );
    let second = bodies.recv().unwrap();
    assert_eq!(second["model"], json!("m2"), "{second}");
    let system = second["messages"][0]["content"].to_string();
    assert!(system.contains("Answer in one word."), "{system}");
    let third = bodies.recv().unwrap();
    assert_eq!(third["model"], json!("m2"), "{third}");
    assert!(third.to_string().contains("outside text"), "{third}");

    // The options follow the change, with the models listed again.
    let changed = changed_model(&mut agent, &mut heard);
    assert_eq!(changed, json!("local/m2"));
    let told = (heard.iter())
        .rfind(|message| kind(message) == "config_option_update")
        .unwrap();
    let listed = values(option(&update(told)["configOptions"], "model"));
    assert!(
        listed.contains(&"local/n".to_string()) && listed.contains(&"local/m2".to_string()),
        "{listed:?}"
    );
    assert!(agent.end().success());
}

#[test]
fn a_session_that_switched_models_keeps_its_model_when_the_default_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (url, bodies) = serve_endpoint(
        vec![Reply::Text(&["ok"])],
        json!({ "data": [{ "id": "m" }, { "id": "n" }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/set_config_option",
        json!({ "sessionId": session, "configId": "model",
                "type": "id", "value": "local/n" }),
        &mut heard,
    );
    configured_on(dir.path(), "m2");
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    let sent = bodies.recv().unwrap();
    assert_eq!(sent["model"], json!("n"), "{sent}");
    assert!(agent.end().success());
}

#[test]
fn a_running_turn_keeps_the_settings_it_started_with() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call(
            "call_bash",
            "bash",
            json!({ "command": "echo ran", "outside_sandbox": true }),
        ),
        Reply::Text(&["done"]),
        Reply::Text(&["next"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, |message| {
        message["method"] == json!("session/request_permission")
    });
    // The files change while the turn waits for the person.
    configured_on(dir.path(), "m2");
    let asked = heard.last().unwrap().clone();
    agent.send(json!({ "jsonrpc": "2.0", "id": asked["id"],
                       "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } } }));
    agent.updates_until(&mut heard, is_idle);
    let first = bodies.recv().unwrap();
    let second = bodies.recv().unwrap();
    assert_eq!(first["model"], json!("m"), "{first}");
    assert_eq!(second["model"], json!("m"), "{second}");

    // The next turn runs on what the files say now.
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "again" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    let third = bodies.recv().unwrap();
    assert_eq!(third["model"], json!("m2"), "{third}");
    assert!(agent.end().success());
}

#[test]
fn a_config_that_does_not_parse_keeps_the_settings_and_is_told_once() {
    let dir = tempfile::tempdir().unwrap();
    let (url, bodies) = serve_endpoint(
        vec![
            Reply::Text(&["one"]),
            Reply::Text(&["two"]),
            Reply::Text(&["three"]),
            Reply::Text(&["four"]),
        ],
        json!({ "data": [{ "id": "m" }, { "id": "m2" }, { "id": "n" }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    let prompt = |agent: &mut Agent, text: &str, heard: &mut Vec<Value>| {
        agent.ask(
            "session/prompt",
            json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] }),
            heard,
        );
        agent.updates_until(heard, is_idle);
    };
    prompt(&mut agent, "one", &mut heard);
    let first = bodies.recv().unwrap();
    assert_eq!(first["model"], json!("m"), "{first}");

    // A file that does not parse: the settings stay as they were, and the
    // session is told once.
    std::fs::write(dir.path().join("config.toml"), "default_model = {\n").unwrap();
    heard.clear();
    prompt(&mut agent, "two", &mut heard);
    let second = bodies.recv().unwrap();
    assert_eq!(second["model"], json!("m"), "{second}");
    let notices: Vec<&Value> = (heard.iter())
        .filter(|message| kind(message) == "notice")
        .map(update)
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0]["severity"], json!("warning"), "{notices:?}");
    let description = notices[0]["description"].as_str().unwrap();
    assert!(description.contains("config.toml"), "{description}");
    assert!(description.contains("could not parse"), "{description}");
    assert!(
        description.contains("settings from before are used"),
        "{description}"
    );

    // Still broken: not told again.
    heard.clear();
    prompt(&mut agent, "three", &mut heard);
    let third = bodies.recv().unwrap();
    assert_eq!(third["model"], json!("m"), "{third}");
    assert!(
        !(heard.iter()).any(|message| kind(message) == "notice"),
        "{heard:?}"
    );

    // Right again: the change is taken, and the model list read again.
    configured_on(dir.path(), "m2");
    heard.clear();
    prompt(&mut agent, "four", &mut heard);
    let fourth = bodies.recv().unwrap();
    assert_eq!(fourth["model"], json!("m2"), "{fourth}");
    assert!(
        !(heard.iter()).any(|message| kind(message) == "notice"),
        "{heard:?}"
    );
    let changed = changed_model(&mut agent, &mut heard);
    assert_eq!(changed, json!("local/m2"));
    let told = (heard.iter())
        .rfind(|message| kind(message) == "config_option_update")
        .unwrap();
    let listed = values(option(&update(told)["configOptions"], "model"));
    assert!(
        listed.contains(&"local/n".to_string()),
        "the list was read again: {listed:?}"
    );
    assert!(agent.end().success());
}

#[test]
fn the_versions_of_the_files_a_session_read_are_kept_when_the_configuration_changes() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a.txt"), "hello\n").unwrap();
    let (url, bodies) = serve_script(vec![
        Reply::Call("call_read", "fs_read", json!({ "path": "a.txt" })),
        Reply::Text(&["one"]),
        Reply::Call(
            "call_edit",
            "fs_edit",
            json!({ "path": "a.txt", "edits": [
                { "old_string": "hello", "new_string": "goodbye" }
            ] }),
        ),
        Reply::Text(&["two"]),
    ]);
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": work, "mcpServers": [] }),
        &mut heard,
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "read" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    assert!(tool_call(&heard, "call_read", "completed").is_some());

    configured_on(dir.path(), "m2");
    heard.clear();
    agent.ask(
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "edit" }] }),
        &mut heard,
    );
    agent.updates_until(&mut heard, is_idle);
    let edited = tool_call(&heard, "call_edit", "completed").expect("the edit ran without a read");
    assert!(
        !edited.to_string().contains("has not been read"),
        "{edited}"
    );
    assert_eq!(
        std::fs::read_to_string(work.join("a.txt")).unwrap(),
        "goodbye\n"
    );
    let _ = bodies.try_iter().count();
    assert!(agent.end().success());
}

#[test]
fn a_changed_configuration_is_read_before_a_session_is_made_resumed_or_asked_its_options() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _bodies) = serve_endpoint(
        vec![Reply::Text(&["ok"])],
        json!({ "data": [{ "id": "m" }, { "id": "m2" }, { "id": "n" }] }),
    );
    configure(dir.path(), &url);
    let mut agent = Agent::start(dir.path(), Some("key"));
    let mut heard = Vec::new();
    agent.ask(
        "initialize",
        json!({ "protocolVersion": 2, "info": { "name": "test", "version": "0" } }),
        &mut heard,
    );
    let asked = |agent: &mut Agent, params: Value, heard: &mut Vec<Value>| {
        let options = agent.ask("session/options", params, heard);
        option(&options["configOptions"], "model")["currentValue"].clone()
    };
    assert_eq!(
        asked(&mut agent, json!({ "cwd": "/" }), &mut heard),
        json!("local/m")
    );
    configured_on(dir.path(), "m2");
    assert_eq!(
        asked(&mut agent, json!({ "cwd": "/" }), &mut heard),
        json!("local/m2")
    );
    let started = agent.ask(
        "session/new",
        json!({ "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    assert_eq!(
        option(&started["configOptions"], "model")["currentValue"],
        json!("local/m2")
    );
    let session = started["sessionId"].as_str().unwrap().to_string();
    configured_on(dir.path(), "n");
    let resumed = agent.ask(
        "session/resume",
        json!({ "sessionId": session, "cwd": "/", "mcpServers": [] }),
        &mut heard,
    );
    assert_eq!(
        option(&resumed["configOptions"], "model")["currentValue"],
        json!("local/n")
    );
    assert_eq!(
        asked(
            &mut agent,
            json!({ "cwd": "/", "sessionId": session }),
            &mut heard
        ),
        json!("local/n")
    );
    assert!(agent.end().success());
}
