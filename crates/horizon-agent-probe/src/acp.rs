//! The probe's ACP client: `horizon-agent-acp` started as this process's
//! child, JSON-RPC over its standard input and output, one message to a
//! line. (The app's client is the agent extension's,
//! `docs/agent-as-extension-design.md`; this one is the probe's own, and
//! blocking.)

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Instant;

use serde_json::{Value, json};

/// A process of the agent, spoken to over its standard input and output.
pub struct Agent {
    child: Child,
    stdin: Option<ChildStdin>,
    incoming: Receiver<Value>,
    /// What came while an answer was waited for, in order.
    queued: VecDeque<Value>,
    next: u64,
}

impl Agent {
    /// Starts `program`, its standard error appended to `log`, reaching the
    /// shell's control plane at `control`.
    pub fn start(program: &Path, control: &Path, log: &Path) -> Result<Self, String> {
        let stderr = (std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log))
        .map_or_else(|_| Stdio::null(), Stdio::from);
        let mut child = Command::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .env("HORIZON_SOCKET", control)
            .env_remove("HORIZON_SESSION_ID")
            .spawn()
            .map_err(|error| format!("could not start {}: {error}", program.display()))?;
        let stdout = child.stdout.take().ok_or("the agent has no output")?;
        let (sent, incoming) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(message) = serde_json::from_str::<Value>(&line)
                    && sent.send(message).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            stdin: child.stdin.take(),
            child,
            incoming,
            queued: VecDeque::new(),
            next: 1,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("the agent's input is closed")?;
        writeln!(stdin, "{message}")
            .and_then(|()| stdin.flush())
            .map_err(|error| format!("the agent's input: {error}"))
    }

    fn received(&mut self, deadline: Instant) -> Result<Value, String> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.incoming.recv_timeout(left) {
            Ok(message) => Ok(message),
            Err(RecvTimeoutError::Timeout) => Err("timed out waiting for the agent".into()),
            Err(RecvTimeoutError::Disconnected) => Err("the agent's output ended".into()),
        }
    }

    /// Sends the request `method`, and gives its id: its answer is among
    /// what [`Self::next`] gives.
    pub fn ask(&mut self, method: &str, params: Value) -> Result<u64, String> {
        let id = self.next;
        self.next += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        Ok(id)
    }

    /// Asks `method`, and waits for its result; what comes meanwhile is
    /// kept for [`Self::next`].
    pub fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, String> {
        let id = self.ask(method, params)?;
        loop {
            let message = self.received(deadline)?;
            if answer_to(&message) == Some(id) {
                return result_of(message, method);
            }
            self.queued.push_back(message);
        }
    }

    /// The next message: what was kept, else what comes before `deadline`.
    pub fn next(&mut self, deadline: Instant) -> Result<Value, String> {
        match self.queued.pop_front() {
            Some(message) => Ok(message),
            None => self.received(deadline),
        }
    }

    /// Answers the agent's request `id`.
    pub fn respond(&mut self, id: Value, result: Value) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// Closes its input and waits for it to end: it flushes its logs first.
    pub fn stop(mut self) {
        self.stdin = None;
        let _ = self.child.wait();
    }
}

/// The id of the request `message` answers, if it is an answer.
pub fn answer_to(message: &Value) -> Option<u64> {
    if message.get("method").is_some() {
        return None;
    }
    message.get("id")?.as_u64()
}

/// The result an answer carries, or its error.
pub fn result_of(message: Value, method: &str) -> Result<Value, String> {
    match message.get("error") {
        Some(error) => Err(format!("`{method}`: {error}")),
        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
    }
}
