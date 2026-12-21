//! Spawn-or-connect: how a client reaches `horizon-terminald` when it may not
//! be running yet. The client half of [`crate::socket`]'s path conventions --
//! that module says *where* the daemon listens, this one gets a connected
//! socket at that path, starting the daemon once if nothing is there yet
//! (`docs/terminald-split-design.md` decision 1).
//!
//! Domain-free like the rest of this crate: it hands back a raw, connected
//! `UnixStream` and knows nothing about what will be spoken over it. The
//! remoc connection, and the `hello` range negotiation that rides it as the
//! first rtc call, belong to the terminal client in
//! `crates/horizon-shell-runtime`, which the shell wires up in
//! `src/terminald.rs`.
//!
//! `horizon-terminald` is the only daemon, and the *only* place terminal
//! sessions run -- there is no in-process fallback or daemon feature flag --
//! and Horizon has no process-wide Tokio runtime, so
//! `crates/horizon-shell-runtime` gives the terminal client a dedicated
//! current-thread runtime on a background OS thread and a slow or failing
//! daemon never blocks window startup.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::net::UnixStream;

/// The connect retry loops' exponential backoff: 50 ms, doubling, capped
/// at 1 s. A daemon binds its socket as its first action, so a freshly
/// spawned one accepts a `connect` within milliseconds.
#[derive(Clone, Debug)]
pub struct Backoff(Duration);

impl Backoff {
    const START: Duration = Duration::from_millis(50);
    const CAP: Duration = Duration::from_secs(1);

    pub fn new() -> Self {
        Self(Self::START)
    }

    /// The delay to sleep now, doubling what the next call gives.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.0;
        self.0 = (self.0 * 2).min(Self::CAP);
        delay
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

/// The binary name `horizon-terminald` is spawned as/looked up as -- see
/// [`resolve_daemon_binary`].
const TERMINALD_BINARY_NAME: &str = "horizon-terminald";

/// Connects immediately when `horizon-terminald` is already listening;
/// otherwise starts it once and keeps retrying with capped backoff until its
/// socket is ready. The caller's runtime client owns the handshake and all
/// routing after this returns. The
/// terminal daemon is deliberately long-lived (it survives every restart of
/// the agent's process), so in practice this connects to an already-running
/// process far more often than it spawns one -- but the on-demand spawn is
/// what makes a first launch, or a recovery after `Reload Terminal Runtime`,
/// need no separate supervisor.
pub async fn connect_or_spawn_terminald_retrying(
    socket_path: &Path,
    control_socket: &Path,
) -> Result<UnixStream, String> {
    connect_or_spawn_daemon(socket_path, control_socket, TERMINALD_BINARY_NAME).await
}

async fn connect_or_spawn_daemon(
    socket_path: &Path,
    control_socket: &Path,
    binary_name: &str,
) -> Result<UnixStream, String> {
    if let Ok(stream) = UnixStream::connect(socket_path).await {
        return Ok(stream);
    }
    spawn_daemon(socket_path, control_socket, binary_name)?;
    Ok(connect_retrying(socket_path).await)
}

/// Connects to `socket_path`, retrying with [`Backoff`] until a listener
/// accepts. Never spawns a daemon: the caller decides whether starting one
/// is allowed.
pub async fn connect_retrying(socket_path: &Path) -> UnixStream {
    let mut backoff = Backoff::new();
    loop {
        if let Ok(stream) = UnixStream::connect(socket_path).await {
            return stream;
        }
        tokio::time::sleep(backoff.next_delay()).await;
    }
}

fn spawn_daemon(
    socket_path: &Path,
    control_socket: &Path,
    binary_name: &str,
) -> Result<(), String> {
    let binary = resolve_daemon_binary(binary_name);
    let mut command = daemon_command(&binary, socket_path, control_socket);
    detach_stdio(&mut command, socket_path);
    command.spawn().map(|_child| ()).map_err(|err| {
        format!(
            "failed to spawn {} ({err}) -- run `cargo build --workspace` to build \
             {binary_name}, then try again",
            binary.display()
        )
    })
}

/// Builds the `<daemon> --socket <path>` command [`spawn_daemon`] spawns,
/// injecting `HORIZON_SOCKET` into its environment so the daemon's own
/// children (terminald's PTY shells, and anything
/// else they shell out to) default to targeting *this* Horizon instance's
/// control socket -- `docs/cli-control-plane-design.md`'s "Discovery"
/// decision. Split out from `spawn_daemon` so the env injection is directly
/// assertable without actually spawning a process (see this module's tests).
fn daemon_command(
    binary: &Path,
    socket_path: &Path,
    control_socket: &Path,
) -> std::process::Command {
    let mut command = std::process::Command::new(binary);
    command
        .arg("--socket")
        .arg(socket_path)
        .env("HORIZON_SOCKET", control_socket);
    command
}

/// Where a daemon listening on `socket_path` writes its stdout and stderr:
/// beside the socket, with the extension `log` (`terminald.sock` ->
/// `terminald.log`).
fn daemon_log_path(socket_path: &Path) -> PathBuf {
    socket_path.with_extension("log")
}

/// Gives the daemon stdio of its own instead of the spawner's.
///
/// A daemon outlives the Horizon that started it, and so outlives the
/// terminal that Horizon may have been started from. Inherited, its stdout
/// and stderr would be that terminal; once the terminal closes, every write
/// fails with `EIO`, and `eprintln!` panics on a failed write -- an agent
/// session then ends at its first diagnostic line. So stdin is `/dev/null`
/// and both outputs are appended to [`daemon_log_path`]: appended, so a
/// respawned daemon keeps what the previous one last wrote. A log that
/// cannot be opened sends the output nowhere rather than back to the
/// terminal.
fn detach_stdio(command: &mut std::process::Command, socket_path: &Path) {
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::Stdio;

    command.stdin(Stdio::null());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(daemon_log_path(socket_path));
    match log.and_then(|file| Ok((file.try_clone()?, file))) {
        Ok((stdout, stderr)) => {
            command.stdout(stdout).stderr(stderr);
        }
        Err(_) => {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
}

/// Where to look for a daemon binary: first, an explicit override via the
/// `HORIZON_<NAME>_BINARY` env var (if set and the file exists — used by
/// tests that know the binary path via `env!("CARGO_BIN_EXE_<name>")`);
/// then right next to Horizon's own executable (the shape
/// `cargo build --workspace`/`cargo run` produces -- every workspace binary
/// lands in the same `target/debug` or `target/release` directory); then a
/// bare name resolved through `PATH` (an installed deployment, or a
/// developer who's put it there themselves). The dev-flow gotcha the
/// next-to-exe rule exists for: `cargo run` alone only rebuilds the
/// `horizon` binary, and `target/debug` is not on `PATH` by default, so a
/// bare `Command::new("horizon-terminald")` would reliably fail to find a
/// workspace build even though one exists two directories away -- see
/// [`spawn_daemon`]'s error message for the resulting actionable hint when
/// none of the locations has it.
///
/// The env-var override is `HORIZON_<NAME>_BINARY` where `<NAME>` is
/// `binary_name` with its `horizon-` prefix stripped, `-` → `_`, and
/// uppercased — e.g. `horizon-terminald` → `HORIZON_TERMINALD_BINARY`,
/// `rad-agent` → `HORIZON_RAD_AGENT_BINARY`. Stripping the prefix avoids
/// a doubled `HORIZON_HORIZON_*` key. This lets a test pin the exact
/// binary (via `CARGO_BIN_EXE`, which cargo guarantees for the test's own
/// package) without changing production's resolution when the env var is
/// absent. Same convention shape as `$HORIZON_*_SOCKET` for socket paths.
pub fn resolve_daemon_binary(binary_name: &str) -> PathBuf {
    let stripped = binary_name.trim_prefix("horizon-");
    let env_key = format!(
        "HORIZON_{}_BINARY",
        stripped.replace('-', "_").to_uppercase()
    );
    if let Ok(path) = std::env::var(&env_key) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return path;
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(binary_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_command_injects_the_control_socket_env_var() {
        let command = daemon_command(
            Path::new("/usr/bin/horizon-terminald"),
            Path::new("/tmp/x.sock"),
            Path::new("/tmp/horizon-control-test.sock"),
        );

        let value = command
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new("HORIZON_SOCKET"))
            .and_then(|(_, value)| value);

        assert_eq!(
            value,
            Some(std::ffi::OsStr::new("/tmp/horizon-control-test.sock"))
        );
    }

    /// What a spawned daemon writes reaches the log beside its socket, and
    /// it reads nothing from the spawner's stdin.
    #[test]
    fn a_daemon_writes_to_the_log_beside_its_socket_not_to_the_spawner() {
        let dir = std::env::temp_dir().join(format!("hzn-spawn-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("terminald.sock");
        let log = daemon_log_path(&socket);
        assert_eq!(log, dir.join("terminald.log"));
        std::fs::write(&log, "earlier daemon\n").unwrap();

        let mut command = std::process::Command::new("/bin/sh");
        command.args([
            "-c",
            "echo out; echo err >&2; if read line; then echo read; else echo eof; fi",
        ]);
        detach_stdio(&mut command, &socket);
        let status = command.status().unwrap();
        assert!(status.success());

        let written = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(written, "earlier daemon\nout\nerr\neof\n");
    }

    /// The daemons resolve through the same "next to the running
    /// executable, else `PATH`" rule, differing only in the file name --
    /// the property `Reload Terminal Runtime` relies on to respawn
    /// `horizon-terminald` from a `cargo build --workspace` tree.
    #[test]
    fn the_daemon_binaries_resolve_by_name_through_the_same_rule() {
        assert_eq!(
            resolve_daemon_binary("rad-agent").file_name().unwrap(),
            std::ffi::OsStr::new("rad-agent")
        );
        assert_eq!(
            resolve_daemon_binary(TERMINALD_BINARY_NAME)
                .file_name()
                .unwrap(),
            std::ffi::OsStr::new("horizon-terminald")
        );
    }
}
