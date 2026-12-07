use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use horizon_terminal_core::{
    CoreSenders, HandedCore, StreamCommand, TerminalCommand, TerminalCoreOptions,
    TerminalProgramStatus, TerminalSize, TerminalSpawnSpec, TerminalSummary, TerminalUpdate,
    core_channels, run_handed_terminal_core, run_terminal_core,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

use crate::handover::{Handed, Taken};
use crate::pty::{self, Program, Pty, PtyReader, ReadStop, Reading};

/// How long [`TerminalHost::create`] waits for a PTY spawn before reporting
/// an error instead of blocking forever -- see that method's doc comment.
const TERMINAL_SPAWN_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a session's PTY must stay quiet after it wrote before
/// [`TerminalHost::forward_updates`] re-reads the shell's cwd. A `cd` redraws
/// the prompt, so the read lands once that redraw has settled; a session that
/// writes nothing is never sampled.
const CWD_SETTLE: Duration = Duration::from_millis(200);

/// How long [`TerminalHost::hand_over`] waits for one session's core to
/// answer, and for its writer to write what the core left it.
const HAND_OVER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct TerminalHost {
    sessions: Arc<Mutex<HashMap<Uuid, HostedTerminal>>>,
    /// One live subscriber per attached terminal session — installed by
    /// the hub's `create_terminal`/`attach_terminal` (a re-attach
    /// replaces), removed when the session exits or the subscriber's
    /// bridge dies. A client that attaches asks for the terminal's state
    /// itself (`TerminalCommand::WantState`).
    subscribers: Arc<Mutex<HashMap<Uuid, Subscriber>>>,
    /// Set while the sessions are given to the next image: a session whose
    /// loop ends then has not exited, and is not torn down.
    handing_over: Arc<AtomicBool>,
}

#[derive(Clone)]
struct HostedTerminal {
    command_tx: Sender<TerminalCommand>,
    pid: Option<u32>,
    killer: Arc<dyn HangUp>,
    /// The last cwd published as [`TerminalUpdate::WorkingDirectory`], if
    /// any -- the change filter for [`TerminalHost::publish_cwd`] and the
    /// value a newly installed subscriber is sent first.
    cwd: Option<PathBuf>,
    /// What the program in the session last said of its own state
    /// ([`TerminalUpdate::ProgramStatus`]), if it has not taken it back --
    /// the change filter for [`TerminalHost::publish_program_status`] and
    /// what a newly installed subscriber is sent with the cwd.
    program_status: Option<TerminalProgramStatus>,
    /// What the session gives the next image; none for a test's session.
    handing: Option<Handing>,
}

/// What [`TerminalHost::hand_over`] needs of a session.
#[derive(Clone)]
struct Handing {
    pty: Arc<Pty>,
    stop_reading: Arc<ReadStop>,
    hand_over_tx: Sender<Sender<HandedCore>>,
    /// Told once the writer has written everything the core gave it.
    written: Receiver<()>,
}

/// What ends a session's program: a hang-up, as a terminal that closes
/// sends.
trait HangUp: Send + Sync {
    fn hang_up(&self);
}

/// The session's program, by its process id.
struct Process(u32);

impl HangUp for Process {
    fn hang_up(&self) {
        let _ = pty::hang_up(self.0);
    }
}

/// The local (sync-sendable, unbounded) half of one attachment's bridge:
/// the PTY-side threads push into it; the hub's async pump drains it into
/// the attachment's remote events mpsc.
struct Subscriber {
    registration: Uuid,
    events: UnboundedSender<TerminalUpdate>,
}

/// What [`TerminalHost::install_subscriber`] hands the hub: the local
/// receiving half the hub pumps into the attachment's remote events mpsc.
pub(crate) struct SubscriberChannels {
    registration: Uuid,
    pub(crate) events: UnboundedReceiver<TerminalUpdate>,
}

impl TerminalHost {
    pub(crate) fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            subscribers: Arc::new(Mutex::new(HashMap::new())),
            handing_over: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Every live terminal session, sorted by id — the hub's
    /// `list_terminals` body (the request-id correlation the JSONL `List`
    /// control needed is gone; the rtc call returns this directly).
    pub(crate) fn list(&self) -> Vec<TerminalSummary> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap()
            .keys()
            .copied()
            .map(|session_id| TerminalSummary { session_id })
            .collect::<Vec<_>>();
        sessions.sort_unstable_by_key(|summary| summary.session_id);
        sessions
    }

    /// [`Self::install_subscriber`] for the create path: no existence
    /// requirement, because the hub subscribes *before* spawning the PTY
    /// so the session's very first events are never lost.
    pub(crate) fn subscribe_for_create(&self, session_id: Uuid) -> SubscriberChannels {
        self.install_subscriber(session_id, false)
            .expect("create subscriptions do not require an existing session")
    }

    /// [`Self::install_subscriber`] for the attach path: `None` when no
    /// live session with this id exists — checked under the same lock the
    /// install (and the `Exited` fan-out) takes, so "attached to a session
    /// that just died" cannot happen: the exit either lands before the
    /// check (→ `None`) or reaches the freshly installed subscriber.
    pub(crate) fn attach_subscribe(&self, session_id: Uuid) -> Option<SubscriberChannels> {
        self.install_subscriber(session_id, true)
    }

    /// Installs a fresh subscriber for `session_id` (replacing any
    /// previous attachment's). A missing session on the attach path leaves
    /// any in-progress create subscription intact. Returns the channels used to
    /// wire the attachment.
    ///
    /// The whole read-insert sequence runs under the `subscribers`
    /// lock (with the `sessions` lock taken *inside* it, an ordering
    /// [`Self::forward_updates`] never inverts — it always releases
    /// `sessions` before touching `subscribers`), and the `Exited`
    /// fan-out removes the session from `sessions` *before* it takes
    /// `subscribers` to deliver the exit. Together that closes the
    /// stale-seed/TOCTOU window: an exit concurrent with an install is
    /// either visible to the existence check here, or delivers `Exited` to
    /// the subscriber this just installed.
    fn install_subscriber(
        &self,
        session_id: Uuid,
        require_existing: bool,
    ) -> Option<SubscriberChannels> {
        let (event_tx, event_rx) = unbounded_channel();
        let mut subscribers = self.subscribers.lock().unwrap();
        let (cwd, program_status) = {
            let sessions = self.sessions.lock().unwrap();
            match sessions.get(&session_id) {
                Some(session) => (session.cwd.clone(), session.program_status.clone()),
                None if require_existing => return None,
                None => (None, None),
            }
        };
        if let Some(cwd) = cwd {
            let _ = event_tx.send(TerminalUpdate::WorkingDirectory(cwd));
        }
        // A program that waits on its user says so once and then says
        // nothing: a client that attaches later is told what stands.
        if program_status.is_some() {
            let _ = event_tx.send(TerminalUpdate::ProgramStatus(program_status));
        }
        let registration = Uuid::new_v4();
        subscribers.insert(
            session_id,
            Subscriber {
                registration,
                events: event_tx,
            },
        );
        Some(SubscriberChannels {
            registration,
            events: event_rx,
        })
    }

    /// Removes only this call's optimistic create subscription. A late spawn
    /// failure must not remove a newer create or attach's channels.
    pub(crate) fn unsubscribe(&self, session_id: Uuid, channels: &SubscriberChannels) {
        let mut subscribers = self.subscribers.lock().unwrap();
        if subscribers
            .get(&session_id)
            .is_some_and(|subscriber| subscriber.registration == channels.registration)
        {
            subscribers.remove(&session_id);
        }
    }

    /// Drops every subscriber — called when the client connection ends, so
    /// PTY-side threads stop paying for sends into bridges whose pumps are
    /// gone (they would be lazily dropped on first failed send anyway).
    pub(crate) fn clear_subscribers(&self) {
        self.subscribers.lock().unwrap().clear();
    }

    pub(crate) fn handle_command(&self, session_id: Uuid, command: TerminalCommand) {
        let sender = self
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .map(|session| session.command_tx.clone());
        if let Some(sender) = sender {
            let _ = sender.send(command);
        }
    }

    /// Gives every session to the daemon's next image
    /// (`docs/terminald-handover-design.md`): each core is asked for its
    /// terminal, then its reader stopped, so the core takes in all the
    /// reader read; the writer writes what the core left it. The sessions
    /// are no longer served here: the caller starts the next image with
    /// them, or takes them back ([`Self::take`]).
    pub(crate) fn hand_over(&self) -> Vec<Handed> {
        self.handing_over.store(true, Ordering::SeqCst);
        let sessions: Vec<(Uuid, HostedTerminal)> = self.sessions.lock().unwrap().drain().collect();
        self.subscribers.lock().unwrap().clear();
        let mut asked = Vec::new();
        for (session_id, session) in sessions {
            let (Some(handing), Some(pid)) = (session.handing.clone(), session.pid) else {
                continue;
            };
            handing.pty.mark_handed_over();
            let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
            if handing.hand_over_tx.send(reply_tx).is_err() {
                // Its loop has ended: the program is gone.
                continue;
            }
            handing.stop_reading.stop();
            asked.push((session_id, session, handing, pid, reply_rx));
        }
        let mut handed = Vec::new();
        for (session_id, session, handing, pid, reply_rx) in asked {
            let Ok(core) = reply_rx.recv_timeout(HAND_OVER_TIMEOUT) else {
                eprintln!("horizon-terminald: terminal {session_id} did not hand its state over");
                continue;
            };
            if handing.written.recv_timeout(HAND_OVER_TIMEOUT).is_err() {
                eprintln!(
                    "horizon-terminald: terminal {session_id}'s writer did not finish; \
                     what it had left is not written"
                );
            }
            handed.push(Handed {
                session_id,
                pty: handing.pty,
                pid,
                cwd: session.cwd,
                program_status: session.program_status,
                core,
            });
        }
        handed
    }

    /// Serves sessions handed over: from the previous image, or back from
    /// a [`Self::hand_over`] whose next image did not start.
    pub(crate) fn take(&self, taken: Vec<Taken>) {
        self.handing_over.store(false, Ordering::SeqCst);
        for taken in taken {
            let session_id = taken.session_id;
            let pty = match Pty::adopt(taken.master) {
                Ok(pty) => pty,
                Err(error) => {
                    eprintln!("horizon-terminald: terminal {session_id} not taken: {error}");
                    continue;
                }
            };
            match start_session(pty, taken.pid, Start::Handed(taken.core)) {
                Ok((mut session, activity_rx, update_rx)) => {
                    session.cwd = taken.cwd;
                    session.program_status = taken.program_status;
                    if self.install_if_vacant(session_id, session) {
                        self.forward_updates(session_id, activity_rx, update_rx);
                    }
                }
                Err(error) => {
                    eprintln!("horizon-terminald: terminal {session_id} not taken: {error}");
                }
            }
        }
    }

    pub(crate) fn shutdown_all(&self) {
        let sessions = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|session| (session.command_tx.clone(), session.killer.clone()))
            .collect::<Vec<_>>();
        for (sender, killer) in sessions {
            killer.hang_up();
            let _ = sender.send(TerminalCommand::Shutdown);
        }
    }

    /// Spawns a PTY for `session_id`, retrying a bounded number of times if
    /// an individual attempt doesn't report back within [`TERMINAL_SPAWN_
    /// TIMEOUT`], and installs the session on the first successful attempt.
    ///
    /// `std::process::Command::spawn` blocks the *calling* thread until
    /// the forked child execs or reports failure, and a child that never
    /// reaches `exec` would block it forever. The child is prepared with
    /// system calls alone (`pty::Pty::spawn`): a heap allocation there, as
    /// `portable-pty` 0.9.0 made, could wait forever on a lock another
    /// thread of this process held at the instant of the fork.
    ///
    /// Bounding this call is correct on its own merits: nothing should let
    /// one connection's terminal creation block that connection's entire
    /// message loop forever. Each attempt runs on its own thread with a
    /// bounded wait -- there is no API to cancel a blocked
    /// `Command::spawn`, so a timed-out attempt's thread (and, if it's
    /// genuinely wedged, the half-started child process) is deliberately
    /// abandoned rather than joined, and a *fresh* attempt is a new `fork`
    /// at a different instant.
    ///
    /// Install is **first-wins**: if an abandoned attempt does eventually
    /// succeed after a later retry already installed a session for this
    /// `session_id`, the late duplicate is killed and discarded (see the
    /// `Entry::Occupied` branch below) rather than overwriting the
    /// winning `HostedTerminal` or having both threads call
    /// `forward_updates` for the same id, which would interleave two
    /// different shells' output into one pane. `HostedTerminal` has no
    /// `Drop` impl -- it's a cheap, `Clone`-able handle, not an owner --
    /// so a discarded session's real child process and background
    /// threads are killed/signalled explicitly rather than relying on it
    /// going out of scope. One edge case needs no extra code, just
    /// awareness: if *every* attempt has already timed out and this
    /// method has reported the final error to the client, a late success
    /// still wins the (now-empty) entry and installs normally -- the pane
    /// saw an error, but the session is alive daemon-side and recoverable
    /// via Manage Sessions, which is an acceptable outcome.
    pub(crate) fn create(&self, session_id: Uuid, spec: TerminalSpawnSpec) -> Result<(), String> {
        if self.sessions.lock().unwrap().contains_key(&session_id) {
            // A create against an id that already runs degrades to attach
            // semantics: the caller's `subscribe` (installed before this
            // ran) already seeded the latest snapshot.
            return Ok(());
        }
        let cwd = self.resolve_cwd(&spec);

        const MAX_SPAWN_ATTEMPTS: u32 = 3;
        for attempt in 1..=MAX_SPAWN_ATTEMPTS {
            let host = self.clone();
            let attempt_spec = spec.clone();
            let attempt_cwd = cwd.clone();
            let (result_tx, result_rx) = crossbeam_channel::bounded(1);
            thread::spawn(move || {
                host.spawn_attempt(session_id, &attempt_spec, &attempt_cwd, result_tx)
            });

            match result_rx.recv_timeout(TERMINAL_SPAWN_TIMEOUT) {
                Ok(Ok(())) => return Ok(()),
                // A real spawn error (bad shell, permissions, ...), not a
                // hang -- retrying won't help, report it immediately. What
                // the JSONL wire delivered as a `TerminalUpdate::Error` is
                // the create call's own error result now.
                Ok(Err(error)) => return Err(error),
                Err(_timeout) => {
                    eprintln!(
                        "horizon-terminald: terminal spawn attempt {attempt}/\
                         {MAX_SPAWN_ATTEMPTS} for {session_id} did not report back within \
                         {TERMINAL_SPAWN_TIMEOUT:?}; retrying with a fresh attempt"
                    );
                }
            }
        }

        Err(format!(
            "terminal failed to start after {MAX_SPAWN_ATTEMPTS} attempts (this is rare; \
             retrying the command usually works)"
        ))
    }

    /// One of [`Self::create`]'s spawn attempts, run on its own thread: starts
    /// the session, installs it unless a duplicate has already won, and
    /// publishes its first cwd. The outcome goes to `result_tx`, and an
    /// attempt whose session a duplicate already occupies reports nothing --
    /// see the note on the occupied case below.
    fn spawn_attempt(
        &self,
        session_id: Uuid,
        spec: &TerminalSpawnSpec,
        cwd: &Path,
        result_tx: Sender<Result<(), String>>,
    ) {
        let (session, activity_rx, update_rx) = match spawn_terminal(session_id, spec, cwd) {
            Ok(spawned) => spawned,
            Err(error) => {
                let _ = result_tx.send(Err(error.to_string()));
                return;
            }
        };
        let pid = session.pid;
        if self.install_if_vacant(session_id, session) {
            let _ = result_tx.send(Ok(()));
            self.publish_cwd(
                session_id,
                pid.and_then(sample_cwd)
                    .unwrap_or_else(|| cwd.to_path_buf()),
            );
            self.forward_updates(session_id, activity_rx, update_rx);
        }
        // Occupied: a different attempt (an earlier one that timed out here
        // but finished late, or a fresh `create` for the same id that raced
        // this one) has already won -- `install_if_vacant` already killed and
        // discarded this duplicate, so there is nothing left to do with
        // `update_rx` but let it drop.
    }

    /// The first-wins decision [`Self::create`]'s spawn threads share: installs
    /// `session` for `session_id` and returns `true` if no session was
    /// already installed for that id, or discards `session` (killing its
    /// real child process and telling its background loop to shut down --
    /// see the note on `HostedTerminal` having no `Drop` impl) and returns
    /// `false` if one already was. The lock is held only long enough to
    /// decide; the losing session's teardown happens after releasing it.
    fn install_if_vacant(&self, session_id: Uuid, session: HostedTerminal) -> bool {
        let discarded = {
            let mut sessions = self.sessions.lock().unwrap();
            match sessions.entry(session_id) {
                Entry::Vacant(entry) => {
                    entry.insert(session);
                    None
                }
                Entry::Occupied(_) => Some(session),
            }
        };
        match discarded {
            None => true,
            Some(discarded) => {
                eprintln!(
                    "horizon-terminald: discarding a late duplicate terminal spawn for \
                     {session_id} (an earlier attempt already won)"
                );
                discarded.killer.hang_up();
                let _ = discarded.command_tx.send(TerminalCommand::Shutdown);
                false
            }
        }
    }

    fn resolve_cwd(&self, spec: &TerminalSpawnSpec) -> PathBuf {
        spec.spawn_source_session_id
            .and_then(|source| {
                self.sessions
                    .lock()
                    .unwrap()
                    .get(&source)
                    .and_then(|session| session.pid)
            })
            .and_then(sample_cwd)
            .unwrap_or_else(|| spec.fallback_cwd.clone())
    }

    /// Records `cwd` as `session_id`'s working directory and sends it as
    /// [`TerminalUpdate::WorkingDirectory`] when it differs from the last
    /// published value. A no-op for an unknown session.
    fn publish_cwd(&self, session_id: Uuid, cwd: PathBuf) {
        {
            let mut sessions = self.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return;
            };
            if session.cwd.as_ref() == Some(&cwd) {
                return;
            }
            session.cwd = Some(cwd.clone());
        }
        self.send_event(session_id, TerminalUpdate::WorkingDirectory(cwd));
    }

    /// Records what the program in `session_id` says of its own state and
    /// sends it as [`TerminalUpdate::ProgramStatus`] when it differs from
    /// what stands. A no-op for an unknown session.
    fn publish_program_status(&self, session_id: Uuid, status: Option<TerminalProgramStatus>) {
        {
            let mut sessions = self.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&session_id) else {
                return;
            };
            if session.program_status == status {
                return;
            }
            session.program_status = status.clone();
        }
        self.send_event(session_id, TerminalUpdate::ProgramStatus(status));
    }

    /// Reads `session_id`'s shell process cwd and publishes it if it changed.
    fn refresh_cwd(&self, session_id: Uuid) {
        let pid = self
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .and_then(|session| session.pid);
        if let Some(cwd) = pid.and_then(sample_cwd) {
            self.publish_cwd(session_id, cwd);
        }
    }

    /// Pushes one non-frame event to `session_id`'s subscriber, if any,
    /// dropping the subscriber entry when its bridge is gone.
    fn send_event(&self, session_id: Uuid, event: TerminalUpdate) {
        let mut subscribers = self.subscribers.lock().unwrap();
        if subscribers
            .get(&session_id)
            .is_some_and(|subscriber| subscriber.events.send(event).is_err())
        {
            subscribers.remove(&session_id);
        }
    }

    /// Removes the session from `sessions` and its subscriber from
    /// `subscribers`, delivering `Exited` to the subscriber's events bridge.
    /// Ordering matters (see `install_subscriber`'s doc): the session
    /// leaves `sessions` first, so a concurrent attach either sees it gone
    /// or is already installed when the exit is delivered — and delivery +
    /// removal happen under one `subscribers` guard so no install can slip
    /// between them and lose the exit.
    fn tear_down_session(&self, session_id: Uuid) {
        self.sessions.lock().unwrap().remove(&session_id);
        let mut subscribers = self.subscribers.lock().unwrap();
        if let Some(subscriber) = subscribers.remove(&session_id) {
            let _ = subscriber.events.send(TerminalUpdate::Exited);
        }
    }

    /// Fans the session loop's events out to the current subscriber.
    ///
    /// Each time the PTY writes (`activity_rx`) a [`CWD_SETTLE`] deadline is
    /// armed; when it passes with no further write, the shell's cwd is
    /// re-read ([`Self::refresh_cwd`]). With no write since the last read
    /// the deadline is disarmed, so an idle session costs no wakeups.
    fn forward_updates(
        &self,
        session_id: Uuid,
        activity_rx: Receiver<()>,
        update_rx: Receiver<TerminalUpdate>,
    ) {
        let host = self.clone();
        thread::spawn(move || {
            // Once a channel closes, park it on a `never()` receiver so the
            // select keeps servicing the other; the forwarder ends when the
            // events channel closes or delivers `Exited`.
            let mut activity_rx = activity_rx;
            let mut cwd_settle = crossbeam_channel::never();
            loop {
                crossbeam_channel::select! {
                    recv(cwd_settle) -> _ => {
                        cwd_settle = crossbeam_channel::never();
                        host.refresh_cwd(session_id);
                    }
                    recv(activity_rx) -> wrote => match wrote {
                        Ok(()) => cwd_settle = crossbeam_channel::after(CWD_SETTLE),
                        Err(_) => activity_rx = crossbeam_channel::never(),
                    },
                    recv(update_rx) -> update => {
                        let Ok(update) = update else {
                            // Given to the next image: not an exit.
                            if host.handing_over.load(Ordering::SeqCst) {
                                return;
                            }
                            // `update_rx` closed with no `Exited` — every
                            // `update_tx` is gone (the reader thread dropped
                            // its clone, the core thread dropped its own).
                            // The session is dead all the same: tear it down
                            // exactly as the `Exited` arm would, or the
                            // subscriber keeps a live sender and the bridge
                            // pump waits on a half-closed channel forever.
                            host.tear_down_session(session_id);
                            return;
                        };
                        match update {
                            TerminalUpdate::Exited => {
                                host.tear_down_session(session_id);
                                return;
                            }
                            TerminalUpdate::ProgramStatus(status) => {
                                host.publish_program_status(session_id, status);
                            }
                            other => host.send_event(session_id, other),
                        }
                    }
                }
            }
        });
    }
}

fn spawn_terminal(
    session_id: Uuid,
    spec: &TerminalSpawnSpec,
    cwd: &Path,
) -> anyhow::Result<(HostedTerminal, Receiver<()>, Receiver<TerminalUpdate>)> {
    let size = spec.initial_size.normalized();
    let mut env: Vec<(OsString, OsString)> = vec![("TERM".into(), (&spec.term).into())];
    // Pairs with the fixed `xterm-256color` TERM (see
    // `workspace/session_lifecycle.rs`'s `terminal_spawn_spec`, the shell
    // crate) so truecolor detection works
    // in tools that gate on COLORTERM rather than TERM alone -- only when
    // the inherited environment doesn't already set it, so an already
    // truecolor-aware launch environment (or an explicit override) is
    // never clobbered.
    if std::env::var_os("COLORTERM").is_none() {
        env.push(("COLORTERM".into(), "truecolor".into()));
    }
    // The terminal view follows OSC 8 hyperlinks and nothing else, and
    // programs that ask `supports-hyperlinks` (Claude Code among them)
    // write them only to a terminal they recognize by its environment;
    // this says so, unless the inherited environment already says
    // otherwise.
    if std::env::var_os("FORCE_HYPERLINK").is_none() {
        env.push(("FORCE_HYPERLINK".into(), "1".into()));
    }
    // `SHELL` names the shell this terminal runs, whatever the daemon's
    // own environment says: the daemon inherits the environment of
    // whatever started Horizon, which need not be the user's shell.
    env.push(("SHELL".into(), (&spec.shell).into()));
    env.push(("HORIZON_SOCKET".into(), (&spec.control_socket).into()));
    env.push(("HORIZON_SESSION_ID".into(), session_id.to_string().into()));
    let program = Program {
        path: &spec.shell,
        args: &spec.args,
        env,
        cwd,
    };
    let (pty, pid) = Pty::spawn(size, program)?;
    let options = TerminalCoreOptions {
        scrollback_lines: spec.scrollback_lines,
        color_scheme: spec.color_scheme,
    };
    start_session(pty, pid, Start::New { size, options })
}

/// How a session's core starts.
enum Start {
    New {
        size: TerminalSize,
        options: TerminalCoreOptions,
    },
    /// From a terminal the previous image handed over.
    Handed(HandedCore),
}

/// The threads a session runs on around its PTY: the reader, the core
/// loop, the writer.
fn start_session(
    pty: Pty,
    pid: u32,
    start: Start,
) -> anyhow::Result<(HostedTerminal, Receiver<()>, Receiver<TerminalUpdate>)> {
    let pty = Arc::new(pty);
    let killer: Arc<dyn HangUp> = Arc::new(Process(pid));
    let (mut reader, stop_reading) = pty.reader()?;
    let mut writer = pty.writer()?;

    let (command_tx, command_rx) = crossbeam_channel::unbounded();
    // That the PTY wrote: at most one waits, the rest are the same news.
    let (activity_tx, activity_rx) = crossbeam_channel::bounded(1);
    let (update_tx, update_rx) = crossbeam_channel::unbounded();
    let (pty_tx, pty_rx) = crossbeam_channel::unbounded();
    let (senders, receivers) = core_channels();
    let hand_over_tx = senders.hand_over_tx.clone();
    let (written_tx, written) = crossbeam_channel::bounded(1);

    // What the loop writes to the PTY: its answers, and a client's bytes.
    let (to_pty_tx, to_pty_rx) = crossbeam_channel::unbounded();
    let read_update_tx = update_tx.clone();
    thread::spawn(move || read_pty(&mut reader, Some(pid), pty_tx, activity_tx, read_update_tx));
    let core_pty = pty.clone();
    thread::spawn(move || match start {
        Start::New { size, options } => {
            run_terminal_core(size, options, pty_rx, receivers, to_pty_tx, update_tx);
        }
        Start::Handed(handed) => {
            // A state this build cannot read leaves an empty screen: the
            // program in front is asked to draw itself again.
            let came_across = move |read: bool| {
                if !read {
                    core_pty.ask_to_redraw();
                }
            };
            run_handed_terminal_core(handed, came_across, pty_rx, receivers, to_pty_tx, update_tx);
        }
    });
    let writer_killer = killer.clone();
    let writer_pty = pty.clone();
    thread::spawn(move || {
        run_writer(
            writer_pty,
            &mut writer,
            writer_killer,
            command_rx,
            to_pty_rx,
            senders,
            written_tx,
        );
    });

    Ok((
        HostedTerminal {
            command_tx,
            pid: Some(pid),
            killer,
            cwd: None,
            program_status: None,
            handing: Some(Handing {
                pty,
                stop_reading: Arc::new(stop_reading),
                hand_over_tx,
                written,
            }),
        },
        activity_rx,
        update_rx,
    ))
}

/// Pumps the PTY master's output into the session core, emitting
/// [`TerminalUpdate::Exited`] on every exit path so
/// [`TerminalHost::forward_updates`] can tear the session down, and reaping
/// the program (`child`) so it does not stay a zombie child of the daemon.
/// Every end except [`Reading::Stopped`] reaps -- a stop is the handover,
/// where the program goes on and is reaped by the image that takes the
/// terminal over (the handover is an `execve`, so the program stays this
/// daemon's child across it). The reap runs *after* `Exited` (and the
/// `Error`) is sent: a program that ignores its end signal can keep the
/// blocking `waitpid` waiting, and the session must not wait on it.
///
/// All three `read` outcomes must deliver `Exited`: the clean EOF (`Ok(0)`)
/// and the error arm already do, and the `Ok(n > 0)` arm must too. When the
/// core loop owning `pty_rx` tears down first — a `Shutdown` reached
/// `run_writer`, which killed the child and dropped the `CoreSenders`,
/// ending `run_terminal_core` and thus `pty_rx` — the next read can still
/// return bytes buffered in the PTY, so `pty_tx.send` fails. Without an
/// `Exited` here that path returns silently; `update_rx` then closes with
/// no `Exited` ever sent, leaving the subscriber on a live-but-silent
/// channel forever (the pane never learns the session ended).
/// [`TerminalHost::forward_updates`] mirrors the same teardown on its
/// channel-close arm, so even a missed `Exited` still reaps the session
/// and subscriber — hence both fixes.
/// What [`read_pty`] reads: a PTY, or a test's bytes.
trait Source {
    fn next(&mut self, buf: &mut [u8]) -> io::Result<Reading>;
}

impl Source for PtyReader {
    fn next(&mut self, buf: &mut [u8]) -> io::Result<Reading> {
        self.read(buf)
    }
}

fn read_pty(
    reader: &mut impl Source,
    child: Option<u32>,
    pty_tx: Sender<Vec<u8>>,
    activity_tx: Sender<()>,
    update_tx: Sender<TerminalUpdate>,
) {
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        match reader.next(&mut buffer) {
            Ok(Reading::End) => {
                let _ = update_tx.send(TerminalUpdate::Exited);
                if let Some(pid) = child {
                    pty::reap(pid);
                }
                return;
            }
            // Handed to the next image: the session goes on there.
            Ok(Reading::Stopped) => return,
            Ok(Reading::Bytes(read)) => {
                if pty_tx.send(buffer[..read].to_vec()).is_err() {
                    // The core loop (which owns `pty_rx`) is gone — the
                    // session is tearing down. Emit `Exited` like the EOF
                    // and error arms so `forward_updates` learns the
                    // session ended instead of waiting on a half-closed
                    // channel forever. The program is being shut down, not
                    // ended yet: the reap after it blocks the reader until
                    // the program is gone, which is fine -- nothing after
                    // `Exited` is left to do.
                    let _ = update_tx.send(TerminalUpdate::Exited);
                    if let Some(pid) = child {
                        pty::reap(pid);
                    }
                    return;
                }
                let _ = activity_tx.try_send(());
            }
            Err(error) => {
                let _ = update_tx.send(TerminalUpdate::Error(error.to_string()));
                let _ = update_tx.send(TerminalUpdate::Exited);
                if let Some(pid) = child {
                    pty::reap(pid);
                }
                return;
            }
        }
    }
}

fn run_writer(
    master: Arc<Pty>,
    writer: &mut dyn Write,
    killer: Arc<dyn HangUp>,
    command_rx: Receiver<TerminalCommand>,
    written: Receiver<Vec<u8>>,
    senders: CoreSenders,
    all_written: Sender<()>,
) {
    let CoreSenders {
        resize_tx,
        input_tx,
        color_scheme_tx,
        stream_tx,
        hand_over_tx: _,
    } = senders;
    let mut last_size = None;
    // (Once the loop is gone, nothing more is written; a command is still
    // heard, a shutdown above all.)
    let mut written = written;
    loop {
        crossbeam_channel::select! {
            recv(written) -> bytes => match bytes {
                Ok(bytes) => {
                    let _ = writer.write_all(&bytes);
                    let _ = writer.flush();
                }
                Err(_) => {
                    // The loop has ended, and all it gave is written.
                    let _ = all_written.try_send(());
                    written = crossbeam_channel::never();
                }
            },
            recv(command_rx) -> command => {
                let Ok(command) = command else {
                    return;
                };
                match command {
                    // Through the loop, which writes it after what the PTY
                    // has asked is answered.
                    TerminalCommand::Input(bytes) => {
                        let _ = input_tx.send(bytes);
                    }
                    TerminalCommand::Resize(size) => {
                        let size = size.normalized();
                        if last_size != Some(size) {
                            last_size = Some(size);
                            let _ = master.resize(size);
                        }
                        let _ = resize_tx.send(size);
                    }
                    TerminalCommand::SetColorScheme(scheme) => {
                        let _ = color_scheme_tx.send(scheme);
                    }
                    TerminalCommand::WantState => {
                        let _ = stream_tx.send(StreamCommand::Want);
                    }
                    TerminalCommand::StopState => {
                        let _ = stream_tx.send(StreamCommand::Stop);
                    }
                    TerminalCommand::OutputTaken(bytes) => {
                        let _ = stream_tx.send(StreamCommand::Taken(bytes));
                    }
                    TerminalCommand::Shutdown => {
                        killer.hang_up();
                        return;
                    }
                }
            }
        }
    }
}

fn sample_cwd(pid: u32) -> Option<PathBuf> {
    let sysinfo_pid = Pid::from_u32(pid);
    // sysinfo 0.40 made the constructors fallible (`Error`), so a system
    // whose platform probes fail simply yields no sample, like a pid that
    // has already exited.
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[sysinfo_pid]),
        false,
        ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
    );
    system
        .process(sysinfo_pid)
        .and_then(|process| process.cwd())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A no-op `HangUp` standing in for a real program's -- these tests
    /// exercise `TerminalHost::install_if_vacant`'s first-wins *decision*
    /// (the seam this whole fix is about), not a real PTY spawn, so a real
    /// program is unnecessary weight; `killed` just records whether
    /// `hang_up` was ever called.
    #[derive(Debug, Clone)]
    struct FakeKiller {
        killed: Arc<AtomicBool>,
    }

    impl HangUp for FakeKiller {
        fn hang_up(&self) {
            self.killed.store(true, Ordering::SeqCst);
        }
    }

    /// A `HostedTerminal` with a fake killer and its own command channel,
    /// plus handles to observe both -- everything `install_if_vacant`
    /// needs to decide with and, on the losing path, tear down.
    fn fake_session() -> (HostedTerminal, Receiver<TerminalCommand>, Arc<AtomicBool>) {
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let killed = Arc::new(AtomicBool::new(false));
        let killer = FakeKiller {
            killed: killed.clone(),
        };
        let session = HostedTerminal {
            command_tx,
            pid: None,
            killer: Arc::new(killer),
            cwd: None,
            program_status: None,
            handing: None,
        };
        (session, command_rx, killed)
    }

    #[test]
    fn a_failed_create_cannot_remove_a_newer_subscription() {
        let host = TerminalHost::new();
        let id = Uuid::new_v4();
        let old = host.subscribe_for_create(id);
        let mut current = host.subscribe_for_create(id);
        host.unsubscribe(id, &old);
        host.send_event(id, TerminalUpdate::Error("current diagnostic".into()));
        std::assert_matches!(
            current.events.try_recv().unwrap(), TerminalUpdate::Error(message) if message == "current diagnostic"
        );
    }

    #[test]
    fn a_failed_attach_preserves_the_subscription_of_a_starting_terminal() {
        let host = TerminalHost::new();
        let id = Uuid::new_v4();
        let mut creating = host.subscribe_for_create(id);
        assert!(host.attach_subscribe(id).is_none());
        host.send_event(id, TerminalUpdate::Error("spawn diagnostic".into()));
        std::assert_matches!(
            creating.events.try_recv().unwrap(), TerminalUpdate::Error(message) if message == "spawn diagnostic"
        );
    }

    #[test]
    fn a_cwd_is_published_on_change_and_not_on_repeat() {
        let host = TerminalHost::new();
        let id = Uuid::new_v4();
        let (session, _command_rx, _killed) = fake_session();
        assert!(host.install_if_vacant(id, session));
        let mut channels = host.attach_subscribe(id).expect("live session");

        host.publish_cwd(id, PathBuf::from("/work/a"));
        host.publish_cwd(id, PathBuf::from("/work/a"));
        host.publish_cwd(id, PathBuf::from("/work/b"));

        assert_eq!(
            channels.events.try_recv(),
            Ok(TerminalUpdate::WorkingDirectory("/work/a".into()))
        );
        assert_eq!(
            channels.events.try_recv(),
            Ok(TerminalUpdate::WorkingDirectory("/work/b".into()))
        );
        assert!(channels.events.try_recv().is_err());
    }

    #[test]
    fn a_fresh_subscriber_first_receives_the_current_cwd() {
        let host = TerminalHost::new();
        let id = Uuid::new_v4();
        let (session, _command_rx, _killed) = fake_session();
        assert!(host.install_if_vacant(id, session));

        let mut before = host.attach_subscribe(id).expect("live session");
        assert!(
            before.events.try_recv().is_err(),
            "no cwd is known yet, so nothing is sent on attach"
        );

        host.publish_cwd(id, PathBuf::from("/work/repo"));
        let mut reattached = host.attach_subscribe(id).expect("live session");
        assert_eq!(
            reattached.events.try_recv(),
            Ok(TerminalUpdate::WorkingDirectory("/work/repo".into()))
        );
        assert!(reattached.events.try_recv().is_err());
    }

    #[test]
    fn a_programs_status_is_published_on_change_and_stands_for_a_fresh_subscriber() {
        let host = TerminalHost::new();
        let id = Uuid::new_v4();
        let (session, _command_rx, _killed) = fake_session();
        assert!(host.install_if_vacant(id, session));
        let blocked = TerminalProgramStatus {
            state: horizon_terminal_core::ProgramState::Blocked,
            blocked_on: None,
            app: Some("claude-code".into()),
            message: None,
        };

        let mut first = host.attach_subscribe(id).expect("live session");
        host.publish_program_status(id, Some(blocked.clone()));
        host.publish_program_status(id, Some(blocked.clone()));
        assert_eq!(
            first.events.try_recv(),
            Ok(TerminalUpdate::ProgramStatus(Some(blocked.clone())))
        );
        assert!(first.events.try_recv().is_err(), "a repeat is not sent");

        let mut reattached = host.attach_subscribe(id).expect("live session");
        assert_eq!(
            reattached.events.try_recv(),
            Ok(TerminalUpdate::ProgramStatus(Some(blocked)))
        );

        // Taken back, it is told once and no longer stands.
        host.publish_program_status(id, None);
        assert_eq!(
            reattached.events.try_recv(),
            Ok(TerminalUpdate::ProgramStatus(None))
        );
        let mut later = host.attach_subscribe(id).expect("live session");
        assert!(later.events.try_recv().is_err());
    }

    #[test]
    fn install_if_vacant_installs_the_first_session_for_a_fresh_id() {
        let host = TerminalHost::new();
        let session_id = Uuid::new_v4();
        let (session, _command_rx, killed) = fake_session();

        assert!(host.install_if_vacant(session_id, session));

        assert!(host.sessions.lock().unwrap().contains_key(&session_id));
        assert!(
            !killed.load(Ordering::SeqCst),
            "the only (winning) attempt must not be killed"
        );
    }

    /// The race the review comment on this fix called out: a slow-but-not-
    /// wedged attempt (`create`'s abandoned retry) can finish after a
    /// faster retry already installed a session for the same id. The late
    /// arrival must lose, not overwrite the live session or get its
    /// `forward_updates` loop started (which would interleave two shells'
    /// output into one pane).
    #[test]
    fn install_if_vacant_discards_and_kills_a_late_duplicate() {
        let host = TerminalHost::new();
        let session_id = Uuid::new_v4();
        let (winner, _winner_command_rx, winner_killed) = fake_session();
        let (loser, loser_command_rx, loser_killed) = fake_session();

        assert!(host.install_if_vacant(session_id, winner));
        assert!(!host.install_if_vacant(session_id, loser));

        assert!(
            !winner_killed.load(Ordering::SeqCst),
            "the winning session must survive"
        );
        assert!(
            loser_killed.load(Ordering::SeqCst),
            "the losing session's real process must be killed, not just dropped"
        );
        assert_eq!(
            loser_command_rx.try_recv(),
            Ok(TerminalCommand::Shutdown),
            "the losing session's background loop must be told to shut down"
        );
    }

    /// The lost-`Exited` window: the core loop owning `pty_rx` is already
    /// gone, but the PTY still has unread bytes, so `read` returns
    /// `Ok(n > 0)` and `pty_tx.send` fails. The arm must still deliver
    /// `Exited` before returning — otherwise `forward_updates` learns the
    /// session ended only from the channel close, and the pane that
    /// expected an `Exited` hangs.
    #[test]
    fn read_pty_emits_exited_when_pty_receiver_is_gone_mid_read() {
        let (pty_tx, pty_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
        let (update_tx, update_rx) = crossbeam_channel::unbounded::<TerminalUpdate>();
        // The core loop that owns the receiving half is gone.
        drop(pty_rx);

        // One buffered byte makes the first `read` return `Ok(1)` (not the
        // `Ok(0)` EOF arm), so the send-failure path is the one exercised.
        struct Bytes(std::io::Cursor<Vec<u8>>);
        impl Source for Bytes {
            fn next(&mut self, buf: &mut [u8]) -> io::Result<Reading> {
                use std::io::Read;
                Ok(match self.0.read(buf)? {
                    0 => Reading::End,
                    read => Reading::Bytes(read),
                })
            }
        }
        let mut reader = Bytes(std::io::Cursor::new(vec![b'x'; 1]));
        let (activity_tx, _activity_rx) = crossbeam_channel::bounded(1);
        read_pty(&mut reader, None, pty_tx, activity_tx, update_tx);

        assert_eq!(update_rx.try_recv(), Ok(TerminalUpdate::Exited));
        // Nothing else is queued, and the sender is gone.
        assert!(update_rx.try_recv().is_err());
    }

    /// A program that ends while its PTY is read leaves no zombie: the
    /// reading's end reaps the child. A real `sh -c 'exit 0'` child (no PTY
    /// needed — `reap` waits on a pid, whatever its parent's other handles)
    /// is given to `read_pty` as the session's program; once the reading has
    /// ended, the pid must be gone from `/proc`.
    #[test]
    #[expect(
        clippy::zombie_processes,
        reason = "the child is deliberately not waited on here: `read_pty`'s reap is what the test asserts"
    )]
    fn read_pty_reaps_the_program_when_the_reading_ends() {
        let child = std::process::Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("a program to end");
        let pid = child.id();

        struct Ended;
        impl Source for Ended {
            fn next(&mut self, _buf: &mut [u8]) -> io::Result<Reading> {
                Ok(Reading::End)
            }
        }
        let mut reader = Ended;
        let (pty_tx, _pty_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
        let (activity_tx, _activity_rx) = crossbeam_channel::bounded(1);
        let (update_tx, update_rx) = crossbeam_channel::unbounded::<TerminalUpdate>();
        read_pty(&mut reader, Some(pid), pty_tx, activity_tx, update_tx);

        assert_eq!(update_rx.try_recv(), Ok(TerminalUpdate::Exited));
        let gone = !Path::new(&format!("/proc/{pid}")).exists();
        assert!(
            gone,
            "pid {pid} still has a /proc entry: the program was not reaped"
        );
    }

    /// `update_rx` can close with no `Exited` ever sent (the reader arm
    /// above is the fix that prevents it, but the close arm must still be
    /// safe). When it does, the disconnect arm must reap the session and
    /// the subscriber just like the explicit `Exited` arm — otherwise the
    /// subscriber keeps a live sender and the bridge pump waits on a
    /// half-closed channel forever.
    #[tokio::test]
    async fn forward_updates_reaps_session_and_subscriber_when_update_channel_closes() {
        let host = TerminalHost::new();
        let session_id = Uuid::new_v4();

        let (session, _command_rx, _killed) = fake_session();
        assert!(host.install_if_vacant(session_id, session));
        let channels = host.attach_subscribe(session_id).expect("live session");
        let mut events = channels.events;

        // Empty, already-closed activity channel; the update channel is the
        // one whose close drives the teardown arm.
        let (_, activity_rx) = crossbeam_channel::unbounded::<()>();
        let (update_tx, update_rx) = crossbeam_channel::unbounded::<TerminalUpdate>();
        host.forward_updates(session_id, activity_rx, update_rx);

        // Close the update channel without ever sending `Exited`.
        drop(update_tx);

        // The forwarder thread reaps asynchronously; poll until both maps
        // no longer carry the session (bounded so a regression fails
        // instead of hanging the suite).
        let mut reaped = false;
        for _ in 0..200 {
            if !host.sessions.lock().unwrap().contains_key(&session_id)
                && !host.subscribers.lock().unwrap().contains_key(&session_id)
            {
                reaped = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            reaped,
            "the session and subscriber must be removed when the update channel closes without Exited"
        );

        // The teardown also delivers `Exited` to the subscriber's events
        // bridge, so a pane waiting on it sees the exit rather than
        // hanging forever.
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), events.recv())
                .await
                .expect("Exited must be delivered promptly"),
            Some(TerminalUpdate::Exited)
        );
    }
}
