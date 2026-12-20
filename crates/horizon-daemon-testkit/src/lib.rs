//! Shared test support for driving Horizon's binaries
//! (`rad-agent`, `horizon-terminald`) as real child processes from an
//! integration test.
//!
//! It exists because a `tests/*.rs` file is its own binary crate, so the
//! suites that spawn these binaries -- `crates/horizon-terminald/tests/e2e.rs`
//! and that crate's `tests/latency_probe.rs` -- have no other way to share
//! code: binary resolution, spawn-with-retry, connect-with-retry,
//! wait-for-exit, and the agent's hermeticity contract (terminald's suite
//! spawns a real agent for the split's acceptance test).
//!
//! The seam this crate draws is deliberately narrow. It owns process-level
//! concerns -- finding a binary, spawning it, cleaning up after it, and
//! opening a connection to it (remoc for the remoc hubs, ACP over stdio
//! for the agent in [`acp`]) -- plus [`agent`]'s one definition of how
//! the agent must be spawned in a test.

use std::time::Duration;

pub mod acp;
pub mod agent;
pub mod binary;
pub mod hub;
pub mod process;

pub use acp::{AcpClient, connect_initialized};
pub use agent::{AgentPaths, AgentProcess, AgentSpawn, agent_hermetic_command};
pub use binary::{
    TRANSIENT_LINK_RETRY_DELAY, cargo_bin_exe_var, resolve_daemon_binary, sibling_daemon_binary,
    spawn_with_link_retry,
};
pub use hub::{connect_hub_client, connect_with_retry, drain_with_timeout};
pub use process::{DaemonProcess, scratch_file, scratch_socket, wait_for_exit};

/// How many times [`poll`] tries, and how long it waits between attempts.
const POLL_ATTEMPTS: u32 = 200;
const POLL_GAP: Duration = Duration::from_millis(20);

/// Runs `attempt` up to [`POLL_ATTEMPTS`] times, [`POLL_GAP`] apart, until it
/// yields `Some`.
pub(crate) async fn poll<T>(mut attempt: impl AsyncFnMut() -> Option<T>) -> Option<T> {
    for _ in 0..POLL_ATTEMPTS {
        if let Some(value) = attempt().await {
            return Some(value);
        }
        tokio::time::sleep(POLL_GAP).await;
    }
    None
}
