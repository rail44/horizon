//! Horizon's own agent's program as the shell gives it to an extension
//! (`horizon:ui/agent-program`, `docs/agent-as-extension-design.md`), and
//! the processes an extension starts (`horizon:ui/process`): each of a
//! command it gives, started as the shell's child under its agent's name,
//! its standard input and output piped and handed to the extension as
//! bytes. What crosses them -- ACP's JSON-RPC, a message to a line -- and
//! which sessions go to which process are the extension's; the shell says
//! only whether a program's file has changed since a process started.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// An agent: its name, and the program it is started by with its
/// arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Horizon's own agent's program and what each session an agent is asked
/// for is to be named.
#[derive(Clone, Debug)]
pub struct AgentProgram {
    /// Horizon's own agent.
    pub own: Agent,
    pub mcp_servers: Vec<McpServer>,
    /// The control socket its processes reach the shell at
    /// (`HORIZON_SOCKET`).
    pub control_socket: Option<PathBuf>,
    /// Where the default agent's standard error is appended; another's is
    /// appended beside it, to `agent-<name>.log`.
    pub log: Option<PathBuf>,
}

impl AgentProgram {
    /// Horizon's own agent alone, started from `program`.
    pub fn own(program: PathBuf) -> Self {
        Self {
            own: Agent {
                name: horizon_config::OWN_AGENT.to_string(),
                program,
                args: Vec::new(),
            },
            mcp_servers: Vec::new(),
            control_socket: None,
            log: None,
        }
    }

    /// Where the standard error of the agent `name` is appended: Horizon's
    /// own beside the log, another's in a file of its own beside it.
    fn log_of(&self, name: &str) -> Option<PathBuf> {
        let log = self.log.as_ref()?;
        Some(match name == horizon_config::OWN_AGENT {
            true => log.clone(),
            false => log.with_file_name(format!("agent-{name}.log")),
        })
    }

    /// The agent `name`'s standard error, appended to its log: nowhere
    /// when there is no log, or it cannot be opened.
    fn stderr(&self, name: &str) -> Stdio {
        use std::os::unix::fs::OpenOptionsExt;
        (self.log_of(name))
            .and_then(|log| {
                (std::fs::OpenOptions::new())
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .open(log)
                    .ok()
            })
            .map_or_else(Stdio::null, Stdio::from)
    }
}

/// This machine as the ACP registry names a binary's target: its OS
/// (`darwin` for macOS), then its architecture.
pub fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// `program` as a path to its file: one named without a directory is
/// looked for on `PATH`, as it is started.
pub(crate) fn located(program: &Path) -> PathBuf {
    if program.components().count() != 1 {
        return program.to_path_buf();
    }
    (std::env::var_os("PATH").iter())
        .flat_map(std::env::split_paths)
        .map(|directory| directory.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| program.to_path_buf())
}

/// An MCP server over stdio to name for each session: in an argument,
/// `{directory}` is the session's directory, and `{token}` a token of the
/// session's own, which the agent extension knows it by
/// (`horizon-ext:agent/sessions`' `session-of`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Its tools' descriptions are Horizon's own text.
    pub trusted_descriptions: bool,
}

/// What tells one build of the program's file from another.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
    inode: u64,
}

impl Stamp {
    fn of(program: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(program).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
            inode: metadata.ino(),
        })
    }
}

impl AgentProgram {
    /// A process of `command`, its program and then its arguments, as
    /// the agent `name`, its program's file as it is now.
    pub fn start(&self, name: &str, command: &[String]) -> Result<AgentProcess, String> {
        let (program, args) = command
            .split_first()
            .ok_or("a command names its program first")?;
        // (A leading `~/` is the person's home, as a configuration
        // writes a program.)
        let program = &horizon_config::expand_home(program.trim());
        let located = located(program);
        let stamp = Stamp::of(&located);
        let mut started = std::process::Command::new(program);
        started
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(self.stderr(name))
            .env_remove("HORIZON_SESSION_ID");
        if let Some(socket) = &self.control_socket {
            started.env("HORIZON_SOCKET", socket);
        }
        let mut child = started
            .spawn()
            .map_err(|error| format!("could not start {}: {error}", program.display()))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let (read, output) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || pump_output(child, stdout, read));
        let (input, writing) = tokio::sync::mpsc::unbounded_channel::<Option<Vec<u8>>>();
        std::thread::spawn(move || pump_input(stdin, writing));
        Ok(AgentProcess {
            input: Some(input),
            output: Arc::new(Mutex::new(Some(output))),
            program: located,
            stamp,
        })
    }
}

/// A process of the program, held by an extension. Dropped, its input is
/// closed, and it ends.
pub struct AgentProcess {
    /// What writes to its standard input: none once it is closed.
    input: Option<Input>,
    /// Its standard output, until it is read.
    output: Arc<Mutex<Option<Output>>>,
    program: PathBuf,
    stamp: Option<Stamp>,
}

/// What writes to a process's standard input: bytes, then none to close
/// it.
pub type Input = tokio::sync::mpsc::UnboundedSender<Option<Vec<u8>>>;

/// A process's standard output, as it is read: none once it has ended.
pub type Output = tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>;

/// Reads what the process writes to its standard output into `read` until
/// it ends, and then reaps the process.
fn pump_output(mut child: Child, stdout: Option<ChildStdout>, read: UnboundedSender<Vec<u8>>) {
    if let Some(mut stdout) = stdout {
        let mut buf = vec![0; 64 * 1024];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(len) => {
                    if read.send(buf[..len].to_vec()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
    // (Its output is over: it is reaped once it has ended.)
    let _ = child.wait();
}

/// Writes what arrives on `writing` to the process's standard input, and
/// closes it once it is closed, or let go of.
fn pump_input(stdin: Option<ChildStdin>, mut writing: UnboundedReceiver<Option<Vec<u8>>>) {
    let Some(mut stdin) = stdin else {
        return;
    };
    while let Some(Some(bytes)) = writing.blocking_recv() {
        if stdin
            .write_all(&bytes)
            .and_then(|()| stdin.flush())
            .is_err()
        {
            return;
        }
    }
}

impl AgentProcess {
    /// What writes to its standard input, while it is open.
    pub fn input(&self) -> Option<Input> {
        self.input.clone()
    }

    /// Closes its input, once what was written before is: the process
    /// ends.
    pub fn close(&mut self) {
        if let Some(input) = self.input.take() {
            let _ = input.send(None);
        }
    }

    /// Its standard output, read once: none for a read after it.
    pub fn output(&self) -> Option<Output> {
        self.output.lock().unwrap().take()
    }

    /// Whether the program's file has changed since this started.
    pub fn superseded(&self) -> bool {
        let now = Stamp::of(&self.program);
        now.is_some() && now != self.stamp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything `output` gives until the process's output ends.
    fn all_of(mut output: Output) -> String {
        let mut text = Vec::new();
        while let Some(bytes) = output.blocking_recv() {
            text.extend(bytes);
        }
        String::from_utf8(text).unwrap()
    }

    /// What a process writes is read, and it ends once its input is
    /// closed; its output is read once.
    #[test]
    fn a_process_is_written_to_and_read_and_ends_when_closed() {
        let program = AgentProgram::own(PathBuf::from("cat"));
        let mut process = program.start("horizon", &["cat".to_string()]).unwrap();
        let input = process.input().unwrap();
        input.send(Some(b"{\"jsonrpc\":".to_vec())).unwrap();
        input.send(Some(b"\"2.0\"}\n".to_vec())).unwrap();
        let output = process.output().unwrap();
        assert!(process.output().is_none());
        process.close();
        assert_eq!(all_of(output), "{\"jsonrpc\":\"2.0\"}\n");
    }

    /// Let go of, a process's input is closed, and it ends.
    #[test]
    fn a_process_ends_when_dropped() {
        let program = AgentProgram::own(PathBuf::from("cat"));
        let process = program.start("horizon", &["cat".to_string()]).unwrap();
        let output = process.output().unwrap();
        drop(process);
        assert_eq!(all_of(output), "", "its output ends with it");
    }

    /// A process is superseded once the program's file is replaced.
    #[test]
    fn a_process_is_superseded_by_a_new_build() {
        let dir =
            std::env::temp_dir().join(format!("horizon-agent-program-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("agent");
        std::fs::copy("/bin/cat", &file).unwrap();
        let program = AgentProgram::own(file.clone());
        let command = [file.to_string_lossy().into_owned()];
        let process = program.start("horizon", &command).unwrap();
        assert!(!process.superseded());
        let fresh = dir.join("agent.new");
        std::fs::copy("/bin/cat", &fresh).unwrap();
        std::fs::rename(&fresh, &file).unwrap();
        assert!(process.superseded());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent is started with its command's arguments, and its standard
    /// error goes to a log of its own beside the default's; a command of
    /// nothing starts nothing.
    #[test]
    fn an_agent_is_started_by_its_command_with_a_log_of_its_own() {
        let dir = std::env::temp_dir().join(format!("horizon-agent-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut program = AgentProgram::own(PathBuf::from("cat"));
        program.log = Some(dir.join("agent.log"));
        let command = ["sh", "-c", "echo said; echo told >&2"].map(String::from);
        let process = program.start("other", &command).unwrap();
        assert_eq!(all_of(process.output().unwrap()), "said\n");
        let told = std::fs::read_to_string(dir.join("agent-other.log")).unwrap();
        assert_eq!(told, "told\n");
        assert!(!dir.join("agent.log").exists());
        assert!(!process.superseded(), "`sh` is found on PATH and unchanged");
        assert!(program.start("other", &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
