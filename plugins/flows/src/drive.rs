//! What carries a flow out (`docs/task-workflow-design.md`, "進め方"): it
//! does what the flow says is next, and keeps what came of it as the
//! flow's next record, until the flow stops or ends.
//!
//! - A step's prompt is asked of its session, one of the agent
//!   extension's (`horizon-ext:agent/sessions`), started with the
//!   session's role as its instructions the first time a step asks it.
//! - How a turn ended is told by a decision model: a System One `choice`
//!   among the step's outcomes, sent through the credentials extension
//!   (`horizon-ext:credentials/http`), which puts the key on it.
//!
//! It is started again from the flow's log when the flow is resumed: a
//! prompt already in its session is not sent twice, and a turn that ended
//! meanwhile is read from what the session has.

use std::rc::Rc;

use horizon_flow::{Do, Question, Record, Why};
use horizon_session_model::turn;
use horizon_ui::guest::bindings::horizon::ui::settings;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::flows::horizon_ext::agent::sessions::{self, Session, SessionStart};
use crate::flows::horizon_ext::credentials::http;
use crate::running::Running;

/// The extension's settings (`[extension.flows]`).
#[derive(Deserialize)]
struct Settings {
    decision: Option<Decision>,
}

/// The decision model that tells how a turn ended
/// (`[extension.flows.decision]`).
#[derive(Deserialize)]
pub struct Decision {
    /// Where it is asked: `v1/systemone` under this.
    host: String,
    model: String,
    /// How sure an answer is to be for the flow to go on by it.
    #[serde(default = "sure")]
    confidence: f64,
}

/// (As sure as `rad-agent` asks its turn's continuation to be; neither
/// is calibrated.)
fn sure() -> f64 {
    0.8
}

/// The decision model as the settings have it now.
pub fn decision() -> Result<Decision, String> {
    let (now, _) = settings::settings();
    let settings: Settings =
        serde_json::from_str(&now).map_err(|error| format!("[extension.flows]: {error}"))?;
    (settings.decision).ok_or_else(|| {
        "no decision model: [extension.flows.decision] has no `host` and `model`".to_string()
    })
}

/// Carries `running` out until it stops or ends.
pub async fn carry(running: Rc<Running>) {
    loop {
        let next = running.flow.borrow().next();
        let record = match next {
            Do::Note(record) => record,
            Do::Ask {
                session,
                marker,
                prompt,
            } => match ask(&running, &session, &marker, &prompt).await {
                Ok(said) => Record::Ended { said },
                Err(error) => failed(error),
            },
            Do::Decide(question) => match decide(&question).await {
                Ok((outcome, confidence, threshold)) => {
                    (running.flow.borrow()).decided(&outcome, confidence, threshold)
                }
                Err(error) => failed(error),
            },
            Do::Rest => return,
        };
        running.note(record);
        // The sessions of a flow that has ended end with it.
        if running.flow.borrow().finished() {
            end_sessions(&running).await;
            return;
        }
    }
}

fn failed(error: String) -> Record {
    Record::Stopped {
        why: Why::Failed { error },
    }
}

/// Ends the sessions the flow started: those it holds, and the others by
/// their ids.
pub async fn end_sessions(running: &Running) {
    let mut held = std::mem::take(&mut *running.sessions.borrow_mut());
    let started: Vec<(String, String)> = {
        let flow = running.flow.borrow();
        (flow.definition().sessions.keys())
            .filter_map(|name| Some((name.clone(), flow.session(name)?.to_string())))
            .collect()
    };
    for (name, id) in started {
        let session = match held.remove(&name) {
            Some(session) => session,
            None => match sessions::resume(id).await {
                Ok(session) => Rc::new(session),
                Err(error) => {
                    eprintln!("flows: the session `{name}` was not ended: {error}");
                    continue;
                }
            },
        };
        session.cancel();
        session.terminate().await;
    }
}

/// The flow's session `name`: the one started for it, else a new one,
/// with its role as its instructions.
async fn session_of(running: &Running, name: &str) -> Result<Session, String> {
    let started = running.flow.borrow().session(name).map(str::to_string);
    if let Some(id) = started {
        return sessions::resume(id).await;
    }
    let start = {
        let flow = running.flow.borrow();
        SessionStart {
            agent: None,
            directory: flow.directory().to_string(),
            instructions: Some(flow.definition().sessions[name].role.clone()),
            read_only_tools: false,
        }
    };
    let session = sessions::start(start).await?;
    running.note(Record::Session {
        name: name.to_string(),
        id: session.id(),
    });
    Ok(session)
}

/// Has the flow's session `name` take `prompt`, unless it has (`marker`
/// is in it), and gives what it said last once the turn after has ended.
async fn ask(running: &Running, name: &str, marker: &str, prompt: &str) -> Result<String, String> {
    let held = running.sessions.borrow().get(name).cloned();
    let session = match held {
        Some(session) => session,
        None => {
            let session = Rc::new(session_of(running, name).await?);
            (running.sessions.borrow_mut()).insert(name.to_string(), session.clone());
            session
        }
    };
    let (past, mut coming) = session.messages();
    let mut seen: Vec<Value> = (past.iter())
        .filter_map(|message| serde_json::from_str(message).ok())
        .collect();
    let mut turn = turn::after(&seen, marker);
    if !turn.asked {
        session.prompt(prompt);
    }
    loop {
        if let Some(said) = turn.said {
            return Ok(said);
        }
        let Some(message) = coming.next().await else {
            return Err(format!(
                "the session `{name}` was let go of before its turn ended"
            ));
        };
        let Ok(message) = serde_json::from_str::<Value>(&message) else {
            continue;
        };
        if ended(&message) {
            return Err(format!("the session `{name}` ended before its turn did"));
        }
        // (Only a turn's end can change what the turn is read as.)
        let idle = message["params"]["update"]["state"] == "idle";
        seen.push(message);
        if idle {
            turn = turn::after(&seen, marker);
        }
    }
}

/// Whether `message` says its session has ended.
fn ended(message: &Value) -> bool {
    message["method"] == "horizon/ended"
}

/// Asks the decision model `question`: the outcome it names, how sure it
/// is of it, and how sure the settings ask it to be.
async fn decide(question: &Question) -> Result<(String, f64, f64), String> {
    const ASKED: &str = "outcome";
    let Decision {
        host,
        model,
        confidence,
    } = decision()?;
    let body = json!({
        "model": model,
        "state": question.state,
        "questions": { ASKED: {
            "type": "choice",
            "instructions": question.instructions,
            "criteria": question.criteria,
        } },
    });
    let request = http::Request {
        method: "POST".to_string(),
        url: format!("{}/v1/systemone", host.trim_end_matches('/')),
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        body: body.to_string(),
    };
    let answer = (http::send(request).await)
        .map_err(|error| format!("the decision model was not asked: {error}"))?;
    if !(200..300).contains(&answer.status) {
        return Err(format!(
            "the decision model answered {}: {}",
            answer.status,
            answer.body.trim()
        ));
    }
    let answered: Value = serde_json::from_str(&answer.body)
        .map_err(|error| format!("the decision model's answer: {error}"))?;
    let outcome = &answered["answers"][ASKED];
    match (outcome["choice"].as_str(), outcome["confidence"].as_f64()) {
        (Some(choice), Some(sure)) => Ok((choice.to_string(), sure, confidence)),
        _ => Err(format!(
            "the decision model's answer names no choice: {}",
            answer.body.trim()
        )),
    }
}
