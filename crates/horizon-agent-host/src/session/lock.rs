//! A session's own lock (`docs/agent-sessions-on-demand-design.md`,
//! "Sessions on demand"): the process that hosts a session holds it for as
//! long as the session's thread runs, so another process on the same
//! session logs -- one of another build, or of another Horizon -- neither
//! settles nor resumes it. The lock is the session's log itself
//! (`<sessions>/<id>.jsonl`), locked exclusively with `flock`: advisory,
//! so whoever only reads the log reads it as before, and the operating
//! system lets go of it with the process. (A log is appended to and cut
//! back, never replaced, so the lock stays on the file the session
//! writes.)

use std::path::Path;

use horizon_agent::contract::SessionId;

/// A session's lock, held until dropped.
#[derive(Debug)]
pub(crate) struct SessionLock(#[expect(dead_code, reason = "held for its lock")] std::fs::File);

/// Why a session's lock was not taken.
#[derive(Debug)]
pub(crate) enum NotTaken {
    /// Another process holds it.
    HeldElsewhere,
    Failed(String),
}

impl NotTaken {
    pub(crate) fn message(&self, session_id: SessionId) -> String {
        match self {
            Self::HeldElsewhere => format!(
                "Session {} is open in another Horizon agent process",
                session_id.as_uuid()
            ),
            Self::Failed(error) => {
                format!("Session {} cannot be locked: {error}", session_id.as_uuid())
            }
        }
    }
}

/// Takes `session_id`'s lock, unless another process holds it. A new
/// session's log is made for it, empty.
pub(crate) fn take(sessions_dir: &Path, session_id: SessionId) -> Result<SessionLock, NotTaken> {
    std::fs::create_dir_all(sessions_dir).map_err(|error| NotTaken::Failed(error.to_string()))?;
    let path = horizon_agent::persistence::event_log::session_path(sessions_dir, session_id);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| NotTaken::Failed(error.to_string()))?;
    match file.try_lock() {
        Ok(()) => Ok(SessionLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(NotTaken::HeldElsewhere),
        Err(std::fs::TryLockError::Error(error)) => Err(NotTaken::Failed(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One open of a session's log holds its lock; another is refused
    /// until the first lets go, and the log is left as it was. (`flock`
    /// locks belong to the open file, so two opens in one process stand
    /// for two processes.)
    #[test]
    fn a_session_held_is_refused_until_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        let session = SessionId::new();
        let held = take(&sessions, session).unwrap();
        let log = horizon_agent::persistence::event_log::session_path(&sessions, session);
        std::fs::write(&log, "{}\n").unwrap();
        assert!(matches!(
            take(&sessions, session),
            Err(NotTaken::HeldElsewhere)
        ));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "{}\n");
        assert!(
            take(&sessions, SessionId::new()).is_ok(),
            "another session is free"
        );
        drop(held);
        assert!(take(&sessions, session).is_ok());
        assert!(
            !dir.path().join("sessions.locks").exists(),
            "no file beside the logs"
        );
    }
}
