//! What one terminal session runs on: the PTY's program, and the three
//! threads around it — the reader, the core loop, and the writer.
//!
//! [`crate::terminal`] owns which sessions exist and who is attached to
//! them; this module owns how a session starts and the threads it then runs.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Receiver, Sender};
use horizon_terminal_core::{
    CoreSenders, HandedCore, StreamCommand, TerminalCommand, TerminalCoreOptions, TerminalSize,
    TerminalSpawnSpec, TerminalUpdate, core_channels, run_handed_terminal_core, run_terminal_core,
};
use uuid::Uuid;

use crate::pty::{self, Program, Pty, PtyReader, Reading};
use crate::terminal::{Handing, HangUp, HostedTerminal, Process};

/// Starts a program in a new PTY of `spec`'s size, in `cwd`, and the threads
/// that serve it.
pub(crate) fn spawn_terminal(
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
pub(crate) enum Start {
    New {
        size: TerminalSize,
        options: TerminalCoreOptions,
    },
    /// From a terminal the previous image handed over.
    Handed(HandedCore),
}

/// The threads a session runs on around its PTY: the reader, the core
/// loop, the writer.
pub(crate) fn start_session(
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

/// What [`read_pty`] reads: a PTY, or a test's bytes.
trait Source {
    fn next(&mut self, buf: &mut [u8]) -> io::Result<Reading>;
}

impl Source for PtyReader {
    fn next(&mut self, buf: &mut [u8]) -> io::Result<Reading> {
        self.read(buf)
    }
}

/// Pumps the PTY master's output into the session core until the reading
/// ends, then emits [`TerminalUpdate::Exited`] and reaps the program
/// (`child`) so it does not stay a zombie child of the daemon.
///
/// Every end but [`Reading::Stopped`] delivers `Exited` and reaps:
/// [`crate::terminal::TerminalHost::forward_updates`] tears the session down
/// on it, and without it `update_rx` would close with no exit ever sent,
/// leaving the subscriber on a live-but-silent channel. A stop is the
/// handover: the program goes on, and is reaped by the image that takes the
/// terminal over (the handover is an `execve`, so the program stays this
/// daemon's child across it).
///
/// The reap runs after `Exited` (and the `Error`) is sent: a program that
/// ignores its end signal can keep the blocking `waitpid` waiting, and the
/// session must not wait on it.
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
            Ok(Reading::Bytes(read)) => {
                if pty_tx.send(buffer[..read].to_vec()).is_ok() {
                    let _ = activity_tx.try_send(());
                    continue;
                }
                // The core loop, which owns `pty_rx`, is gone: the session
                // is tearing down. The end is delivered as on every other
                // path; the reap that follows blocks until the program is
                // gone, and nothing is left to do after it.
            }
            // Handed to the next image: the session goes on there.
            Ok(Reading::Stopped) => return,
            Ok(Reading::End) => {}
            Err(error) => {
                let _ = update_tx.send(TerminalUpdate::Error(error.to_string()));
            }
        }
        let _ = update_tx.send(TerminalUpdate::Exited);
        if let Some(pid) = child {
            pty::reap(pid);
        }
        return;
    }
}

/// Writes what the session's core gives the PTY, and routes a client's
/// commands to the core loop, the PTY's size, or the program's end.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
