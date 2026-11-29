//! The agent's program as the shell gives it to an extension
//! (`horizon:ui/agent-program`, `docs/agent-as-extension-design.md`):
//! started with its standard input and output piped, each line a JSON-RPC
//! message the extension sends or is given. What the messages say -- ACP
//! -- and which sessions go to which process are the extension's; the
//! shell says only whether the program's file has changed since a process
//! started.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Stdio};
use std::sync::Arc;

/// The program and what each session it is asked for is to be named.
#[derive(Clone, Debug)]
pub struct AgentProgram {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub mcp_servers: Vec<McpServer>,
    /// The control socket its processes reach the shell at
    /// (`HORIZON_SOCKET`).
    pub control_socket: Option<PathBuf>,
    /// Where its standard error is appended.
    pub log: Option<PathBuf>,
}

/// An MCP server over stdio to name for each session: an argument
/// `{directory}` is the session's directory.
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
    /// A process of the program as its file is now.
    pub fn start(&self) -> Result<AgentProcess, String> {
        use std::os::unix::fs::OpenOptionsExt;
        let stamp = Stamp::of(&self.program);
        let stderr = (self.log.as_ref())
            .and_then(|log| {
                (std::fs::OpenOptions::new())
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .open(log)
                    .ok()
            })
            .map_or_else(Stdio::null, Stdio::from);
        let mut command = std::process::Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .env_remove("HORIZON_SESSION_ID");
        if let Some(socket) = &self.control_socket {
            command.env("HORIZON_SOCKET", socket);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start {}: {error}", self.program.display()))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let (sent, lines) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            if let Some(stdout) = stdout {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if !line.trim().is_empty() && sent.send(line).is_err() {
                        break;
                    }
                }
            }
            // (Its output is over: it is reaped once it has ended.)
            let _ = child.wait();
        });
        Ok(AgentProcess {
            stdin,
            lines: Lines(Arc::new(tokio::sync::Mutex::new(lines))),
            program: self.program.clone(),
            stamp,
        })
    }
}

/// A process of the program, held by an extension. Dropped, its input is
/// closed, and it ends.
pub struct AgentProcess {
    stdin: Option<ChildStdin>,
    lines: Lines,
    program: PathBuf,
    stamp: Option<Stamp>,
}

/// The lines the process writes, each once.
#[derive(Clone)]
pub struct Lines(Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<String>>>);

impl Lines {
    /// The next line; none once the process has ended.
    pub async fn next(&self) -> Option<String> {
        self.0.lock().await.recv().await
    }
}

impl AgentProcess {
    /// Writes `message` as one line; a process whose input has closed is
    /// told nothing.
    pub fn send(&mut self, message: &str) {
        let written = (self.stdin.as_mut()).map(|stdin| {
            stdin
                .write_all(message.trim_end().as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .and_then(|()| stdin.flush())
        });
        if let Some(Err(_)) = written {
            self.stdin = None;
        }
    }

    /// Closes its input: the process ends.
    pub fn close(&mut self) {
        self.stdin = None;
    }

    pub fn lines(&self) -> Lines {
        self.lines.clone()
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

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// A process's lines are what it writes, and it ends once let go of.
    #[test]
    fn a_process_is_written_to_and_heard_and_ends_when_dropped() {
        let program = AgentProgram {
            program: PathBuf::from("cat"),
            args: Vec::new(),
            mcp_servers: Vec::new(),
            control_socket: None,
            log: None,
        };
        let mut process = program.start().unwrap();
        process.send("{\"jsonrpc\":\"2.0\"}");
        let lines = process.lines();
        assert_eq!(
            block_on(lines.next()).as_deref(),
            Some("{\"jsonrpc\":\"2.0\"}")
        );
        drop(process);
        assert_eq!(block_on(lines.next()), None, "its output ends with it");
    }

    /// A process is superseded once the program's file is replaced.
    #[test]
    fn a_process_is_superseded_by_a_new_build() {
        let dir =
            std::env::temp_dir().join(format!("horizon-agent-program-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("agent");
        std::fs::copy("/bin/cat", &file).unwrap();
        let program = AgentProgram {
            program: file.clone(),
            args: Vec::new(),
            mcp_servers: Vec::new(),
            control_socket: None,
            log: None,
        };
        let process = program.start().unwrap();
        assert!(!process.superseded());
        let fresh = dir.join("agent.new");
        std::fs::copy("/bin/cat", &fresh).unwrap();
        std::fs::rename(&fresh, &file).unwrap();
        assert!(process.superseded());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
