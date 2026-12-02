//! The board write path as logd serves it: the board's own
//! (`horizon_board::write`), under an exclusive lock on the file, since
//! logd is one writer among the processes that write the file.

use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::Path;

use horizon_board::StoreError;
use horizon_board::wire::{IngestReply, IngestRequest, LogError};

/// Advisory exclusive lock via `flock(2)`. Held until the file is dropped
/// (the kernel releases it on close). Used across the read-fold-append
/// sequence so concurrent clients serialise on the same events file.
fn lock_exclusive(file: &File) -> std::io::Result<()> {
    let ret = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Serializes validation and append under the board's exclusive file lock.
pub fn perform(path: &Path, request: IngestRequest) -> Result<(IngestReply, Vec<u64>), LogError> {
    let (reply, line) =
        horizon_board::write::perform_locked(path, lock_exclusive, request).map_err(log_error)?;
    Ok((reply, line.into_iter().collect()))
}

fn log_error(error: StoreError) -> LogError {
    match error {
        StoreError::Invalid(why) => LogError::InvalidOperation(why),
        StoreError::ItemNotFound(id) => LogError::ItemNotFound(id),
        StoreError::RankExhausted => LogError::RankExhausted,
        other => LogError::Io(other.to_string()),
    }
}
