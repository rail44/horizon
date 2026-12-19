//! The control plane's bridge: what the `horizon` command asks arrives on
//! a thread of the socket's listener and is answered on the UI's, where
//! the shell is (`docs/cli-control-plane-design.md`). The socket and
//! the protocol are `horizon-control`'s, and the commands' names
//! `horizon-shell-runtime`'s `control_invoke`.
//!
//! The listener waits until the UI thread answers, however long that
//! takes: a request is not given up on while the UI thread may still
//! carry it out.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use crossbeam_channel::{Receiver, Sender};
use horizon_control::contract::EnvelopeBody;
use horizon_control::host::executor::{ControlExecutor, ControlRequest, error_body};
use horizon_control::host::listener;

use crate::workspace::Shell;

struct Pending {
    request: ControlRequest,
    reply: Sender<EnvelopeBody>,
}

type Wake = Arc<Mutex<Option<Waker>>>;

/// The listener's end: hands a request over, wakes the UI thread and
/// waits for its answer, for as long as the UI thread takes. A reply
/// dropped without an answer ends the wait with an error.
pub struct Asking {
    pending: Sender<Pending>,
    waker: Wake,
}

impl ControlExecutor for Asking {
    fn execute(&self, request: ControlRequest) -> EnvelopeBody {
        let (reply, answer) = crossbeam_channel::bounded(1);
        if self.pending.send(Pending { request, reply }).is_err() {
            return error_body("control plane UI bridge is no longer running");
        }
        if let Some(waker) = self.waker.lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
        answer.recv().unwrap_or_else(|_| {
            error_body("control plane UI dropped the request without an answer")
        })
    }
}

/// The UI thread's end.
pub struct Requests {
    pending: Receiver<Pending>,
    waker: Wake,
}

impl Requests {
    /// Answers what has been asked since the last call: for each poll of
    /// the page, with the waker that makes it poll again.
    pub fn answer(&self, waker: &Waker, shell: &Shell) {
        *self.waker.lock().unwrap() = Some(waker.clone());
        for pending in self.pending.try_iter() {
            let reply = pending.reply;
            shell.control_answering(&pending.request, move |answer| {
                let _ = reply.send(answer);
            });
        }
    }
}

/// The two ends, joined.
pub fn bridge() -> (Asking, Requests) {
    let (pending, requests) = crossbeam_channel::unbounded();
    let waker = Wake::default();
    let asking = Asking {
        pending,
        waker: Arc::clone(&waker),
    };
    (
        asking,
        Requests {
            pending: requests,
            waker,
        },
    )
}

/// Listens on `socket`. A socket that cannot be bound is reported on
/// stderr, and nothing arrives.
pub fn listen(socket: PathBuf) -> Requests {
    let (asking, requests) = bridge();
    listener::spawn(socket, asking);
    requests
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_control::contract::Query;
    use std::time::{Duration, Instant};

    /// How long the UI end of a test's bridge holds a request before it
    /// answers it.
    const HELD: Duration = Duration::from_millis(200);

    fn asked() -> ControlRequest {
        ControlRequest::Query(Query {
            what: "sessions".to_string(),
        })
    }

    /// The listener waits for as long as the UI end takes, and the answer
    /// it gets is the one the UI end gives.
    #[test]
    fn a_request_answered_later_gets_its_real_answer() {
        let (asking, requests) = bridge();
        std::thread::scope(|scope| {
            let answering = scope.spawn(move || {
                let pending = requests.pending.recv().unwrap();
                std::thread::sleep(HELD);
                let _ = pending.reply.send(EnvelopeBody::Ok { session_id: None });
            });
            let started = Instant::now();
            let answer = asking.execute(asked());
            let waited = started.elapsed();
            answering.join().unwrap();
            assert_eq!(answer, EnvelopeBody::Ok { session_id: None });
            assert!(
                waited >= HELD,
                "answered after {waited:?}, before the UI end answered"
            );
        });
    }

    /// A reply the UI end drops without answering ends the wait at once,
    /// with an error saying it was dropped.
    #[test]
    fn a_request_dropped_without_an_answer_is_an_error_at_once() {
        let (asking, requests) = bridge();
        std::thread::scope(|scope| {
            let dropping = scope.spawn(move || {
                let pending = requests.pending.recv().unwrap();
                drop(pending);
            });
            let started = Instant::now();
            let answer = asking.execute(asked());
            let waited = started.elapsed();
            dropping.join().unwrap();
            let EnvelopeBody::Error(error) = &answer else {
                panic!("{answer:?}");
            };
            assert!(
                error
                    .message
                    .contains("dropped the request without an answer"),
                "{}",
                error.message
            );
            assert!(waited < Duration::from_secs(1), "waited {waited:?}");
        });
    }

    /// With no UI end to hand a request to, the listener says so.
    #[test]
    fn a_request_with_no_ui_end_is_an_error() {
        let (asking, requests) = bridge();
        drop(requests);
        let answer = asking.execute(asked());
        let EnvelopeBody::Error(error) = &answer else {
            panic!("{answer:?}");
        };
        assert_eq!(
            error.message,
            "control plane UI bridge is no longer running"
        );
    }
}
