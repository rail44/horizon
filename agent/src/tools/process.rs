//! A command `bash` started: its process group, its output read on tasks of
//! their own (kept in memory, or written to a file once the command is a
//! background job), and what keeps its containment alive while it runs.

use std::any::Any;
use std::fs::File;
use std::io::Write;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// How long the output of a command whose shell has ended is read for
/// still: what the shell left running may hold the output open.
pub(super) const DRAIN: Duration = Duration::from_millis(500);
/// How much of a file-backed output is kept in memory, from its end.
const TAIL_BYTES: usize = 64 * 1024;

/// A started command.
pub(super) struct Process {
    pub(super) child: Child,
    /// The process group the command leads.
    pub(super) group: Option<u32>,
    /// The command's own output (its stderr is folded into it).
    pub(super) out: Collected,
    /// What the containment runtime says of the run.
    pub(super) err: Collected,
    pub(super) sandboxed: bool,
    /// What the containment needs for as long as the command runs.
    pub(super) _keep_alive: Box<dyn Any + Send + Sync>,
}

impl Process {
    /// Whether a process of the command's group is still running.
    pub(super) fn group_alive(&self) -> bool {
        signal_group(self.group, 0)
    }

    /// Ends every process of the command's group at once.
    pub(super) fn kill(&self) {
        kill_group(self.group);
    }

    /// Asks the command's group to end, and ends it after `grace`; how the
    /// command ended.
    pub(super) async fn terminate(&mut self, grace: Duration) -> std::io::Result<ExitStatus> {
        #[cfg(unix)]
        signal_group(self.group, libc::SIGTERM);
        tokio::select! {
            status = self.child.wait() => {
                self.kill();
                status
            }
            () = tokio::time::sleep(grace) => {
                self.kill();
                self.child.wait().await
            }
        }
    }

    /// Waits up to [`DRAIN`] for both pipes to close; whether they did.
    pub(super) async fn drain(&self) -> bool {
        let deadline = tokio::time::Instant::now() + DRAIN;
        while !(self.out.done() && self.err.done()) {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        true
    }
}

/// Ends every process of `group` at once.
pub(super) fn kill_group(group: Option<u32>) {
    #[cfg(unix)]
    signal_group(group, libc::SIGKILL);
    #[cfg(not(unix))]
    let _ = group;
}

/// Sends `signal` to `group` (0 only checks it has a process); whether it
/// reached one.
fn signal_group(group: Option<u32>, signal: i32) -> bool {
    #[cfg(unix)]
    if let Some(group) = group.and_then(|group| i32::try_from(group).ok()) {
        // SAFETY: a signal to the process group the command leads.
        return unsafe { libc::killpg(group, signal) } == 0;
    }
    let _ = (group, signal);
    false
}

/// Where a pipe's bytes go.
#[derive(Default)]
struct Sink {
    /// The bytes read, or, once they go to a file, the last of them.
    bytes: Vec<u8>,
    file: Option<File>,
    /// The bytes written to the file.
    written: u64,
    /// The size at which the file is full, and what is told when it is.
    limit: Option<(u64, Arc<Notify>)>,
}

impl Sink {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        let Some(file) = &mut self.file else {
            return;
        };
        // A write that fails leaves the file short; the tail is still kept.
        let _ = file.write_all(chunk);
        self.written += chunk.len() as u64;
        if self.bytes.len() > TAIL_BYTES {
            let cut = self.bytes.len() - TAIL_BYTES;
            self.bytes.drain(..cut);
        }
        if let Some((limit, full)) = &self.limit
            && self.written >= *limit
        {
            full.notify_one();
        }
    }
}

/// A pipe's bytes, read on a task of their own into a sink that keeps what
/// was read when the reading is given up.
pub(super) struct Collected {
    sink: Arc<Mutex<Sink>>,
    reader: JoinHandle<()>,
}

impl Collected {
    pub(super) fn start(mut pipe: impl AsyncRead + Unpin + Send + 'static) -> Self {
        let sink = Arc::<Mutex<Sink>>::default();
        let into = sink.clone();
        let reader = tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            while let Ok(read @ 1..) = pipe.read(&mut chunk).await {
                (into.lock().unwrap_or_else(PoisonError::into_inner)).push(&chunk[..read]);
            }
        });
        Self { sink, reader }
    }

    fn sink(&self) -> std::sync::MutexGuard<'_, Sink> {
        self.sink.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn done(&self) -> bool {
        self.reader.is_finished()
    }

    /// What was read (the last of it, once it goes to a file); the reading
    /// stops.
    pub(super) fn take(self) -> Vec<u8> {
        self.reader.abort();
        std::mem::take(&mut self.sink().bytes)
    }

    /// What was read so far (the last of it, once it goes to a file).
    pub(super) fn read_so_far(&self) -> Vec<u8> {
        self.sink().bytes.clone()
    }

    /// From now on the bytes go to `file`, what was read before included,
    /// and only the last of them are kept here; `full` is told once `limit`
    /// bytes were written.
    pub(super) fn to_file(
        &self,
        mut file: File,
        limit: u64,
        full: Arc<Notify>,
    ) -> std::io::Result<()> {
        let mut sink = self.sink();
        file.write_all(&sink.bytes)?;
        sink.written = sink.bytes.len() as u64;
        sink.file = Some(file);
        sink.limit = Some((limit, full));
        if sink.bytes.len() > TAIL_BYTES {
            let cut = sink.bytes.len() - TAIL_BYTES;
            sink.bytes.drain(..cut);
        }
        Ok(())
    }
}
