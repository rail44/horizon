//! `horizon-agent-probe`: runs the agent in a `horizon-agent-acp` of its
//! own and prints what it does, so a change to the agent can be seen
//! without restarting the running Horizon and without a window.
//!
//! The agent is the `horizon-agent-acp` beside this binary (the same build),
//! started as this process's child with its session logs and projection
//! under a data home of its own; it reads the user's `config.toml` like any
//! other. One session is started in `--dir`, each prompt is sent once the
//! previous turn ends, and every message, tool call and approval of the
//! session is printed as one JSON line. The session is ended and the child
//! stopped at the end: a session that entered a worktree leaves the
//! worktree behind only when it holds changes, as a terminated session does.
//!
//! ```text
//! horizon-agent-probe [--dir DIR] [--home DIR] [--approve | --deny REASON]
//!                     [--timeout SECS] PROMPT...
//! ```
//!
//! An approval is answered by the probe: denied by default, with a reason
//! the model reads, or approved with `--approve` -- which runs what the
//! agent asked for on this machine. `--home` keeps the agent's files (its
//! session logs are in `<home>/data/horizon/sessions`, its diagnostics in
//! `<home>/agent.log`) where given, otherwise in a fresh directory under the
//! temp directory, printed first.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use agent_client_protocol_schema::v2;
use horizon_session_model::agent_model::{
    AgentEvent, AgentFrameItem, AgentModel, Permission, PermissionDecision, ToolCall,
};
use serde_json::{Value, json};

mod acp;

const USAGE: &str = "usage: horizon-agent-probe [--dir DIR] [--home DIR] \
                     [--approve | --deny REASON] [--timeout SECS] PROMPT...";

/// How the probe answers an approval.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Approve,
    Deny(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    dir: PathBuf,
    home: Option<PathBuf>,
    answer: Answer,
    timeout: Duration,
    prompts: Vec<String>,
}

fn parse(args: impl IntoIterator<Item = String>, cwd: PathBuf) -> Result<Args, String> {
    let mut parsed = Args {
        dir: cwd,
        home: None,
        answer: Answer::Deny("The probe running this session denies every approval.".into()),
        timeout: Duration::from_secs(600),
        prompts: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--dir" => parsed.dir = PathBuf::from(value("--dir")?),
            "--home" => parsed.home = Some(PathBuf::from(value("--home")?)),
            "--approve" => parsed.answer = Answer::Approve,
            "--deny" => parsed.answer = Answer::Deny(value("--deny")?),
            "--timeout" => {
                let secs = value("--timeout")?;
                parsed.timeout = Duration::from_secs(
                    secs.parse()
                        .map_err(|_| format!("--timeout takes seconds, not {secs:?}"))?,
                );
            }
            "-h" | "--help" => return Err(USAGE.into()),
            flag if flag.starts_with("--") => return Err(format!("unknown flag {flag}")),
            prompt => parsed.prompts.push(prompt.to_string()),
        }
    }
    if parsed.prompts.is_empty() {
        return Err(USAGE.into());
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let args = match parse(std::env::args().skip(1), cwd) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            print(json!({ "failed": message }));
            ExitCode::FAILURE
        }
    }
}

fn print(line: Value) {
    println!("{line}");
}

fn run(args: Args) -> Result<(), String> {
    let home = match &args.home {
        Some(home) => home.clone(),
        None => std::env::temp_dir()
            .join("horizon-agent-probe")
            .join(uuid::Uuid::new_v4().to_string()),
    };
    let data = home.join("data");
    std::fs::create_dir_all(&data).map_err(|error| format!("{}: {error}", data.display()))?;
    let dir = args
        .dir
        .canonicalize()
        .map_err(|error| format!("{}: {error}", args.dir.display()))?;
    // The agent this starts inherits this process's environment: its
    // session logs and projection go under `data`, not the user's own.
    // SAFETY: set before any thread of this process exists.
    unsafe { std::env::set_var("XDG_DATA_HOME", &data) };
    let control = home.join("control.sock");
    print(json!({
        "home": home,
        "dir": dir,
        "sessions": data.join("horizon/sessions"),
    }));

    let program = horizon_wire::spawn::resolve_daemon_binary("horizon-agent-acp");
    let mut agent = acp::Agent::start(&program, &control, &home.join("agent.log"))?;
    let outcome = drive(&mut agent, &dir, &args);
    agent.stop();
    // The agent tidies an ended session after saying it ended: wait for
    // the session's checkpoint refs, the last thing it removes, to be gone.
    if let Ok(Some(session)) = &outcome {
        let deadline = Instant::now() + Duration::from_secs(15);
        while checkpoints_remain(&dir, session) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    outcome.map(drop)
}

fn to_value(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// Runs the session; its id once it was named.
fn drive(agent: &mut acp::Agent, dir: &Path, args: &Args) -> Result<Option<String>, String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let initialize = v2::InitializeRequest::new(
        agent_client_protocol_schema::ProtocolVersion::V2,
        v2::Implementation::new("horizon-agent-probe", env!("CARGO_PKG_VERSION")),
    );
    agent.request("initialize", to_value(initialize), deadline)?;
    let opened = agent.request(
        "session/new",
        to_value(v2::NewSessionRequest::new(dir)),
        deadline,
    )?;
    let opened: v2::NewSessionResponse =
        serde_json::from_value(opened).map_err(|error| format!("`session/new`: {error}"))?;
    let session = opened.session_id.clone();
    let mut model = AgentModel::default();
    let mut printed = 0;

    for prompt in &args.prompts {
        print(json!({ "prompt": prompt }));
        let request = v2::PromptRequest::new(session.clone(), vec![prompt.clone().into()]);
        let asked = agent.ask("session/prompt", to_value(request))?;
        let deadline = Instant::now() + args.timeout;
        loop {
            let message = agent.next(deadline)?;
            if acp::answer_to(&message) == Some(asked) {
                acp::result_of(message, "session/prompt")?;
            } else {
                heard(agent, &mut model, &session, &args.answer, message)?;
            }
            let ended = model.frame.items[printed.min(model.frame.items.len())..]
                .iter()
                .any(|item| matches!(item, AgentFrameItem::TurnEnded { .. }));
            if ended {
                for item in &model.frame.items[printed..] {
                    if let Some(line) = describe(item) {
                        print(line);
                    }
                }
                printed = model.frame.items.len();
                break;
            }
        }
    }
    // Ending the session is what removes its worktree (when clean) and its
    // checkpoint refs from the repository.
    let close = v2::CloseSessionRequest::new(session.clone());
    let deadline = Instant::now() + Duration::from_secs(30);
    match agent.request("session/close", to_value(close), deadline) {
        Ok(_) => print(json!({ "closed": "Session closed" })),
        Err(why) => print(json!({ "close_failed": why })),
    }
    Ok(Some(session.to_string()))
}

/// Takes in what the agent sent that is not an answer: an update is
/// folded, an approval answered.
fn heard(
    agent: &mut acp::Agent,
    model: &mut AgentModel,
    session: &v2::SessionId,
    answer: &Answer,
    message: Value,
) -> Result<(), String> {
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match message.get("method").and_then(Value::as_str) {
        Some("session/update") => {
            if let Ok(notification) =
                serde_json::from_value::<v2::UpdateSessionNotification>(params)
            {
                model.apply(AgentEvent::Update(Box::new(notification.update)));
            }
        }
        Some("session/request_permission") => {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            let request: v2::RequestPermissionRequest = serde_json::from_value(params)
                .map_err(|error| format!("a permission request: {error}"))?;
            let Some(permission) = Permission::from_request(&request, session) else {
                return agent.respond(id, to_value(cancelled()));
            };
            let (response, decision) = answered(&permission, answer, &request.options);
            agent.respond(id, to_value(response))?;
            let identity = permission.identity.clone();
            model.apply(AgentEvent::PermissionRequested(
                permission,
                Box::new(request),
            ));
            model.apply(AgentEvent::PermissionResolved { identity, decision });
            // A reason is the next message: the agent hears it after the
            // denial.
            if let Answer::Deny(reason) = answer {
                let prompt = v2::PromptRequest::new(session.clone(), vec![reason.clone().into()]);
                agent.ask("session/prompt", to_value(prompt))?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn cancelled() -> v2::RequestPermissionResponse {
    v2::RequestPermissionResponse::new(v2::RequestPermissionOutcome::Cancelled(
        v2::CancelledPermissionOutcome::new(),
    ))
}

/// The probe's answer to `permission`, as the option of `options` it
/// picks, and what that decides.
fn answered(
    permission: &Permission,
    answer: &Answer,
    options: &[v2::PermissionOption],
) -> (v2::RequestPermissionResponse, PermissionDecision) {
    use v2::PermissionOptionKind::{AllowAlways, AllowOnce, RejectAlways, RejectOnce};
    print(json!({
        "approval": permission.reason,
        "call": permission.identity.occurrence_id,
        "answer": match answer {
            Answer::Approve => "approve".to_string(),
            Answer::Deny(reason) => format!("deny: {reason}"),
        },
    }));
    let (kinds, decision) = match answer {
        Answer::Approve => ([AllowOnce, AllowAlways], PermissionDecision::Approved),
        Answer::Deny(_) => ([RejectOnce, RejectAlways], PermissionDecision::Denied),
    };
    let option = (kinds.iter())
        .find_map(|kind| options.iter().find(|option| option.kind == *kind))
        .map(|option| option.option_id.clone());
    match option {
        Some(option) => (
            v2::RequestPermissionResponse::new(v2::RequestPermissionOutcome::Selected(
                v2::SelectedPermissionOutcome::new(option),
            )),
            decision,
        ),
        None => (cancelled(), PermissionDecision::Cancelled),
    }
}

/// Whether `session`'s checkpoint refs are still in the repository `dir`
/// is in; `false` outside a repository.
fn checkpoints_remain(dir: &Path, session: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "for-each-ref",
            "--count=1",
            &format!("refs/horizon/checkpoints/{session}/"),
        ])
        .output()
        .is_ok_and(|output| output.status.success() && !output.stdout.is_empty())
}

/// One frame item as a JSON line; `None` for the ones not worth a line.
fn describe(item: &AgentFrameItem) -> Option<Value> {
    Some(match item {
        AgentFrameItem::Message(message) => json!({
            "message": format!("{:?}", message.role),
            "text": message.text,
        }),
        AgentFrameItem::ToolCall(call) => tool_call(call),
        AgentFrameItem::Error(error) => json!({ "error": error }),
        AgentFrameItem::Exited(why) => json!({ "exited": why }),
        AgentFrameItem::TurnEnded { reason, elapsed } => json!({
            "turn_ended": format!("{reason:?}"),
            "seconds": elapsed.as_secs_f64(),
        }),
        AgentFrameItem::Notice(notice) => json!({ "notice": notice.text }),
        AgentFrameItem::Thought(_)
        | AgentFrameItem::Permission(_)
        | AgentFrameItem::Compaction(_) => return None,
    })
}

fn tool_call(call: &ToolCall) -> Value {
    json!({
        "tool": call.tool_id,
        "call": call.occurrence_id,
        "input": call.input,
        "status": format!("{:?}", call.status),
        "auto_approved": call.output.as_ref().and_then(|output| output.get("auto_approved")),
        "policy_tier": call.output.as_ref().and_then(|output| output.get("policy_tier")),
        "output": call.output.as_ref().map(shorten),
    })
}

/// A tool's output, with long strings cut so one line stays readable; the
/// whole of it is in the event log.
fn shorten(output: &Value) -> Value {
    match output {
        Value::String(text) if text.chars().count() > 2000 => {
            let head: String = text.chars().take(2000).collect();
            Value::String(format!("{head}… ({} chars)", text.chars().count()))
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), shorten(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(shorten).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(
            list.iter().map(|arg| arg.to_string()),
            PathBuf::from("/work"),
        )
    }

    #[test]
    fn prompts_are_sent_in_order_and_approvals_are_denied_by_default() {
        let parsed = args(&["first", "second"]).unwrap();
        assert_eq!(parsed.prompts, ["first", "second"]);
        assert_eq!(parsed.dir, PathBuf::from("/work"));
        assert!(matches!(parsed.answer, Answer::Deny(_)));
    }

    #[test]
    fn flags_set_the_directory_home_answer_and_timeout() {
        let parsed = args(&[
            "--dir",
            "/repo",
            "--home",
            "/probe",
            "--approve",
            "--timeout",
            "30",
            "go",
        ])
        .unwrap();
        assert_eq!(parsed.dir, PathBuf::from("/repo"));
        assert_eq!(parsed.home, Some(PathBuf::from("/probe")));
        assert_eq!(parsed.answer, Answer::Approve);
        assert_eq!(parsed.timeout, Duration::from_secs(30));
        assert_eq!(
            args(&["--deny", "not here", "go"]).unwrap().answer,
            Answer::Deny("not here".into())
        );
    }

    #[test]
    fn no_prompt_or_an_unknown_flag_is_refused() {
        assert!(args(&[]).is_err());
        assert!(args(&["--what", "go"]).is_err());
        assert!(args(&["--timeout", "soon", "go"]).is_err());
    }

    #[test]
    fn long_output_is_cut_and_says_how_long_it_was() {
        let output = json!({ "output": "x".repeat(2500), "exit_code": 0 });
        let short = shorten(&output);
        let text = short["output"].as_str().unwrap();
        assert!(text.ends_with("(2500 chars)"), "{text}");
        assert_eq!(short["exit_code"], 0);
    }
}
