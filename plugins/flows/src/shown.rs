//! What is shown of a flow: the lines its pane shows, and what the
//! session list is told of it.

use horizon_flow::{Flow, Record, Why};

use crate::running;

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
        Why::Failed { error } => error.clone(),
    }
}

/// What the flow waits on its person for, and where that is given: an
/// answer to the session of the step it stopped at, or an approval that
/// session asks for (`approving`).
fn waits(approving: &bool, flow: &Flow) -> Option<String> {
    let step = flow.step()?;
    let session = &flow.definition().steps[step].session;
    match (flow.stopped(), approving) {
        (Some(Why::Failed { .. }), _) => None,
        (Some(_), _) => Some(format!(
            "It goes on once its session `{session}` has been answered: Enter opens the session."
        )),
        (None, true) => Some(format!(
            "Its session `{session}` waits for an approval: Enter opens the session."
        )),
        (None, false) => None,
    }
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

/// The lines the pane of the flow `id` shows: what it does, what was
/// asked of it, and each step it has come to with how its turn ended.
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
    let mut was_stopped = false;
    for record in running.records.borrow().iter() {
        match record {
            Record::Prompted { step } => {
                steps += 1;
                let session = &flow.definition().steps[step].session;
                lines.push(format!("{steps}. {step} ({session})"));
            }
            Record::Moved {
                outcome,
                confidence,
                ..
            } => {
                if let Some(line) = lines.last_mut() {
                    line.push_str(&format!(" -> {outcome} ({confidence:.2})"));
                }
            }
            Record::Stopped { why: stopped } => {
                lines.push(format!("Stopped: {}.", why(stopped)));
                was_stopped = true;
            }
            // (A turn that ended after a stop: the session was answered.)
            Record::Ended { .. } if std::mem::take(&mut was_stopped) => {
                lines.push("Answered".to_string());
            }
            Record::Started { .. } | Record::Session { .. } | Record::Ended { .. } => {}
        }
    }
    if flow.finished() {
        lines.push("Finished.".to_string());
    }
    if let Some(waits) = waits(&running.approving(), &flow) {
        lines.push(String::new());
        lines.push(waits);
    }
    lines.join("\n")
}
