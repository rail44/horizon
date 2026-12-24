//! `bash`: a shell command in the session's working directory, contained by
//! the sandbox runtime unless it asks (and was approved) to run on the host
//! or no runtime can contain it, in the foreground with a timeout, its
//! output capped. Cancelling the call ends the command's process group.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use horizon_sandbox::runtime::Containment;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use async_trait::async_trait;
use rmcp::model::Tool;
use serde_json::Value;

use super::input::{Bash, BashStop};
use super::jobs::{GivenBack, Listing};
use super::output::{BashOutput, BashTermination, Response};
use super::process::{Collected, Process};
use super::worktree::{self, GitDirs};
use super::{Group, Reach, ToolName, Working, decoded, not_a_tool, schema};
use crate::parts::{Call, Kind, ShowsCalls};

/// The most characters of output a call shows.
const OUTPUT_CAP_CHARS: usize = 30_000;
/// How a capped output divides between its head and its tail.
const HEAD_SHARE: (usize, usize) = (1, 3);
#[cfg(unix)]
const NICE_LEVEL: i32 = 10;
/// How long a call asked to run in the background waits first, so a
/// command that fails at once is answered as any call is.
const FIRST_LOOK: Duration = Duration::from_secs(1);
/// The most characters of output a call put in the background shows.
const BACKGROUND_SHOWN_CHARS: usize = 4_000;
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
pub(crate) fn contained(place: &Working, input: &Bash) -> bool {
    // A session that writes nowhere does not leave the sandbox.
    (!input.outside_sandbox || place.writes_nowhere()) && place.sandbox().probe().is_ok()
}

/// What one contained call may do: write the workspace (its `.git` pointer
/// file, hooks and config excepted) and the project's granted trees, reach
/// the granted hosts and the call's own, and keep files in the session's
/// temporary directory.
pub(crate) fn containment(place: &Working, input: &Bash) -> Containment {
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
    containment.domains.extend(place.allowed().hosts());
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
pub(crate) async fn run(place: &Working, input: &Bash, cancel: &CancellationToken) -> Response {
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

async fn execute(place: &Working, input: &Bash, cancel: &CancellationToken) -> Response {
    if input.run_in_background
        && let Some(why) = place.jobs().refusal()
    {
        return failed(&format!("the command did not run: {why}"), None, false);
    }
    let mut process = match start(place, input) {
        Ok(process) => process,
        Err(response) => return response,
    };
    let timeout = match input.run_in_background {
        true => FIRST_LOOK,
        false => Duration::from_secs(input.timeout_secs()),
    };
    let ended = tokio::select! {
        status = process.child.wait() => Ended::Status(status),
        () = tokio::time::sleep(timeout) => Ended::TimedOut,
        () = cancel.cancelled() => Ended::Cancelled,
    };
    let mut kept_from_background = None;
    if matches!(ended, Ended::TimedOut) {
        match background(place, input, process, timeout) {
            Ok(response) => return response,
            Err(given_back) => {
                let (back, why) = *given_back;
                process = back;
                kept_from_background = Some(why);
            }
        }
    }
    let mut response = finish(process, ended, place, timeout).await;
    if let Some(why) = kept_from_background {
        response = response.map_body(|body| {
            body["not_in_background"] = serde_json::Value::from(why);
        });
    }
    response
}

/// Starts `input`'s command in `place`: contained unless it asks not to
/// be, in a process group of its own, its output read.
fn start(place: &Working, input: &Bash) -> Result<Process, Response> {
    let script = format!("{{ {}\n}} 2>&1\n", input.command);
    let sandboxed = contained(place, input);
    let (mut command, keep_alive) = if sandboxed {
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
                return Err(infrastructure(&format!(
                    "the sandbox could not prepare this call: {cause}"
                )));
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
            return Err(infrastructure(&format!(
                "the sandbox did not start: {cause}"
            )));
        }
        Err(cause) => {
            return Err(failed(
                &format!("failed to start bash: {cause}"),
                None,
                false,
            ));
        }
    };
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(failed(
            "failed to start bash: no output pipes",
            None,
            sandboxed,
        ));
    };
    Ok(Process {
        group: child.id(),
        child,
        out: Collected::start(stdout),
        err: Collected::start(stderr),
        sandboxed,
        _keep_alive: Box::new(keep_alive),
    })
}

/// Keeps `process`, still running after `waited`, as a background job of
/// the session; what the call is answered, or why not, with the process
/// given back.
fn background(
    place: &Working,
    input: &Bash,
    process: Process,
    waited: Duration,
) -> Result<Response, GivenBack> {
    let Some(dir) = place.temp_dir() else {
        return Err(Box::new((
            process,
            "the session has no temporary directory".to_string(),
        )));
    };
    let so_far = String::from_utf8_lossy(&process.out.read_so_far()).into_owned();
    let sandboxed = process.sandboxed;
    let listing = place
        .jobs()
        .adopt(process, &input.command, place.root(), &dir)?;
    let Listing { id, log, .. } = &listing;
    let started = match input.run_in_background {
        true => format!("It runs in the background as {id}."),
        false => format!(
            "It did not finish within {}s, and goes on running in the background as {id}.",
            waited.as_secs()
        ),
    };
    let message = format!(
        "{started} Its output goes to {} (read it with fs_read). You will be told when it ends, \
         so do not poll it; stop it with `bash_stop`.",
        log.display()
    );
    let chars: Vec<char> = so_far.chars().collect();
    let truncated = chars.len() > BACKGROUND_SHOWN_CHARS;
    let output = chars[chars.len().saturating_sub(BACKGROUND_SHOWN_CHARS)..]
        .iter()
        .collect();
    Ok(Response::succeeded(BashOutput {
        termination: BashTermination::Background { job_id: id.clone() },
        message: Some(message),
        output,
        truncated,
        output_file: Some(log.display().to_string()),
        sandboxed,
        refused_hosts: Vec::new(),
    }))
}

/// Ends what is left of `process`, which ended as `ended` (`waited` its
/// timeout), and answers the call with its output.
async fn finish(mut process: Process, ended: Ended, place: &Working, waited: Duration) -> Response {
    let mut left_running = false;
    if matches!(ended, Ended::Status(_)) {
        // The shell is gone; what it started in the background may still
        // hold the output open, and is not this call's to keep.
        let drained = process.drain().await;
        left_running = process.group_alive();
        if left_running {
            process.kill();
        }
        if !drained {
            process.drain().await;
        }
    } else {
        process.kill();
        let _ = process.child.wait().await;
        process.drain().await;
    }
    let sandboxed = process.sandboxed;
    let raw_out = process.out.take();
    let raw_err = process.err.take();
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
                timeout_secs: waited.as_secs(),
            },
            &format!(
                "bash command timed out after {}s and was killed",
                waited.as_secs()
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
    // The command's messages in English, whatever the host's locale.
    command.env("LC_MESSAGES", "C");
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
fn capped(full: &str, place: &Working) -> (String, bool, Option<String>) {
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

fn exited(status: ExitStatus, shown: &str, place: &Working, sandboxed: bool) -> Response {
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
    place: &Working,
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

fn failed(message: &str, partial: Option<(&str, &Working)>, sandboxed: bool) -> Response {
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

/// A call of `bash` or `bash_stop`, decoded.
enum ShellCall {
    Bash(Bash),
    BashStop(BashStop),
}

impl ShellCall {
    /// `arguments` as the input of `name`, or the response that says why
    /// they are not.
    fn parse(name: ToolName, arguments: Value) -> Result<Self, Response> {
        Ok(match name {
            ToolName::Bash => {
                let bash: Bash = decoded(name, arguments)?;
                if bash.command.trim().is_empty() {
                    return Err(super::output::error(
                        "invalid bash input: `command` is empty",
                    ));
                }
                Self::Bash(bash)
            }
            ToolName::BashStop => Self::BashStop(decoded(name, arguments)?),
            other => return Err(not_a_tool(other)),
        })
    }
}

/// `bash` and `bash_stop` as a group.
pub(crate) struct Shell;

#[async_trait]
impl Group for Shell {
    fn definitions(&self) -> Vec<Tool> {
        let tool =
            |name: &'static str, description: String, schema| Tool::new(name, description, schema);
        vec![
            tool(
                ToolName::Bash.as_str(),
                "Run a shell command via `bash -c` in a fresh subprocess -- not a persistent \
             shell. Every call runs in the session's workspace root; a `cd` lasts for that \
             call only. To read or search files, prefer fs_read, fs_grep and fs_glob to cat, \
             sed, grep or find. A command still running after `timeout_secs` goes on as a \
             background job; to start one there at once (a server, a watcher, a long build), \
             pass `run_in_background: true`. A background job's output goes to a file, you \
             are told when it ends (do not poll it), and `bash_stop` stops it. Runs in a \
             sandbox: it writes only the workspace (not its \
             `.git/hooks` or `.git/config`) and its $TMPDIR, kept for the session; write \
             temporary files to $TMPDIR, not /tmp: /tmp is not kept across calls and is \
             read-only in the sandbox. It reaches only the session's allowed hosts. A blocked \
             write fails with \"Read-only file system\", or a permission error for /tmp; a \
             blocked host fails through the proxy (403) and is listed in \
             `refused_hosts`. For a host the call needs, pass it in `domains` (approved for \
             that call only). Only when the sandbox itself is the obstacle, rerun with \
             `outside_sandbox: true`, which needs approval. A non-zero exit code is a normal \
             result, not an error. When you need a different slice of a command's output, \
             read or grep the spilled file instead of re-running the command."
                    .to_string(),
                schema::<Bash>(),
            ),
            tool(
                ToolName::BashStop.as_str(),
                "Stop a background job `bash` started, by its id: its processes are asked to end, \
             then ended. You are not told of it again."
                    .to_string(),
                schema::<BashStop>(),
            ),
        ]
    }

    /// A session that writes nowhere runs `bash` in its sandbox, writing
    /// only its temporary directory, and starts no background job.
    fn offered_writing_nowhere(&self, name: ToolName) -> bool {
        name == ToolName::Bash
    }

    async fn run(
        &self,
        working: &Working,
        name: ToolName,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Response {
        match ShellCall::parse(name, arguments) {
            Ok(ShellCall::Bash(input)) => run(working, &input, cancel).await,
            Ok(ShellCall::BashStop(BashStop { job_id })) => {
                match working.jobs().stop(&job_id).await {
                    true => Response::succeeded(serde_json::json!({
                        "stopped": job_id,
                        "message": format!("{job_id} was stopped; you will not be told of it again"),
                    })),
                    false => super::output::error(format!("no background job {job_id} is running")),
                }
            }
            Err(response) => response,
        }
    }

    fn reach(&self, working: &Working, name: ToolName, arguments: &Value) -> Option<Reach> {
        let mut reach = Reach::default();
        match ShellCall::parse(name, arguments.clone()).ok()? {
            ShellCall::Bash(input) => {
                reach.runs_on_host = !contained(working, &input);
                if !reach.runs_on_host {
                    reach.hosts = (input.domains.iter())
                        .filter(|domain| !working.reaches(domain))
                        .cloned()
                        .collect();
                }
            }
            // It stops what the session itself started.
            ShellCall::BashStop(_) => {}
        }
        Some(reach)
    }
}

impl ShowsCalls for Shell {
    fn call(&self, name: &str, input: &Value) -> Option<Call> {
        let name = name.parse::<ToolName>().ok()?;
        let command = input
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default();
        (name == ToolName::Bash).then(|| {
            Call::of(
                format!("Run {}", command.lines().next().unwrap_or_default()),
                Kind::Execute,
            )
        })
    }
}
