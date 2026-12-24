//! What is shown of a flow: the lines its pane shows, the steps it is at
//! as rows of that pane, and what the session list is told of it.

use std::collections::HashMap;

use horizon_flow::{By, Flow, Place, Record, Routed, Why};
use horizon_ui::Keyed;
use serde_json::{Value, json};

use crate::running::{self, Running};

/// Why a flow stopped, as a person reads it.
pub fn why(why: &Why) -> String {
    match why {
        Why::Asks => "its session stopped to ask".to_string(),
        Why::Unexpected => "something the step did not foresee happened".to_string(),
        Why::Unsure {
            outcome,
            confidence,
        } => format!("the turn seemed to end as `{outcome}`, but only {confidence:.2} sure"),
        Why::Max => "the step had been run as many times as it may be".to_string(),
        Why::Erred { error } if error.trim().is_empty() => {
            "its session's turn ended in an error its agent told nothing of".to_string()
        }
        Why::Erred { error } => format!("its session's turn ended in an error: {}", error.trim()),
        Why::Failed { error } => error.clone(),
    }
}

/// Whether the flow waits on its person at `place`: for an answer to the
/// session of the step it stopped at, or for an approval that session
/// asks for.
pub fn waits(running: &Running, place: &Place) -> bool {
    match place.stopped() {
        Some(Why::Failed { .. }) => false,
        Some(_) => true,
        None => running.approving(place.step()),
    }
}

/// What the flow is doing at `place`, in a few words; none where the
/// step's turn is under way and nothing waits.
pub fn doing(running: &Running, place: &Place) -> Option<String> {
    match place.stopped() {
        Some(stopped) => Some(why(stopped)),
        None if place.joining() => Some("waits for the steps beside it".to_string()),
        None if place.answered() && !running.approving(place.step()) => {
            Some("its session was answered, and is at work".to_string())
        }
        None if let Some(session) = running.waiting(place.step()) => Some(format!(
            "waits for the session `{session}`, which another flow asks"
        )),
        None if running.approving(place.step()) => {
            Some("its session waits for an approval".to_string())
        }
        None => None,
    }
}

/// A step a flow is at, as its pane shows it: a row to choose, whose
/// session is the one opened.
#[derive(Clone, PartialEq)]
pub struct Row {
    pub step: String,
    pub line: String,
    /// Whether the flow waits on its person here.
    pub waits: bool,
}

impl Keyed for Row {
    type Key = String;

    fn key(&self) -> String {
        self.step.clone()
    }
}

/// The steps the flow `id` is at, a row each, in the order they were
/// started in. (A `join` step several have come to is one row.)
pub fn rows(id: &str) -> Vec<Row> {
    let Some(running) = running::running(id) else {
        return Vec::new();
    };
    let flow = running.flow.borrow();
    let mut rows: Vec<Row> = Vec::new();
    for place in flow.places() {
        let step = place.step();
        if rows.iter().any(|row| row.step == step) {
            continue;
        }
        let session = &flow.definition().steps[step].session;
        let waits = waits(&running, place);
        let line = match (place.stopped(), doing(&running, place)) {
            (Some(Why::Failed { .. }), Some(error)) => {
                format!("{step} ({session}): failed, {error}.")
            }
            (Some(_), Some(why)) => format!(
                "{step} ({session}): stopped, {why}. It goes on once its session has been \
                 answered: Enter opens the session."
            ),
            (None, Some(doing)) if waits => {
                format!("{step} ({session}): {doing}: Enter opens the session.")
            }
            (None, Some(doing)) => format!("{step} ({session}): {doing}."),
            (_, None) => format!("{step} ({session}): under way."),
        };
        rows.push(Row {
            step: step.to_string(),
            line,
            waits,
        });
    }
    rows
}

/// The first line of `text` that says anything.
fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// What a flow is called where one line names it: what was asked of it,
/// else what it does.
pub fn title(flow: &Flow) -> String {
    (first_line(flow.request()))
        .or_else(|| first_line(&flow.definition().description))
        .unwrap_or("Flow")
        .to_string()
}

/// How a session came by its route, as the pane says it.
fn by(route: &Routed) -> String {
    match (route.by, &route.why) {
        (By::Definition, _) => "the flow names it".to_string(),
        (By::Picked, _) => "picked for what it is asked".to_string(),
        (By::Only, _) => "the only one".to_string(),
        (By::First, Some(why)) => format!("the first, none being picked ({why})"),
        (By::First, None) => "the first, none being picked".to_string(),
    }
}

/// The lines the pane of the flow `id` shows above the steps it is at:
/// what it does, what was asked of it, and each step it has come to with
/// how its turn ended.
pub fn text(id: &str) -> String {
    let Some(running) = running::running(id) else {
        return "This flow is not being carried out.".to_string();
    };
    let flow = running.flow.borrow();
    let mut lines = Vec::new();
    if let Some(does) = first_line(&flow.definition().description) {
        lines.push(does.to_string());
    }
    if !flow.request().trim().is_empty() {
        lines.push(format!("Asked: {}", flow.request().trim()));
    }
    lines.push(String::new());
    let mut steps = 0;
    // The line of each step's last run.
    let mut run_at: HashMap<&str, usize> = HashMap::new();
    let records = running.records.borrow();
    for record in records.iter() {
        match record {
            Record::Prompted { step } => {
                steps += 1;
                let session = &flow.definition().steps[step].session;
                run_at.insert(step, lines.len());
                lines.push(format!("{steps}. {step} ({session})"));
            }
            Record::Moved {
                step,
                outcome,
                confidence,
                ..
            } => {
                if let Some(line) = run_at.get(step.as_str()).and_then(|at| lines.get_mut(*at)) {
                    line.push_str(&format!(" -> {outcome} ({confidence:.2})"));
                }
            }
            Record::Stopped { step, why: stopped } => {
                lines.push(format!("Stopped at {step}: {}.", why(stopped)));
            }
            Record::Answered { step } => lines.push(format!("Answered at {step}.")),
            Record::Session {
                name,
                route: Some(route),
                ..
            } => lines.push(format!(
                "Started {name} by the route {}: {}.",
                route.name,
                by(route)
            )),
            Record::Started { .. }
            | Record::Session { .. }
            | Record::Waiting { .. }
            | Record::Ended { .. }
            | Record::Counted { .. }
            | Record::Closed { .. }
            | Record::Told { .. }
            | Record::UpstreamEnded => {}
        }
    }
    if flow.finished() {
        lines.push("Finished.".to_string());
    }
    lines.join("\n")
}

/// How the flow `id` stands, as JSON, for the session that started it:
/// the steps it is at, each with what it does there and what was said
/// last, and what the flow's last turn ended with. A flow nothing is
/// carrying out any more, whose log has it under way, is recorded stopped
/// and its session that started it told, where one did.
pub fn status(id: &str) -> Result<Value, String> {
    if let Some(running) = running::running(id) {
        let flow = running.flow.borrow();
        let records = running.records.borrow();
        return Ok(status_of(&flow, &records, Some(&running)));
    }
    // (Not carried out: its log may still tell of it.)
    let not_carried = || "that flow is not being carried out".to_string();
    let records = running::kept(id).map_err(|_| not_carried())?;
    let flow = Flow::read(id, records.iter().cloned()).map_err(|_| not_carried())?;
    let under_way =
        (flow.places().iter()).any(|place| place.stopped().is_none() && !place.joining());
    if under_way {
        let running = running::stopped_unheld(
            id,
            "the flow is not being carried out: Horizon may have ended, or its session was \
             ended",
        )
        .ok_or_else(not_carried)?;
        let flow = running.flow.borrow();
        let records = running.records.borrow();
        return Ok(status_of(&flow, &records, Some(&running)));
    }
    Ok(status_of(&flow, &records, None))
}

/// `flow`, as its `records` tell of it, as [`status`] answers: `carried` is
/// what carries it out, where something does.
fn status_of(flow: &Flow, records: &[Record], carried: Option<&Running>) -> Value {
    let steps: Vec<Value> = (flow.places().iter())
        .map(|place| {
            let state = match place.stopped() {
                Some(Why::Failed { .. }) => "failed",
                Some(_) => "stopped",
                None if place.joining() => "waiting",
                None if carried.is_some_and(|running| running.waiting(place.step()).is_some()) => {
                    "waiting"
                }
                None if carried.is_some_and(|running| running.approving(place.step())) => {
                    "waiting for an approval"
                }
                None => "under way",
            };
            let why = match carried {
                Some(running) => doing(running, place),
                None => match place.stopped() {
                    Some(stopped) => Some(why(stopped)),
                    None if place.joining() => Some("waits for the steps beside it".to_string()),
                    None => None,
                },
            };
            json!({
                "step": place.step(),
                "session": flow.definition().steps[place.step()].session,
                "state": state,
                "why": why,
                "said": place.said(),
            })
        })
        .collect();
    let said = (records.iter().rev()).find_map(|record| match record {
        Record::Ended { said, .. } => Some(said.as_str()),
        _ => None,
    });
    json!({
        "flow": flow.id(),
        "request": flow.request(),
        "finished": flow.finished(),
        "steps": steps,
        "said": said,
    })
}
