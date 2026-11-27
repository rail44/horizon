//! An agent process a newer build has replaced (`docs/agent-sessions-on-demand-design.md`,
//! "a process per build of the agent"): told to retire, it lets each
//! session rest once no turn is under way and no pane shows it, as the
//! client says (`shown`) -- the session's thread ends and its log stays,
//! resumable on the newest process -- and ends once it hosts none.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use horizon_agent::contract::SessionId;
use std::time::Duration;

use super::attachment::SessionStream;
use super::state::{AgentHostState, lock_unpoisoned};

/// How often a retiring process looks for sessions that can rest.
const POLL: Duration = Duration::from_millis(500);

/// Retires the process: its sessions rest as they can, and `ended` is
/// called once it hosts none (by default the process exits). `shown`: the
/// sessions a pane shows, which stay; a later call says them again (and
/// its `ended` is not used).
pub fn retire(
    state: &Arc<AgentHostState>,
    shown: HashSet<SessionId>,
    ended: Box<dyn FnOnce() + Send>,
) {
    *lock_unpoisoned(&state.shown_while_retiring) = shown;
    if state.retiring.swap(true, Ordering::AcqRel) {
        return;
    }
    let state = state.clone();
    std::thread::spawn(move || {
        loop {
            let sessions: Vec<_> = lock_unpoisoned(&state.sessions).keys().copied().collect();
            if sessions.is_empty() {
                if let Some(writer) = state.writer() {
                    let _ = writer.flush();
                }
                ended();
                return;
            }
            let resting: Vec<_> = {
                let shown = lock_unpoisoned(&state.shown_while_retiring).clone();
                let streams = lock_unpoisoned(&state.agent_subscribers);
                (sessions.into_iter())
                    .filter(|session| !shown.contains(session))
                    .filter(|session| streams.get(session).is_none_or(SessionStream::can_rest))
                    .collect()
            };
            for session in resting {
                state.suspend_session(session);
            }
            std::thread::sleep(POLL);
        }
    });
}

/// Ends this process, as a retired one does once it hosts no session.
pub fn exit_process() -> Box<dyn FnOnce() + Send> {
    Box::new(|| std::process::exit(0))
}
