//! Spawning the agent runtime (`horizon-agent`, the `agent/` workspace) for
//! a test, hermetically: [`agent_hermetic_command`] is the one definition of
//! what keeps a spawned agent away from the running user's configuration
//! and session records.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::binary::spawn_with_link_retry;
use crate::process::scratch_file;

/// What one spawned agent owns on disk: its session records and a data
/// home that stays away from real user data.
#[derive(Clone, Debug)]
pub struct AgentPaths {
    pub sessions_dir: PathBuf,
    pub data_home: PathBuf,
}

impl AgentPaths {
    /// A fresh, throwaway set. `tag` names the suite in the scratch names,
    /// so a leftover after a hard failure says which suite left it.
    pub fn scratch(tag: &str) -> Self {
        Self {
            sessions_dir: scratch_file(&format!("{tag}-sessions"), "dir"),
            data_home: scratch_file(&format!("{tag}-data"), "dir"),
        }
    }
}

/// The `Command` that spawns the agent at `binary` on `paths`:
///
/// * `HORIZON_AGENT_CONFIG` at a path that does not exist, in a directory
///   of the test's own under its data home, so the agent does not read
///   this machine's `config.toml` (and has no model: a turn fails at once,
///   which a test that only starts and stops it never reaches). What is
///   set up there says the keys are in a file beside it, so the machine's
///   keystore is not asked.
/// * `HORIZON_AGENT_SESSIONS_DIR` at the test's own directory, and
///   `HORIZON_DATA_HOME`/`XDG_DATA_HOME` at its data home, so no record of
///   the user's is read or written.
/// * `HORIZON_SOCKET`/`HORIZON_SESSION_ID` removed: a test run from a
///   Horizon pane must not reach that Horizon.
pub fn agent_hermetic_command(binary: &Path, paths: &AgentPaths) -> Command {
    let config_dir = paths.data_home.join("agent-config");
    std::fs::create_dir_all(&config_dir).expect("the agent's config directory");
    std::fs::write(config_dir.join("providers.toml"), "keys = \"file\"\n")
        .expect("what is set up for the agent");
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env("HORIZON_AGENT_CONFIG", config_dir.join("config.toml"))
        .env("HORIZON_AGENT_SESSIONS_DIR", &paths.sessions_dir)
        .env("HORIZON_DATA_HOME", &paths.data_home)
        .env("XDG_DATA_HOME", &paths.data_home)
        .env_remove("HORIZON_SOCKET")
        .env_remove("HORIZON_SESSION_ID");
    command
}

/// A recipe for one agent spawn, kept by the spawned [`AgentProcess`] so it
/// can bring an identical process back up on the same paths.
#[derive(Clone, Debug)]
pub struct AgentSpawn {
    binary: PathBuf,
    paths: AgentPaths,
}

impl AgentSpawn {
    pub fn new(binary: PathBuf, paths: AgentPaths) -> Self {
        Self { binary, paths }
    }

    pub fn spawn(self) -> AgentProcess {
        let mut command = agent_hermetic_command(&self.binary, &self.paths);
        let child = spawn_with_link_retry(&mut command);
        AgentProcess { child, spawn: self }
    }
}

/// A spawned agent and the recipe it came from; killed, and its paths
/// removed, on drop.
pub struct AgentProcess {
    pub child: Child,
    spawn: AgentSpawn,
}

impl AgentProcess {
    /// The process's standard output and input, as the one client it
    /// serves reads and writes them. Panics on a second call.
    pub fn streams(&mut self) -> (tokio::process::ChildStdout, tokio::process::ChildStdin) {
        let output = (self.child.stdout.take()).expect("the client is connected once");
        let input = (self.child.stdin.take()).expect("the client is connected once");
        (
            tokio::process::ChildStdout::from_std(output).expect("an async standard output"),
            tokio::process::ChildStdin::from_std(input).expect("an async standard input"),
        )
    }

    /// Connects the one client this process serves and initializes it.
    pub async fn connect(&mut self) -> crate::AcpClient {
        let (read, write) = self.streams();
        crate::connect_initialized(read, write, "test-client").await
    }

    /// Waits, bounded, for the process to end after its client closed the
    /// connection.
    pub fn wait_for_exit(&mut self) -> std::process::ExitStatus {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().expect("poll the child") {
                return status;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the agent process did not exit after its client closed"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Brings an identical process back up on the same session records:
    /// what the shell does when the agent's process has ended.
    pub fn respawn_at_same_paths(mut self) -> Self {
        self.wait_for_exit();
        let spawn = self.spawn.clone();
        // Skips `Drop`, which would remove the records the successor reads.
        std::mem::forget(self);
        spawn.spawn()
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.spawn.paths.sessions_dir);
        let _ = std::fs::remove_dir_all(&self.spawn.paths.data_home);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn the_spawned_agent_reads_and_writes_only_the_tests_own_paths() {
        let paths = AgentPaths::scratch("hermetic");
        assert_ne!(paths.data_home, AgentPaths::scratch("hermetic").data_home);
        let command = agent_hermetic_command(Path::new("horizon-agent"), &paths);
        let environment: std::collections::HashMap<_, _> = command.get_envs().collect();
        assert_eq!(
            environment[OsStr::new("HORIZON_AGENT_SESSIONS_DIR")],
            Some(paths.sessions_dir.as_os_str())
        );
        assert_eq!(
            environment[OsStr::new("XDG_DATA_HOME")],
            Some(paths.data_home.as_os_str())
        );
        assert!(
            (environment[OsStr::new("HORIZON_AGENT_CONFIG")])
                .is_some_and(|config| !Path::new(config).exists())
        );
        let set_up = paths.data_home.join("agent-config/providers.toml");
        assert_eq!(
            std::fs::read_to_string(set_up).unwrap(),
            "keys = \"file\"\n"
        );
        assert_eq!(environment[OsStr::new("HORIZON_SOCKET")], None);
    }
}
