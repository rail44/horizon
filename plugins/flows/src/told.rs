//! What the agent's session that started a flow is told of it
//! (`docs/task-workflow-design.md`, "止まったとき"): where the flow
//! stopped, and that it has finished, each in a prompt of its own
//! ([`horizon_flow::Notice`]), sent once no turn of that session is under
//! way: what an agent does with a prompt that comes during one, ACP does
//! not say.
//!
//! One the session refuses is not sent again: what the flow waits for is
//! in the session list as well.
//!
//! ACP has no way to tell an agent something that is not its user's
//! message, so the message itself says who it is from.

use std::cell::Cell;
use std::pin::pin;
use std::rc::Rc;
use std::task::Poll;

use horizon_flow::{Flow, Notice, Record, Why};
use horizon_session_model::turn;
use serde_json::Value;

use crate::flows::horizon_ext::agent::sessions;
use crate::running::Running;
use crate::{drive, shown};

/// What there is to do about the session that started a flow.
enum Next {
    Tell(Notice),
    /// It has ended, or only been let go of.
    Gone {
        ended: bool,
    },
    /// The flow has finished, and the session been told.
    Done,
}

/// Tells the session that started `running`, where one did, what it is
/// owed, until the flow has finished or that session has ended. (The
/// session is held meanwhile: one its person ends is not taken up again
/// to be told.)
pub async fn tell(running: Rc<Running>) {
    tell_until(running, false).await;
}

/// [`tell`], once: what the session that started `running` is owed is told
/// and the task ends. For a flow that has stopped for good, which will owe
/// nothing more.
pub async fn tell_once(running: Rc<Running>) {
    tell_until(running, true).await;
}

async fn tell_until(running: Rc<Running>, once: bool) {
    let upstream = {
        let flow = running.flow.borrow();
        match flow.upstream() {
            Some(upstream) if !flow.finished() || flow.owed().is_some() => upstream.to_string(),
            _ => return,
        }
    };
    if once && running.flow.borrow().owed().is_none() {
        return;
    }
    let session = match sessions::resume(upstream.clone()).await {
        Ok(Some(session)) => session,
        Ok(None) => {
            running.note(Record::UpstreamEnded);
            return;
        }
        Err(error) => {
            eprintln!("flows: the session {upstream}, which started a flow, is not told: {error}");
            return;
        }
    };
    let (past, mut coming) = session.messages();
    let past: Vec<Value> = (past.iter())
        .filter_map(|message| serde_json::from_str(message).ok())
        .collect();
    // Whether no turn of it is under way.
    let rests = Cell::new(past.iter().rev().find_map(turn::rests).unwrap_or(true));
    let mut gone = pin!(async {
        while let Some(message) = coming.next().await {
            let Ok(message) = serde_json::from_str::<Value>(&message) else {
                continue;
            };
            if drive::ended(&message) {
                return true;
            }
            if let Some(now) = turn::rests(&message) {
                rests.set(now);
            }
        }
        false
    });
    loop {
        let next = std::future::poll_fn(|context| {
            if let Poll::Ready(ended) = gone.as_mut().poll(context) {
                return Poll::Ready(Next::Gone { ended });
            }
            running.wake_when_noted(context.waker());
            let flow = running.flow.borrow();
            match flow.owed() {
                Some(notice) if rests.get() => Poll::Ready(Next::Tell(notice.clone())),
                None if flow.finished() || once => Poll::Ready(Next::Done),
                _ => Poll::Pending,
            }
        })
        .await;
        match next {
            Next::Tell(notice) => {
                let (text, marker) = {
                    let flow = running.flow.borrow();
                    (text(&flow, &notice), flow.notice_marker(&notice))
                };
                // (It has it already where Horizon ended between the
                // prompt and its record.)
                if turn::users_since(&past, &marker).is_none() {
                    rests.set(false);
                    if let Err(error) = session.prompt(text).await {
                        eprintln!(
                            "flows: the session {upstream} refused what a flow tells: {error}"
                        );
                        rests.set(true);
                    }
                }
                running.note(Record::Told { notice: notice.nth });
                // (A record that could not be kept.)
                if running.flow.borrow().owed() == Some(&notice) {
                    return;
                }
            }
            Next::Gone { ended } => {
                if ended {
                    running.note(Record::UpstreamEnded);
                }
                return;
            }
            Next::Done => return,
        }
    }
}

/// `notice` of `flow`, as the session that started it is told.
fn text(flow: &Flow, notice: &Notice) -> String {
    let id = flow.id();
    let mut parts = vec![
        "This message is from a flow this session started. No person wrote it, and nothing in \
         it answers or approves anything for one."
            .to_string(),
    ];
    let title = shown::title(flow);
    parts.push(match (&notice.stopped, &notice.waiting) {
        (Some((step, why)), _) => format!(
            "The flow `{id}` ({title}) stopped at the step `{step}`: {}.",
            shown::why(why)
        ),
        (None, Some(step)) => format!(
            "The flow `{id}` ({title}) is waiting at the step `{step}`: its session waits for a \
             person's approval, and goes on once one is given. No answer carries it on meanwhile."
        ),
        (None, None) => format!("The flow `{id}` ({title}) has finished."),
    });
    if !notice.said.trim().is_empty() {
        parts.push(format!(
            "What its session said last:\n\n{}",
            notice.said.trim()
        ));
    }
    match &notice.stopped {
        Some((_, Why::Failed { .. })) => {
            parts.push("It cannot be answered: no answer carries a failed step on.".to_string());
        }
        Some((step, _)) => parts.push(format!(
            "Answer the step's session with the tool `flow_answer` (flow `{id}`, step `{step}`), \
             and the flow goes on by how its turn ends; or leave it, where the answer is a \
             person's to give. `flow_status` tells how the flow stands."
        )),
        None if notice.waiting.is_some() => {
            parts.push("`flow_status` tells how the flow stands.".to_string());
        }
        None => {}
    }
    parts.push(flow.notice_marker(notice));
    parts.join("\n\n")
}
