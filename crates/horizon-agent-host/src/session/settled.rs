//! The session's files recorded at a settled position (`crate::checkpoint`),
//! before a user message leaves it.

use horizon_agent::contract::SessionId;
use horizon_agent::live::LiveState;
use horizon_agent::persistence::event_log::Settled;

use super::state::{AgentHostState, lock_unpoisoned};

/// Records the session's files (`crate::checkpoint`) when a user message
/// is about to leave a settled position, keyed by the record
/// the session's history ends with. A fork from the cursor before that
/// message finds it among the records of the same settled stretch.
pub(super) fn checkpoint_a_settled_position(
    state: &AgentHostState,
    live_state: &LiveState,
    session_id: SessionId,
) {
    if !state.checkpoints() {
        return;
    }
    let mut settled = Settled::new();
    for event in &live_state.events() {
        settled.apply(event);
    }
    if !settled.is_settled() {
        return;
    }
    let Some(tip) = live_state.tip() else {
        return;
    };
    let dir = lock_unpoisoned(&state.sessions)
        .get(&session_id)
        .and_then(|entry| {
            (entry
                .worktree
                .as_ref()
                .map(|worktree| worktree.path.clone()))
            .or_else(|| entry.workspace_root.clone())
        });
    let Some(dir) = dir else {
        return;
    };
    if let Err(error) = crate::checkpoint::record(&dir, session_id.as_uuid(), &tip) {
        eprintln!("horizon-agent: no checkpoint for {session_id:?} at {tip}: {error}");
    }
}
