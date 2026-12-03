//! `bash`: a shell command in the session's working directory, contained by
//! the sandbox runtime unless it asks (and was approved) to run on the host
//! or no runtime can contain it, in the foreground with a timeout, its
//! output capped. Cancelling the call ends the command's process group.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use horizon_sandbox::runtime::Containment;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::input::Bash;
use super::output::{BashOutput, BashTermination, Response};
use super::place::Place;
use super::worktree::{self, GitDirs};

/// The most characters of output a call shows.
const OUTPUT_CAP_CHARS: usize = 30_000;
/// How a capped output divides between its head and its tail.
const HEAD_SHARE: (usize, usize) = (1, 3);
#[cfg(unix)]
const NICE_LEVEL: i32 = 10;
/// How long the output of a command whose shell has ended is read for
/// still: what the shell left running may hold the output open.
const DRAIN: Duration = Duration::from_millis(500);
/// What a call is told when its command left processes running.
const LEFT_RUNNING: &str = "The command left processes running after its shell exited; they \
    were stopped. To keep a command running (a server, a watcher), call `bash` with \
    `run_in_background`.";

/// Variables a parent Git process may export that would send the command
/// to another repository than the workspace's.
pub(super) const GIT_ROUTING: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// Whether a call with `input` runs in the sandbox.
pub(crate) fn contained(place: &Place, input: &Bash) -> bool {
    // A session that writes nowhere does not leave the sandbox.
    (!input.outside_sandbox || place.writes_nowhere()) && place.sandbox().probe().is_ok()
}

/// What one contained call may do: write the workspace (its `.git` pointer
/// file, hooks and config excepted) and the project's granted trees, reach
/// the granted hosts and the call's own, and keep files in the session's
/// temporary directory.
pub(crate) fn containment(place: &Place, input: &Bash) -> Containment {
    let root = place.root();
    // A session that writes only its temporary directory writes nothing
    // else. A primary checkout no person let the session write is not
    // written, its metadata included; the granted trees still are.
    let temp_only = place.writes_only_temp();
    let writes_root = !place.primary_read_only() && !temp_only;
    let mut containment = Containment {
        writable: if writes_root {
            vec![root.to_path_buf()]
        } else {
            Vec::new()
        },
        ..Containment::default()
    };
    // The repository's hooks and configuration stay as they are. A linked
    // worktree's metadata is in the repository's common directory, outside
    // the worktree: it is written there.
    let protected = |dir: &Path| {
        ["hooks", "config"]
            .map(|part| dir.join(part))
            .into_iter()
            .filter(|path| path.exists())
    };
    match worktree::git_dirs(root) {
        Some(GitDirs::Primary { dot_git }) if writes_root && dot_git.starts_with(root) => {
            containment.read_only.extend(protected(&dot_git));
        }
        Some(GitDirs::Linked { dot_git, common }) => {
            if writes_root && dot_git.starts_with(root) {
                containment.read_only.push(dot_git);
            }
            containment.read_only.extend(protected(&common));
            if !temp_only {
                containment.writable.push(common);
            }
        }
        _ => {}
    }
    if !temp_only {
        containment
            .writable
            .extend(place.grants().trees.iter().cloned());
    }
    containment.domains = place.grants().domains.clone();
    containment.domains.extend(place.allowed_hosts());
    for domain in &input.domains {
        if !containment.domains.contains(domain) {
            containment.domains.push(domain.clone());
        }
    }
    containment.temp_dir = place.temp_dir();
    containment
}

/// What a call sandboxed in a primary checkout no person let the session
/// write is told, beside its output.
const READ_ONLY_CHECKOUT: &str = "This is the repository's primary checkout, which the sandbox \
    does not write until a person allows it: writes in it fail. Enter a worktree of your own \
    with worktree_enter when the person or the project's instructions ask for one, or write \
    with fs_write/fs_edit, which ask.";

/// What a call sandboxed in the read-only mode is told, beside its output.
const READ_ONLY_MODE: &str = "The session is in the read-only mode: the sandbox writes only \
    the session's temporary directory, and writes elsewhere fail. A person can change the mode.";

/// Runs `input` in `place`, contained unless it asks not to be.
pub(crate) async fn run(place: &Place, input: &Bash, cancel: &CancellationToken) -> Response {
    let contained = contained(place, input);
    let mode = contained && place.read_only();
    let checkout = contained && !mode && place.primary_read_only();
    let response = execute(place, input, cancel).await;
    if !(mode || checkout) {
        return response;
    }
    response.map_body(|body| {
        if mode {
            body["read_only_mode"] = serde_json::Value::from(READ_ONLY_MODE);
        } else {
            body["primary_checkout"] = serde_json::Value::from(READ_ONLY_CHECKOUT);
        }
    })
}

async fn execute(place: &Place, input: &Bash, cancel: &CancellationToken) -> Response {
    let script = format!("{{ {}\n}} 2>&1\n", input.command);
    let sandboxed = contained(place, input);
    let (mut command, _keep_alive) = if sandboxed {
        let scratch = std::env::temp_dir().join("horizon-sandbox");
        let prepared = std::fs::create_dir_all(&scratch)
            .map_err(|cause| cause.to_string())
            .and_then(|()| {
                (place.sandbox())
                    .contain(&script, &containment(place, input), &scratch)
                    .map_err(|cause| cause.to_string())
            });
        match prepared {
            Ok(contained) => (Command::from(contained.command), contained.keep_alive),
            Err(cause) => {
                return infrastructure(&format!(
                    "the sandbox could not prepare this call: {cause}"
                ));
            }
        }
    } else {
        let mut command = Command::new("bash");
        command.arg("-c").arg(&script);
        (command, Vec::new())
    };
    prepare(&mut command, place.root(), sandboxed);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(cause) if sandboxed => {
            return infrastructure(&format!("the sandbox did not start: {cause}"));
        }
        Err(cause) => return failed(&format!("failed to start bash: {cause}"), None, false),
    };
    let group = child.id();
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return failed("failed to start bash: no output pipes", None, sandboxed);
    };
    let out = Collected::start(stdout);
    let err = Collected::start(stderr);
    let timeout = Duration::from_secs(input.timeout_secs());
    let ended = tokio::select! {
        status = child.wait() => Ended::Status(status),
        () = tokio::time::sleep(timeout) => Ended::TimedOut,
        () = cancel.cancelled() => Ended::Cancelled,
    };
    let mut left_running = false;
    if matches!(ended, Ended::Status(_)) {
        // The shell is gone; what it started in the background may still
        // hold the output open, and is not this call's to keep.
        let drained = drain(&out, &err).await;
        left_running = group_alive(group);
        if left_running {
            kill_group(group);
        }
        if !drained {
            drain(&out, &err).await;
        }
    } else {
        kill_group(group);
        let _ = child.wait().await;
        drain(&out, &err).await;
    }
    let raw_out = out.take();
    let raw_err = err.take();
    let mut shown = String::from_utf8_lossy(&raw_out).into_owned();
    let runtime_lines = String::from_utf8_lossy(&raw_err);
    let refused_hosts = match sandboxed {
        true => place.sandbox().refused_hosts(&runtime_lines),
        false => Vec::new(),
    };
    fold_lines(&runtime_lines, &mut shown);
    let mut response = match ended {
        Ended::Status(Ok(status)) => exited(status, &shown, place, sandboxed),
        Ended::Status(Err(cause)) => failed(
            &format!("failed to wait for bash: {cause}"),
            Some((&shown, place)),
            sandboxed,
        ),
        Ended::TimedOut => ended_by(
            BashTermination::TimedOut {
                timeout_secs: timeout.as_secs(),
            },
            &format!(
                "bash command timed out after {}s and was killed",
                timeout.as_secs()
            ),
            &shown,
            place,
            sandboxed,
        ),
        Ended::Cancelled => ended_by(
            BashTermination::Terminated,
            "bash command was cancelled",
            &shown,
            place,
            sandboxed,
        ),
    };
    if !refused_hosts.is_empty() {
        response = with_refused_hosts(response, refused_hosts);
    }
    if left_running {
        response = response.map_body(|body| {
            body["left_running"] = serde_json::Value::from(LEFT_RUNNING);
        });
    }
    response
}

/// A pipe's bytes, read on a task of their own into a buffer that keeps
/// what was read when the reading is given up.
struct Collected {
    bytes: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Collected {
    fn start(mut pipe: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Self {
        let bytes = std::sync::Arc::<std::sync::Mutex<Vec<u8>>>::default();
        let sink = bytes.clone();
        let reader = tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            while let Ok(read @ 1..) = pipe.read(&mut chunk).await {
                (sink
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner))
                .extend_from_slice(&chunk[..read]);
            }
        });
        Self { bytes, reader }
    }

    fn done(&self) -> bool {
        self.reader.is_finished()
    }

    /// What was read; the reading stops.
    fn take(self) -> Vec<u8> {
        self.reader.abort();
        std::mem::take(
            &mut *self
                .bytes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

/// Waits up to [`DRAIN`] for both pipes to close; whether they did.
async fn drain(out: &Collected, err: &Collected) -> bool {
    let deadline = tokio::time::Instant::now() + DRAIN;
    while !(out.done() && err.done()) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// Whether a process of `group` is still running.
fn group_alive(group: Option<u32>) -> bool {
    #[cfg(unix)]
    if let Some(group) = group.and_then(|group| i32::try_from(group).ok()) {
        // SAFETY: signal 0 only checks that the group has a process.
        return unsafe { libc::killpg(group, 0) } == 0;
    }
    let _ = group;
    false
}

enum Ended {
    Status(std::io::Result<ExitStatus>),
    TimedOut,
    Cancelled,
}

fn prepare(command: &mut Command, cwd: &Path, sandboxed: bool) {
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    oi_kit_agent::subprocess::configure_subprocess(command);
    for key in GIT_ROUTING {
        command.env_remove(key);
    }
    // Read-only Git commands such as `status` would otherwise refresh the
    // index on the side.
    command.env("GIT_OPTIONAL_LOCKS", "0");
    if sandboxed {
        // Housekeeping Git would start in the background writes where the
        // sandbox does not let it.
        for (index, (key, value)) in [("gc.auto", "0"), ("maintenance.auto", "false")]
            .into_iter()
            .enumerate()
        {
            command
                .env(format!("GIT_CONFIG_KEY_{index}"), key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        command.env("GIT_CONFIG_COUNT", "2");
    }
    #[cfg(unix)]
    // SAFETY: `setpriority` is a plain syscall, safe between fork and exec;
    // a host that refuses it leaves the command at its own priority.
    unsafe {
        command.pre_exec(|| {
            let _ = libc::setpriority(libc::PRIO_PROCESS, 0, NICE_LEVEL);
            Ok(())
        });
    }
}

fn kill_group(group: Option<u32>) {
    #[cfg(unix)]
    if let Some(group) = group.and_then(|group| i32::try_from(group).ok()) {
        // SAFETY: a signal to the process group the command leads.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = group;
}

/// The runtime's own lines (the command's are on stdout) after the
/// command's output.
fn fold_lines(runtime_lines: &str, shown: &mut String) {
    let lines: Vec<&str> = (runtime_lines.lines())
        .filter(|line| !line.trim().is_empty())
        .map(str::trim_end)
        .collect();
    if lines.is_empty() {
        return;
    }
    if !shown.is_empty() && !shown.ends_with('\n') {
        shown.push('\n');
    }
    shown.push_str(&lines.join("\n"));
}

/// `full` capped at [`OUTPUT_CAP_CHARS`], its head and tail kept; written
/// whole to the session's temporary directory when it was capped.
fn capped(full: &str, place: &Place) -> (String, bool, Option<String>) {
    let chars: Vec<char> = full.chars().collect();
    if chars.len() <= OUTPUT_CAP_CHARS {
        return (full.to_string(), false, None);
    }
    let spilled = (place.temp_dir())
        .map(|dir| dir.join(format!("horizon-bash-{}.log", uuid::Uuid::new_v4())))
        .filter(|path| std::fs::write(path, full).is_ok());
    let head_len = OUTPUT_CAP_CHARS * HEAD_SHARE.0 / HEAD_SHARE.1;
    let tail_len = OUTPUT_CAP_CHARS - head_len;
    let omitted = chars.len() - head_len - tail_len;
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    let location = match &spilled {
        Some(path) => format!(
            "full output at {} — re-filter with `fs_read` or `fs_grep` instead of re-running",
            path.display()
        ),
        None => "the full output could not be saved".to_string(),
    };
    (
        format!("{head}\n\n[... {omitted} chars omitted — {location} ...]\n\n{tail}"),
        true,
        spilled.map(|path: PathBuf| path.display().to_string()),
    )
}

fn exited(status: ExitStatus, shown: &str, place: &Place, sandboxed: bool) -> Response {
    match status.code() {
        Some(exit_code) => {
            let (output, truncated, output_file) = capped(shown, place);
            Response::succeeded(BashOutput {
                termination: BashTermination::Exited { exit_code },
                message: None,
                output,
                truncated,
                output_file,
                sandboxed,
                refused_hosts: Vec::new(),
            })
        }
        None => ended_by(
            BashTermination::Terminated,
            &format!("bash command was terminated{}", signal_suffix(status)),
            shown,
            place,
            sandboxed,
        ),
    }
}

fn ended_by(
    termination: BashTermination,
    message: &str,
    shown: &str,
    place: &Place,
    sandboxed: bool,
) -> Response {
    let (output, truncated, output_file) = capped(shown, place);
    Response::failed(BashOutput {
        termination,
        message: Some(message.to_string()),
        output,
        truncated,
        output_file,
        sandboxed,
        refused_hosts: Vec::new(),
    })
}

fn failed(message: &str, partial: Option<(&str, &Place)>, sandboxed: bool) -> Response {
    let (output, truncated, output_file) = match partial {
        Some((shown, place)) => capped(shown, place),
        None => (String::new(), false, None),
    };
    Response::failed(BashOutput {
        termination: BashTermination::Failed,
        message: Some(message.to_string()),
        output,
        truncated,
        output_file,
        sandboxed,
        refused_hosts: Vec::new(),
    })
}

fn infrastructure(reason: &str) -> Response {
    let reason = format!(
        "{reason}. The command did not run. Do not retry it unchanged; the file tools remain \
         available."
    );
    Response::failed(BashOutput {
        termination: BashTermination::InfrastructureFailed {
            reason: reason.clone(),
        },
        message: Some(reason),
        output: String::new(),
        truncated: false,
        output_file: None,
        sandboxed: true,
        refused_hosts: Vec::new(),
    })
}

fn with_refused_hosts(response: Response, hosts: Vec<String>) -> Response {
    response.map_body(|body| {
        if let Some(map) = body.as_object_mut() {
            map.insert("refused_hosts".into(), serde_json::json!(hosts));
        }
    })
}

#[cfg(unix)]
fn signal_suffix(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    status
        .signal()
        .map(|signal| format!(" by signal {signal}"))
        .unwrap_or_default()
}

#[cfg(not(unix))]
fn signal_suffix(_status: ExitStatus) -> String {
    String::new()
}
