//! `horizon-scripted-agent`: an ACP v2 agent over its standard input and
//! output that answers as a script says, for the shell's tests of the agent
//! extension and its view (`tests/agent_view.rs`).
//!
//! It has one session at a time, named by its argument `--session <id>`,
//! else `HORIZON_SCRIPTED_SESSION` when that is set. Started with
//! `--many`, it has as many as it is asked for: each `session/new` names
//! one more, and a turn is the session's that was prompted. Given `--name
//! <name>`, it is that agent: its answers begin `<name>: `, for a test
//! with several agents to tell which answered. A new one, and one
//! resumed, comes with
//! `HORIZON_SCRIPTED_HISTORY` turns of history (none when unset). A prompt
//! is a turn of its own: the agent says `answer to: <prompt>`, except for
//! - `exit`: it ends the process;
//! - `ask`: it asks to write a file (a `session/request_permission`), and
//!   says `approved` or `denied` once answered; so does a prompt with a
//!   line that is `ask` among others, for one whose prompt another makes;
//! - `run`: it asks to run `npm test` in `/work` (a `command` subject,
//!   no tool call), offering `Allow once`, `Always allow npm test` and
//!   `Reject`, and says `chose <optionId>` (or `chose nothing`) once
//!   answered;
//! - `refuse`, or a prompt with a line that is: it refuses the prompt;
//! - a prompt with a line `fail <text>`: its turn ends in an error, which
//!   it tells as the text;
//! - `withdraw`: it asks so, then withdraws the request at once
//!   (`$/cancel_request`), and says `withdrawn, answered cancelled` once
//!   it is answered so;
//! - `stream <n>`: it says `part <i>` n times, a message each, 30 ms apart;
//! - `think <ms>`: it thinks for that long (a thought), then says
//!   `thought it over`;
//! - `hold <path>`: it says `holding` and waits until there is a file at
//!   the path, then says `let go` and answers the prompt, going on with
//!   what else it is asked meanwhile;
//! - `tools <n>`: it calls a tool n times, each after a thought, the
//!   call running for 40 ms, then says `read <n> files`;
//! - any other prompt comes back with the blocks it was sent in, and the
//!   answer names the links and images among them; started with
//!   `--images`, the agent takes images in a prompt, and with
//!   `--embedded`, files embedded in one;
//! - `links <text>`: it sends tool output and a Markdown reply with URLs;
//! - `picture <path>`: a tool call produces the PNG in the file at that
//!   path, and the reply says it between two lines of text;
//! - `ui <path>`: it makes the calls the file at the path has, a JSON array
//!   of `{"tool", "arguments"}` of the server `ui`'s tools, and says
//!   `shown`;
//! - `judged`: it runs two commands, each judged by a call of the agent's
//!   own (`think`), then warns of something (a notice), runs a third, whose
//!   judge fails, and says `ran them`;
//! - `plan`, `plan text`: it makes a plan, a list of five steps or a
//!   Markdown one, tells the context and cost so far, and says `planned`;
//! - `job`: it starts background work, `sleep 600` in a terminal
//!   (`job-1`) that the client can stop (`terminal/cancel`), and says
//!   `stopped job-1` once it is stopped;
//! - `task`: it starts a child session in the background (`child-1`,
//!   titled `look around`) that the client can stop (`session/cancel` on
//!   the child), and says `stopped child-1` once it is stopped.
//!
//! With `--shown <path>`, its history ends with a turn that made the calls
//! the file has, as `ui` makes them. With `--request-log <path>`, it appends the requests it receives to the
//! file, one JSON message per line. With `--lists-unless <path>`, it
//! refuses to list its sessions while there is a file at the path. With
//! `--slow-resume <ms>`, it waits that long before answering
//! `session/resume`.
//!
//! Its sessions have a model, of two groups (`Alpha`: `alpha-1`, `alpha-2`,
//! `refused`; `Beta`: `beta-1`), an effort (`low`, `high`) and an approval
//! mode (`ask`, `read-only`), which the client can set; one set to `never`
//! is never answered, and one set to `refused` is refused. A new one offers
//! the commands
//! `review`, `plan` and `explain`
//! (ACP's available commands, in its answer); a prompt that asks for one
//! is answered as any other.

use std::io::{BufRead, Write};

use agent_client_protocol_schema::v2;
use serde_json::{Value, json};

fn send(message: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}");
    let _ = out.flush();
}

fn value(of: impl serde::Serialize) -> Value {
    serde_json::to_value(of).expect("ACP's types serialize")
}

fn respond(id: &Value, result: Value) {
    send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
}

fn update(session: &v2::SessionId, update: v2::SessionUpdate) {
    let notification = v2::UpdateSessionNotification::new(session.clone(), update);
    send(&json!({ "jsonrpc": "2.0", "method": "session/update", "params": value(notification) }));
}

/// The terminal `job` starts.
const JOB: &str = "job-1";
const CHILD: &str = "child-1";

/// The session idle, its background `job-1` while `running`.
fn job_idle(session: &v2::SessionId, running: bool) {
    let background = match running {
        true => vec![v2::BackgroundWork::Terminal(v2::BackgroundTerminal::new(
            JOB,
        ))],
        false => Vec::new(),
    };
    background_idle(session, background);
}

/// The session idle, `child-1` running beside it when `running`.
fn child_idle(session: &v2::SessionId, running: bool) {
    let background = match running {
        true => vec![v2::BackgroundWork::Subagent(v2::BackgroundSubagent::new(
            CHILD,
        ))],
        false => Vec::new(),
    };
    background_idle(session, background);
}

fn background_idle(session: &v2::SessionId, background: Vec<v2::BackgroundWork>) {
    let idle = v2::IdleStateUpdate::new().background(background);
    update(
        session,
        v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle)),
    );
}

fn fresh() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn user(session: &v2::SessionId, text: &str) {
    let message =
        v2::UserMessage::new(fresh()).content(vec![v2::ContentBlock::from(text.to_string())]);
    update(session, v2::SessionUpdate::UserMessage(message));
}

fn agent(session: &v2::SessionId, text: &str) {
    let message =
        v2::AgentMessage::new(fresh()).content(vec![v2::ContentBlock::from(text.to_string())]);
    update(session, v2::SessionUpdate::AgentMessage(message));
}

fn running(session: &v2::SessionId) {
    update(
        session,
        v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(v2::RunningStateUpdate::new())),
    );
}

fn idle(session: &v2::SessionId) {
    ended(session, v2::StopReason::EndTurn);
}

/// The turn under way at `session` ends, for `reason`.
fn ended(session: &v2::SessionId, reason: v2::StopReason) {
    let idle = v2::IdleStateUpdate::new().stop_reason(reason);
    update(
        session,
        v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle)),
    );
}

/// A whole turn: what was asked, and its answer.
fn turn(session: &v2::SessionId, asked: &str, answer: &str) {
    user(session, asked);
    running(session);
    agent(session, answer);
    idle(session);
}

fn history(session: &v2::SessionId) {
    let turns: usize = argument("--history")
        .or_else(|| std::env::var("HORIZON_SCRIPTED_HISTORY").ok())
        .and_then(|turns| turns.parse().ok())
        .unwrap_or(0);
    for at in 1..=turns {
        turn(session, &format!("question {at}"), &format!("answer {at}"));
    }
    if let Some(path) = argument("--shown") {
        surfaces(session, "show it", &path);
    }
}

/// A turn that makes the calls of the server `ui` the file at `path` has.
fn surfaces(session: &v2::SessionId, asked: &str, path: &str) {
    let calls = std::fs::read(path).expect("the calls");
    let calls: Vec<Value> = serde_json::from_slice(&calls).expect("a JSON array");
    user(session, asked);
    running(session);
    for call in calls {
        let tool = call["tool"].as_str().expect("a tool");
        let (id, name) = (fresh(), format!("mcp__ui__{tool}"));
        let started = v2::ToolCallUpdate::new(id.clone())
            .name(name.clone())
            .title(name)
            .raw_input(call["arguments"].clone())
            .status(v2::ToolCallStatus::InProgress);
        update(session, v2::SessionUpdate::ToolCallUpdate(started));
        let done = v2::ToolCallUpdate::new(id).status(v2::ToolCallStatus::Completed);
        update(session, v2::SessionUpdate::ToolCallUpdate(done));
    }
    agent(session, "shown");
    idle(session);
}

/// The commands a session offers.
fn commands() -> Vec<v2::AvailableCommand> {
    [
        ("review", "Review the changes"),
        ("plan", "Plan the work"),
        ("explain", "Explain the code"),
    ]
    .into_iter()
    .map(|(name, description)| v2::AvailableCommand::Command(v2::Command::new(name, description)))
    .collect()
}

/// The session's config options, at the values set: the model's and the
/// effort's.
fn options(model: &str, effort: &str, mode: &str) -> Vec<v2::SessionConfigOption> {
    let group = |id: &str, name: &str, entries: &[&str]| {
        v2::SessionConfigSelectGroup::new(
            id,
            name,
            (entries.iter())
                .map(|value| v2::SessionConfigSelectOption::new(*value, *value))
                .collect::<Vec<_>>(),
        )
    };
    let models = vec![
        group("alpha", "Alpha", &["alpha-1", "alpha-2", "refused"]),
        group("beta", "Beta", &["beta-1"]),
    ];
    let modes = ["ask", "read-only"]
        .map(|mode| v2::SessionConfigSelectOption::new(mode, mode))
        .to_vec();
    let efforts = ["low", "high"]
        .map(|level| v2::SessionConfigSelectOption::new(level, level))
        .to_vec();
    vec![
        v2::SessionConfigOption::select("model", "Model", model.to_string(), models)
            .category(v2::SessionConfigOptionCategory::Model),
        v2::SessionConfigOption::select("effort", "Effort", effort.to_string(), efforts)
            .category(v2::SessionConfigOptionCategory::ThoughtLevel),
        // The mode a session that changes nothing is put in.
        v2::SessionConfigOption::select("mode", "Approval", mode.to_string(), modes),
    ]
}

/// A turn waiting for its permission's answer: the prompt's request id.
struct Asking {
    session: v2::SessionId,
    prompt: Value,
    permission: u64,
    /// The request was withdrawn as soon as it was sent.
    withdrawn: bool,
    /// The answer is told by the option chosen.
    told: bool,
}

/// The value of the argument `flag`, if it is given.
fn argument(flag: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == flag {
            return args.next();
        }
    }
    None
}

fn main() {
    let many = std::env::args().any(|arg| arg == "--many");
    let mut session = v2::SessionId::new(
        (argument("--session"))
            .or_else(|| std::env::var("HORIZON_SCRIPTED_SESSION").ok())
            .unwrap_or_else(fresh),
    );
    let says = argument("--name").map_or_else(String::new, |name| format!("{name}: "));
    let mut request_log = argument("--request-log").map(|path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open request log")
    });
    let title = argument("--title");
    let slow_resume: u64 = argument("--slow-resume")
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(0);
    // (Where its session works before it is started here: `--cwd`.)
    let mut cwd = argument("--cwd").unwrap_or_else(|| String::from("/"));
    let mut asking: Option<Asking> = None;
    let mut next_request = 1000u64;
    let mut next_tool = 0u64;
    let (mut model, mut effort) = ("alpha-1".to_string(), "high".to_string());
    let mut mode = "ask".to_string();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // The client's answer to a permission request.
            let Some(waiting) = asking.take_if(|asking| id.as_u64() == Some(asking.permission))
            else {
                continue;
            };
            let selected = message
                .pointer("/result/outcome/optionId")
                .and_then(Value::as_str);
            let outcome = message
                .pointer("/result/outcome/outcome")
                .and_then(Value::as_str);
            let chose = format!("chose {}", selected.unwrap_or("nothing"));
            agent(
                &waiting.session,
                match (waiting.withdrawn, selected, outcome) {
                    _ if waiting.told => &chose,
                    (true, _, Some("cancelled")) => "withdrawn, answered cancelled",
                    (true, _, _) => "withdrawn, answered otherwise",
                    (false, Some("allow"), _) => "approved",
                    _ => "denied",
                },
            );
            idle(&waiting.session);
            respond(&waiting.prompt, value(v2::PromptResponse::new(fresh())));
            continue;
        };
        if let Some(log) = &mut request_log
            && !id.is_null()
        {
            writeln!(log, "{line}").expect("write request log");
        }
        // (With several sessions, what is asked is asked of the one
        // named.)
        if let Some(named) = params.get("sessionId").and_then(Value::as_str)
            && many
            && named != CHILD
        {
            session = v2::SessionId::new(named.to_string());
        }
        match method {
            "initialize" => {
                // What Horizon's agent takes: stdio MCP servers, and
                // instructions appended to its own.
                let mut takes = v2::SessionCapabilities::new()
                    .mcp(v2::McpCapabilities::new().stdio(v2::McpStdioCapabilities::new()))
                    .system_prompt(v2::SessionSystemPromptCapabilities::new())
                    .options(v2::SessionOptionsCapabilities::new());
                // (Images in a prompt when started with `--images`, and
                // files embedded in one with `--embedded`.)
                let given = |flag: &str| std::env::args().any(|arg| arg == flag);
                if given("--images") || given("--embedded") {
                    let mut prompt = v2::PromptCapabilities::new();
                    if given("--images") {
                        prompt = prompt.image(v2::PromptImageCapabilities::new());
                    }
                    if given("--embedded") {
                        prompt =
                            prompt.embedded_context(v2::PromptEmbeddedContextCapabilities::new());
                    }
                    takes = takes.prompt(prompt);
                }
                let capabilities = v2::AgentCapabilities::new().session(takes);
                let answer = v2::InitializeResponse::new(
                    agent_client_protocol_schema::ProtocolVersion::V2,
                    v2::Implementation::new("horizon-scripted-agent", "0"),
                )
                .capabilities(capabilities);
                respond(&id, value(answer));
            }
            // What a session would start with, with none made.
            "session/options" => {
                let answer = v2::SessionOptionsResponse::new()
                    .config_options(options(&model, &effort, &mode))
                    .available_commands(commands());
                respond(&id, value(answer));
            }
            "session/new" => {
                if many {
                    session = v2::SessionId::new(fresh());
                }
                if let Some(given) = params.get("cwd").and_then(Value::as_str) {
                    cwd = given.to_string();
                }
                // It starts with the options the client gives.
                let given = params.get("configOptions").and_then(Value::as_array);
                for option in given.into_iter().flatten() {
                    let set = (option.get("value").and_then(Value::as_str)).unwrap_or_default();
                    match option.get("configId").and_then(Value::as_str) {
                        Some("model") => model = set.to_string(),
                        Some("effort") => effort = set.to_string(),
                        Some("mode") => mode = set.to_string(),
                        _ => {}
                    }
                }
                let answer = v2::NewSessionResponse::new(session.clone())
                    .config_options(options(&model, &effort, &mode))
                    .available_commands(commands());
                respond(&id, value(answer));
                history(&session);
            }
            "session/list"
                if argument("--lists-unless")
                    .is_some_and(|path| std::path::Path::new(&path).exists()) =>
            {
                let error = json!({ "code": -32000, "message": "no list now" });
                send(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
            }
            "session/list" => {
                let info = v2::SessionInfo::new(session.clone(), std::path::PathBuf::from(&cwd))
                    .title(title.clone());
                // (A directory named lists the sessions that work in it.)
                let within = params.get("cwd").and_then(Value::as_str);
                let listed = match within.is_none_or(|within| within == cwd) {
                    true => vec![info],
                    false => Vec::new(),
                };
                respond(&id, value(v2::ListSessionsResponse::new(listed)));
            }
            "session/resume" => {
                if slow_resume > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(slow_resume));
                }
                history(&session);
                let options = v2::ConfigOptionUpdate::new(options(&model, &effort, &mode));
                update(&session, v2::SessionUpdate::ConfigOptionUpdate(options));
                respond(&id, json!({}));
            }
            "session/set_config_option" => {
                let set = (params.get("value"))
                    .and_then(|set| set.as_str().or_else(|| set.get("value")?.as_str()))
                    .unwrap_or_default();
                if set == "never" {
                    continue;
                }
                if set == "refused" {
                    let error = json!({ "code": -32602, "message": "refused" });
                    send(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                    continue;
                }
                match params.get("configId").and_then(Value::as_str) {
                    Some("model") => model = set.to_string(),
                    Some("effort") => effort = set.to_string(),
                    Some("mode") => mode = set.to_string(),
                    // An option it does not have is refused.
                    other => {
                        let message = format!("no config option {}", other.unwrap_or("named"));
                        let error = json!({ "code": -32602, "message": message });
                        send(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                        continue;
                    }
                }
                let options = options(&model, &effort, &mode);
                let update_of = v2::ConfigOptionUpdate::new(options.clone());
                update(&session, v2::SessionUpdate::ConfigOptionUpdate(update_of));
                respond(&id, json!({ "configOptions": value(options) }));
            }
            "session/prompt" => {
                // The prompt's text, and the blocks it came in.
                let blocks: Vec<v2::ContentBlock> = (params.get("prompt").cloned())
                    .and_then(|blocks| serde_json::from_value(blocks).ok())
                    .unwrap_or_default();
                let text: String = (blocks.iter())
                    .filter_map(|block| match block {
                        v2::ContentBlock::Text(text) => Some(text.text.as_str()),
                        _ => None,
                    })
                    .collect();
                if text == "exit" {
                    break;
                }
                if text.lines().any(|line| line == "refuse") {
                    let error = json!({ "code": -32000, "message": "not now" });
                    send(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                    continue;
                }
                if text == "run" {
                    user(&session, &text);
                    running(&session);
                    let subject = v2::RequestPermissionSubject::Command(
                        v2::CommandPermissionSubject::new("npm test", "/work"),
                    );
                    let option = |id: &str, name: &str, kind| {
                        v2::PermissionOption::new(id.to_string(), name.to_string(), kind)
                    };
                    let mut request = v2::RequestPermissionRequest::new(
                        session.clone(),
                        "Run a command",
                        vec![
                            option("once", "Allow once", v2::PermissionOptionKind::AllowOnce),
                            option(
                                "always",
                                "Always allow npm test",
                                v2::PermissionOptionKind::AllowAlways,
                            ),
                            option("reject", "Reject", v2::PermissionOptionKind::RejectOnce),
                        ],
                    );
                    request.subject = Some(subject);
                    send(&json!({
                        "jsonrpc": "2.0", "id": next_request,
                        "method": "session/request_permission", "params": value(request),
                    }));
                    asking = Some(Asking {
                        session: session.clone(),
                        prompt: id,
                        permission: next_request,
                        withdrawn: false,
                        told: true,
                    });
                    next_request += 1;
                    continue;
                }
                let asks = text == "ask" || text.lines().any(|line| line == "ask");
                if asks || text == "withdraw" {
                    user(&session, &text);
                    running(&session);
                    let call = v2::ToolCallUpdate::new(format!("call-{next_request}"))
                        .title("Write a file".to_string());
                    update(&session, v2::SessionUpdate::ToolCallUpdate(call.clone()));
                    let subject = v2::RequestPermissionSubject::ToolCall(Box::new(
                        v2::ToolCallPermissionSubject::new(call),
                    ));
                    let mut request = v2::RequestPermissionRequest::new(
                        session.clone(),
                        "Write a file",
                        vec![
                            v2::PermissionOption::new(
                                "allow",
                                "Allow",
                                v2::PermissionOptionKind::AllowOnce,
                            ),
                            v2::PermissionOption::new(
                                "reject",
                                "Reject",
                                v2::PermissionOptionKind::RejectOnce,
                            ),
                        ],
                    );
                    request.subject = Some(subject);
                    send(&json!({
                        "jsonrpc": "2.0", "id": next_request,
                        "method": "session/request_permission", "params": value(request),
                    }));
                    let withdrawn = text == "withdraw";
                    if withdrawn {
                        send(&json!({
                            "jsonrpc": "2.0", "method": "$/cancel_request",
                            "params": { "requestId": next_request },
                        }));
                    }
                    asking = Some(Asking {
                        session: session.clone(),
                        prompt: id,
                        permission: next_request,
                        withdrawn,
                        told: false,
                    });
                    next_request += 1;
                    continue;
                }
                let fails = (text.lines()).find_map(|line| line.strip_prefix("fail "));
                if let Some(error) = fails {
                    user(&session, &text);
                    running(&session);
                    let error = v2::Error::new(-32000, error);
                    let stop = v2::ErrorStopReason::new().error(error);
                    ended(&session, v2::StopReason::Error(stop));
                } else if let Some(ms) =
                    (text.strip_prefix("think ")).and_then(|ms| ms.parse::<u64>().ok())
                {
                    user(&session, &text);
                    running(&session);
                    let thought = v2::ContentChunk::new(
                        v2::ContentBlock::from("pondering".to_string()),
                        fresh(),
                    );
                    update(&session, v2::SessionUpdate::AgentThoughtChunk(thought));
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    agent(&session, "thought it over");
                    idle(&session);
                } else if let Some(path) = text.strip_prefix("hold ") {
                    user(&session, &text);
                    running(&session);
                    agent(&session, "holding");
                    let held = session.clone();
                    let answer = id.clone();
                    let path = path.to_string();
                    std::thread::spawn(move || {
                        while !std::path::Path::new(&path).exists() {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        agent(&held, "let go");
                        idle(&held);
                        respond(&answer, value(v2::PromptResponse::new(fresh())));
                    });
                    continue;
                } else if let Some(count) = text
                    .strip_prefix("stream ")
                    .and_then(|count| count.parse::<usize>().ok())
                {
                    user(&session, &text);
                    running(&session);
                    for part in 1..=count {
                        agent(&session, &format!("part {part}"));
                        std::thread::sleep(std::time::Duration::from_millis(30));
                    }
                    idle(&session);
                } else if let Some(count) = text
                    .strip_prefix("tools ")
                    .and_then(|count| count.parse::<usize>().ok())
                {
                    user(&session, &text);
                    running(&session);
                    for call in 1..=count {
                        let thought = v2::ContentChunk::new(
                            v2::ContentBlock::from(format!("weighing step {call}")),
                            fresh(),
                        );
                        update(&session, v2::SessionUpdate::AgentThoughtChunk(thought));
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        let id = format!("tool-{call}");
                        let started = v2::ToolCallUpdate::new(id.clone())
                            .title(format!("Read file {call}"))
                            .status(v2::ToolCallStatus::InProgress);
                        update(&session, v2::SessionUpdate::ToolCallUpdate(started));
                        std::thread::sleep(std::time::Duration::from_millis(40));
                        let done =
                            v2::ToolCallUpdate::new(id).status(v2::ToolCallStatus::Completed);
                        update(&session, v2::SessionUpdate::ToolCallUpdate(done));
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    agent(&session, &format!("read {count} files"));
                    idle(&session);
                } else if let Some(path) = text.strip_prefix("picture ") {
                    // An image a tool produced, and one the agent says.
                    use base64::Engine;
                    let held = base64::engine::general_purpose::STANDARD
                        .encode(std::fs::read(path).expect("the picture"));
                    let image = || {
                        v2::ContentBlock::Image(v2::ImageContent::new(held.clone(), "image/png"))
                    };
                    user(&session, "take a screenshot of the pane");
                    running(&session);
                    let read = v2::ToolCallUpdate::new("picture-read")
                        .title("Read src/workspace/mod.rs")
                        .kind(v2::ToolKind::Read)
                        .status(v2::ToolCallStatus::Completed);
                    update(&session, v2::SessionUpdate::ToolCallUpdate(read));
                    let call = v2::ToolCallUpdate::new("picture-tool")
                        .title("Take a screenshot")
                        .kind(v2::ToolKind::Other)
                        .content(vec![
                            v2::ToolCallContent::Content(Box::new(v2::Content::new(
                                v2::ContentBlock::from("Saved to /tmp/shot.png"),
                            ))),
                            v2::ToolCallContent::Content(Box::new(v2::Content::new(image()))),
                        ])
                        .status(v2::ToolCallStatus::Completed);
                    update(&session, v2::SessionUpdate::ToolCallUpdate(call));
                    let message = v2::AgentMessage::new(fresh()).content(vec![
                        v2::ContentBlock::from("Here is the pane as it is drawn now.".to_string()),
                        image(),
                    ]);
                    update(&session, v2::SessionUpdate::AgentMessage(message));
                    agent(
                        &session,
                        "The tab bar is on the left, and the pane fills the rest.",
                    );
                    idle(&session);
                } else if text.starts_with("links ") {
                    user(&session, &text);
                    running(&session);
                    let call = v2::ToolCallUpdate::new(format!("links-tool-{next_tool}"))
                        .title("Print URLs")
                        .kind(v2::ToolKind::Execute)
                        .content(vec![v2::ToolCallContent::Content(Box::new(
                            v2::Content::new(v2::ContentBlock::from(
                                "Printed (https://example.test/output).",
                            )),
                        ))])
                        .status(v2::ToolCallStatus::Completed);
                    update(&session, v2::SessionUpdate::ToolCallUpdate(call));
                    next_tool += 1;
                    agent(
                        &session,
                        "[https://example.test/label](https://example.test/target) and \
                         (https://example.test/reply?a=1&amp;b=2).\n\n\
                         https://example.test/_draft_/report and \
                         https://example.test/O'Reilly.\n\n\
                         `http://example.test/inline`\n\n\
                         ```text\nHTTPS://example.test/code\n```\n\n\
                         [Local file](file:///tmp/document) and [https://example.test/inert](mailto:test@example.test).",
                    );
                    idle(&session);
                } else if text == "plan" || text == "plan text" {
                    // A plan, as a list or as Markdown, and the context and
                    // cost so far.
                    user(&session, &text);
                    running(&session);
                    let plan = match text.as_str() {
                        "plan" => json!({
                            "type": "items", "planId": "plan",
                            "entries": [
                                { "content": "Read the terminal's frame code", "priority": "high", "status": "completed" },
                                { "content": "Find what decides the rows painted again", "priority": "high", "status": "completed" },
                                { "content": "Keep the rows the cursor did not touch", "priority": "medium", "status": "in_progress" },
                                { "content": "Paint again only the rows it left and entered", "priority": "medium", "status": "pending" },
                                { "content": "Measure a full screen's frame", "priority": "low", "status": "pending" },
                            ],
                        }),
                        _ => json!({
                            "type": "markdown", "planId": "plan-mode",
                            "content": "# Paint only the rows that changed\n\n1. Keep each row's last frame.\n2. Compare the rows the cursor left and entered.\n3. Paint those again, and leave the scrollback where it is.\n",
                        }),
                    };
                    let plan = json!({ "sessionUpdate": "plan_update", "plan": plan });
                    update(
                        &session,
                        serde_json::from_value(plan).expect("a plan reads"),
                    );
                    let usage = json!({
                        "sessionUpdate": "usage_update", "used": 84_250, "size": 200_000,
                        "cost": { "amount": 0.42, "currency": "USD" },
                    });
                    update(
                        &session,
                        serde_json::from_value(usage).expect("usage reads"),
                    );
                    agent(&session, "planned");
                    idle(&session);
                } else if let Some(path) = text.strip_prefix("ui ") {
                    surfaces(&session, &text, path);
                } else if text == "judged" {
                    user(&session, &text);
                    running(&session);
                    let call = |id: &str, title: &str, kind, status, says: &str| {
                        let call = v2::ToolCallUpdate::new(id.to_string())
                            .title(title.to_string())
                            .kind(kind)
                            .content(vec![v2::ContentBlock::from(says.to_string()).into()])
                            .status(status);
                        update(&session, v2::SessionUpdate::ToolCallUpdate(call));
                    };
                    let (run, think) = (v2::ToolKind::Execute, v2::ToolKind::Think);
                    let done = v2::ToolCallStatus::Completed;
                    let failed = v2::ToolCallStatus::Failed;
                    agent(&session, "I will check, then push.");
                    let answered = "harmful 0.05, unrequested 0.10 (clef; 240 ms)";
                    call("a", "Run npm test", run.clone(), done.clone(), "ok");
                    call("b", "Run git push", run.clone(), done.clone(), "ok");
                    let allowed = "Judge allowed: Run npm test";
                    call("ja", allowed, think.clone(), done.clone(), answered);
                    let allowed = "Judge allowed: Run git push";
                    call("jb", allowed, think.clone(), done.clone(), answered);
                    agent(&session, "Both went well.");
                    let warning = v2::Notice::new(v2::NoticeSeverity::Warning, "A tool is gone");
                    update(&session, v2::SessionUpdate::Notice(warning));
                    call("c", "Run make", run, done, "ok");
                    let undecided = "Judge could not decide: Run make";
                    call("jc", undecided, think, failed, "timed out (clef; 60.0 s)");
                    agent(&session, "ran them");
                    idle(&session);
                } else if text == "job" {
                    user(&session, &text);
                    running(&session);
                    let terminal = v2::TerminalUpdate::new(JOB)
                        .command("sleep 600".to_string())
                        .capabilities(
                            v2::TerminalCapabilities::new()
                                .cancel(v2::TerminalCancelCapabilities::new()),
                        );
                    update(&session, v2::SessionUpdate::TerminalUpdate(terminal));
                    agent(&session, "started job-1");
                    job_idle(&session, true);
                } else if text == "task" {
                    user(&session, &text);
                    running(&session);
                    let child = v2::SubagentUpdate::new(CHILD)
                        .title("look around".to_string())
                        .state(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
                        .capabilities(
                            v2::SubagentSessionCapabilities::new()
                                .cancel(v2::SessionCancelCapabilities::new()),
                        );
                    update(&session, v2::SessionUpdate::SubagentUpdate(child));
                    agent(&session, "started child-1");
                    child_idle(&session, true);
                } else {
                    // The prompt comes back as it was sent, and the answer
                    // names what it carried besides its text.
                    let carried: String = (blocks.iter())
                        .filter_map(|block| match block {
                            v2::ContentBlock::ResourceLink(link) => {
                                Some(format!(" (with the link {})", link.uri))
                            }
                            v2::ContentBlock::Image(image) => {
                                Some(format!(" (with an image, {})", image.mime_type.0))
                            }
                            v2::ContentBlock::Resource(resource) => match &resource.resource {
                                v2::EmbeddedResourceResource::TextResourceContents(file) => {
                                    Some(format!(" (with the file {}: {})", file.uri, file.text))
                                }
                                _ => None,
                            },
                            _ => None,
                        })
                        .collect();
                    let message = v2::UserMessage::new(fresh()).content(blocks);
                    update(&session, v2::SessionUpdate::UserMessage(message));
                    running(&session);
                    agent(&session, &format!("{says}answer to: {text}{carried}"));
                    idle(&session);
                }
                respond(&id, value(v2::PromptResponse::new(fresh())));
            }
            "terminal/cancel" => {
                let ended = v2::TerminalUpdate::new(JOB)
                    .exit_status(v2::TerminalExitStatus::new().signal("SIGTERM".to_string()))
                    .capabilities(None);
                update(&session, v2::SessionUpdate::TerminalUpdate(ended));
                job_idle(&session, false);
                agent(&session, "stopped job-1");
                respond(&id, json!({}));
            }
            "session/cancel" if message["params"]["sessionId"] == json!(CHILD) => {
                let ended = v2::SubagentUpdate::new(CHILD)
                    .state(v2::StateUpdate::Idle(v2::IdleStateUpdate::new()))
                    .capabilities(None);
                update(&session, v2::SessionUpdate::SubagentUpdate(ended));
                child_idle(&session, false);
                agent(&session, "stopped child-1");
            }
            "session/cancel" => {}
            "session/close" => respond(&id, json!({})),
            _ if !id.is_null() => send(&json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("no `{method}` here") },
            })),
            _ => {}
        }
    }
}
