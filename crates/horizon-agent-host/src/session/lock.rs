//! A session's own lock (`docs/agent-sessions-on-demand-design.md`,
//! "Sessions on demand"): the process that hosts a session holds it for as
//! long as the session's thread runs, so another process on the same
//! session logs -- one of another build, or of another Horizon -- neither
//! settles nor resumes it. The lock is a file beside the logs'
//! directory (`<sessions>.locks/<id>.lock`), locked exclusively; the
//! operating system lets go of it with the process.

use std::path::{Path, PathBuf};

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

fn locks_dir(sessions_dir: &Path) -> PathBuf {
    let mut name = sessions_dir.as_os_str().to_owned();
    name.push(".locks");
    PathBuf::from(name)
}

/// Takes `session_id`'s lock, unless another process holds it.
pub(crate) fn take(sessions_dir: &Path, session_id: SessionId) -> Result<SessionLock, NotTaken> {
    let dir = locks_dir(sessions_dir);
    std::fs::create_dir_all(&dir).map_err(|error| NotTaken::Failed(error.to_string()))?;
    let path = dir.join(format!("{}.lock", session_id.as_uuid()));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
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

    /// One open of a session's lock file holds it; another is refused
    /// until the first lets go. (`flock` locks belong to the open file, so
    /// two opens in one process stand for two processes.)
    #[test]
    fn a_session_held_is_refused_until_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        let session = SessionId::new();
        let held = take(&sessions, session).unwrap();
        assert!(matches!(
            take(&sessions, session),
            Err(NotTaken::HeldElsewhere)
        ));
        assert!(
            take(&sessions, SessionId::new()).is_ok(),
            "another session is free"
        );
        drop(held);
        assert!(take(&sessions, session).is_ok());
    }
}
