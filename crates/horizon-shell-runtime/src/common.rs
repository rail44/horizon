//! What the terminal client shares across its modules: the per-runtime
//! control handle, the establishment deadlines and their classification,
//! and the drained-daemon probe; plus the remoc connect prelude and
//! per-call deadline wrapper.
//!
//! The crate is the terminal client alone (`horizon-terminald`, see
//! [`crate::TerminaldHandle`]); protocol-specific code lives in
//! [`super::terminal`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use horizon_wire::{HubError, RTC_MAX_REPLY_BYTES, RTC_MAX_REQUEST_BYTES, WireCodec};
use remoc::RemoteSend;
use remoc::rtc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::DRAIN_EXIT_TIMEOUT;

/// The bound on the whole establishment sequence — for terminald the chmux
/// handshake, base-channel handover, and the `hello` rtc call. A healthy
/// daemon completes it in milliseconds; what this bounds is the
/// *cross-generation* case: a still-running JSONL daemon
/// blocks in `read_line` waiting for a newline our chmux hello never
/// contains (measured — the v9 pre-hello loop is *silent* against chmux
/// bytes), so it presents as this timeout — never chmux's own raw 60 s
/// `ChMux(Timeout)`.
const ESTABLISH_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the terminal client waits on its daemon: to answer while a
/// connection is established ([`ESTABLISH_TIMEOUT`]), and to go away once
/// drained ([`DRAIN_EXIT_TIMEOUT`]). A caller that needs shorter ones
/// passes them to `RuntimeControl::new` or to the recovery helpers in
/// `terminal` (`hand_over_stale_terminald`, `drain_stale_terminald`);
/// `TerminaldHandle` uses the defaults.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    pub establish: Duration,
    pub drain_exit: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            establish: ESTABLISH_TIMEOUT,
            drain_exit: DRAIN_EXIT_TIMEOUT,
        }
    }
}

/// Consecutive silent establishment timeouts that trigger mismatch recovery.
/// A healthy daemon can be briefly unresponsive, so one timeout is not evidence
/// of a mismatch and does not spend the once-per-runtime recovery budget.
/// A v9 JSONL daemon waits for a newline that the chmux handshake never sends.
pub(super) const SILENCE_MISMATCH_THRESHOLD: u32 = 3;

/// Deadline for one established call; a timeout leaves the connection live.
/// A PTY spawn is bounded separately and longer (`CREATE_TERMINAL_TIMEOUT` in
/// `terminal`).
pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(30);

/// One daemon connection's control block: cancellation and establishment
/// state. Created per runtime instance and replaced wholesale when that
/// runtime is reloaded, so a reload simply reads the fresh control.
///
/// Wire versions are lockstep: a successful negotiation uses this build's version.
/// Panes observe lost connections through reachability and channel closure.
pub(super) struct RuntimeControl {
    timeouts: Timeouts,
    cancelled: AtomicBool,
    established: AtomicBool,
    /// Set while a deliberate teardown is under way — `drain`, or a
    /// `hand_over` that replaced the image: the connection ending is that
    /// teardown, so the client stops instead of reconnecting to what the
    /// shell is about to replace this runtime with.
    superseded: AtomicBool,
    notify: Notify,
    stopped: (Mutex<bool>, Condvar),
}

impl RuntimeControl {
    pub(super) fn new(timeouts: Timeouts) -> Self {
        Self {
            timeouts,
            cancelled: AtomicBool::new(false),
            established: AtomicBool::new(false),
            superseded: AtomicBool::new(false),
            notify: Notify::new(),
            stopped: (Mutex::new(false), Condvar::new()),
        }
    }

    pub(super) fn timeouts(&self) -> Timeouts {
        self.timeouts
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub(super) fn is_established(&self) -> bool {
        self.established.load(Ordering::Acquire)
    }

    pub(super) fn wait_stopped(&self) {
        let (lock, wake) = &self.stopped;
        let mut stopped = lock.lock().unwrap();
        while !*stopped {
            stopped = wake.wait(stopped).unwrap();
        }
    }

    pub(super) async fn cancelled(&self) {
        let notified = self.notify.notified();
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }

    pub(super) fn mark_established(&self) {
        self.established.store(true, Ordering::Release);
    }

    pub(super) fn mark_superseded(&self) {
        self.superseded.store(true, Ordering::Release);
    }

    pub(super) fn clear_superseded(&self) {
        self.superseded.store(false, Ordering::Release);
    }

    pub(super) fn is_superseded(&self) -> bool {
        self.superseded.load(Ordering::Acquire)
    }

    pub(super) fn mark_stopped(&self) {
        let (lock, wake) = &self.stopped;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }
}

pub(super) enum StreamEnd {
    /// A transient pre-hello failure — connection drop, IO error, base
    /// channel EOF, or the `hello` call's own transport failure
    /// (`HubError::Call`). Retries with backoff without consuming the
    /// once-per-runtime mismatch-recovery budget.
    PreHelloTransport {
        message: String,
    },
    /// The peer stayed silent for the whole establish deadline. One
    /// occurrence is treated like a transient (retried); only
    /// [`SILENCE_MISMATCH_THRESHOLD`] *consecutive* silences escalate to
    /// the generation-mismatch recovery, because persistent silence is
    /// exactly how a real v9 JSONL daemon presents (measured: its
    /// pre-hello `read_line` blocks forever on chmux bytes) while a
    /// healthy remoc daemon answers in milliseconds.
    Silence {
        message: String,
    },
    /// Positive garbage evidence: the peer *sent bytes that are not
    /// chmux* (a length-prefix/framing violation — e.g. JSONL text reads
    /// as an absurd frame length — or a chmux protocol error). No healthy
    /// remoc daemon can produce this, so it consumes the recovery budget
    /// immediately. A daemon that died mid-handshake does **not** land
    /// here (that is [`Self::PreHelloTransport`]).
    GenerationMismatch {
        message: String,
    },
    /// The daemon answered the handshake with an explicit version mismatch
    /// (terminald's `hello` range rejection). Recoverable via a `drain`;
    /// consumes the recovery budget.
    VersionRejected {
        message: String,
    },
    Fatal(String),
    EstablishedFailure(String),
    Cancelled,
    Dropped,
}

/// Classifies a failed `Connect::io`: framing/protocol violations are
/// positive "the peer is not speaking chmux" evidence (measured: a JSONL
/// line read as a chmux length prefix fails instantly with a
/// `LengthDelimitedCodecError` under `ErrorKind::InvalidData`; a decodable
/// frame with an invalid multiplex message is `ChMuxError::Protocol`);
/// everything else — closes, resets, plain IO errors — is transient.
pub(super) fn classify_connect_error(
    daemon: &str,
    error: &remoc::ConnectError<std::io::Error, std::io::Error>,
) -> StreamEnd {
    use remoc::chmux::ChMuxError;
    let garbage = match error {
        remoc::ConnectError::ChMux(ChMuxError::Protocol(_)) => true,
        remoc::ConnectError::ChMux(ChMuxError::StreamError(io_error)) => {
            io_error.kind() == std::io::ErrorKind::InvalidData
        }
        _ => false,
    };
    if garbage {
        StreamEnd::GenerationMismatch {
            message: format!(
                "{daemon} sent bytes that are not remoc/chmux (likely a stale daemon binary): {error}"
            ),
        }
    } else {
        StreamEnd::PreHelloTransport {
            message: format!("remoc connect to {daemon} failed: {error}"),
        }
    }
}

/// The chmux multiplexer task, which must be polled for the connection to
/// make any progress (adoption condition 3) and aborted once the connection
/// ends -- including on every failure path, so a timed-out establishment
/// never leaks a task still holding the socket.
pub(super) type ConnTask =
    JoinHandle<Result<(), remoc::chmux::ChMuxError<std::io::Error, std::io::Error>>>;

/// What [`connect_hub`] hands back: the daemon's hub client, its multiplexer
/// task, and what is left of the establish budget for the caller's `hello`.
pub(super) struct Connected<C> {
    pub(super) hub: C,
    pub(super) conn_task: ConnTask,
    /// The one deadline the whole establishment shares — the caller's
    /// `hello` leg rides the remainder of it.
    pub(super) deadline: tokio::time::Instant,
    /// The full budget behind that deadline, for the caller's own
    /// "no answer within {timeout:?}" message.
    pub(super) timeout: Duration,
}

/// The client half of [`horizon_wire::daemon::serve_connection`], and the
/// only part of an establishment that is genuinely domain-free: connect
/// remoc over `stream`, take the hub client the daemon hands over on the
/// base channel, and set the rtc size caps. The terminal client then runs
/// its own `hello` — the terminal hub's call, answered by its reply — which
/// is why this stops one leg short of it.
///
/// Every leg is bounded by one shared deadline ([`establish_timeout`], the
/// client-side counterpart of the server's `CONNECT_TIMEOUT`): a daemon
/// generation that cannot speak chmux presents as silence here rather than
/// as chmux's own raw 60 s timeout.
pub(super) async fn connect_hub<S, C>(
    stream: S,
    daemon: &str,
    timeout: Duration,
) -> Result<Connected<C>, StreamEnd>
where
    S: AsyncRead + AsyncWrite + Send + Sync + Unpin + 'static,
    C: RemoteSend + rtc::Client,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let (read_half, write_half) = tokio::io::split(stream);

    let connect =
        remoc::Connect::io::<_, _, (), C, WireCodec>(remoc::Cfg::default(), read_half, write_half);
    let (conn, _base_tx, mut base_rx) = match tokio::time::timeout_at(deadline, connect).await {
        Ok(Ok(connected)) => connected,
        Ok(Err(error)) => return Err(classify_connect_error(daemon, &error)),
        Err(_elapsed) => {
            return Err(StreamEnd::Silence {
                message: format!("{daemon} sent no remoc handshake within {timeout:?}"),
            });
        }
    };
    let conn_task = tokio::spawn(conn);

    let mut hub = match tokio::time::timeout_at(deadline, base_rx.recv()).await {
        Ok(Ok(Some(hub))) => hub,
        // Base-channel EOF/errors: the chmux handshake *did* complete, so
        // the peer speaks remoc — a drop here is a dying daemon, not a
        // generation signal. Transient.
        Ok(Ok(None)) | Ok(Err(_)) => {
            conn_task.abort();
            return Err(StreamEnd::PreHelloTransport {
                message: format!(
                    "{daemon} closed the connection before handing over its hub client"
                ),
            });
        }
        Err(_elapsed) => {
            conn_task.abort();
            return Err(StreamEnd::Silence {
                message: format!("{daemon} handed over no hub client within {timeout:?}"),
            });
        }
    };

    // The reply cap travels with each request (the macro caps the
    // per-call reply channel from this value), so setting it here is the
    // effective knob for what this client will accept per reply. The
    // request cap, by contrast, is enforced daemon-side from the value
    // the daemon set before transporting this client — the local set
    // below only re-documents the intended bound (a transported sender's
    // local cap is not re-checked).
    hub.set_max_request_size(RTC_MAX_REQUEST_BYTES);
    hub.set_max_response_size(RTC_MAX_REPLY_BYTES);

    Ok(Connected {
        hub,
        conn_task,
        deadline,
        timeout,
    })
}

/// Connects only far enough to receive a hub for a recovery drain. There
/// is no `hello`: this path is used because negotiation already failed.
/// The deadline, failure-path task cleanup and rtc size caps are
/// [`connect_hub`]'s; whether to drain remains the caller's decision.
pub(super) async fn establish_for_drain<C>(
    stream: tokio::net::UnixStream,
    daemon: &str,
    timeout: Duration,
) -> Result<(C, ConnTask), String>
where
    C: RemoteSend + rtc::Client,
{
    let Connected { hub, conn_task, .. } = connect_hub::<_, C>(stream, daemon, timeout)
        .await
        .map_err(|end| match end {
            StreamEnd::PreHelloTransport { message }
            | StreamEnd::Silence { message }
            | StreamEnd::GenerationMismatch { message }
            | StreamEnd::VersionRejected { message }
            | StreamEnd::Fatal(message)
            | StreamEnd::EstablishedFailure(message) => message,
            StreamEnd::Cancelled => "the connection was cancelled".to_string(),
            StreamEnd::Dropped => "the connection was dropped".to_string(),
        })?;
    Ok((hub, conn_task))
}

/// Bounds one established-phase rtc call. A deadline expiry fails only
/// that call (the reply channel gets an error, or the routes get a
/// per-session failure) — the runtime and the connection stay up, because
/// a wedged single call must not take down every other live attachment.
pub(super) async fn with_deadline<T>(
    deadline: Duration,
    what: &str,
    call: impl std::future::Future<Output = Result<T, HubError>>,
) -> Result<T, String> {
    match tokio::time::timeout(deadline, call).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(format!("{what} failed: {error}")),
        Err(_elapsed) => Err(format!("{what} did not answer within {deadline:?}")),
    }
}

/// True once `socket_path` refuses connections (the daemon process is
/// gone -- its drain exit leaves the socket file behind, so file
/// existence proves nothing); false if it still accepts when
/// `drain_exit` runs out. The probe runs on a blocking thread, so the
/// runtime's other tasks go on.
pub(super) async fn wait_until_refusing(
    socket_path: &std::path::Path,
    drain_exit: Duration,
) -> bool {
    let socket_path = socket_path.to_path_buf();
    tokio::task::spawn_blocking(move || super::wait_until_refusing(&socket_path, drain_exit))
        .await
        .unwrap_or(false)
}
