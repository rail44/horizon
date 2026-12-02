//! Where a store's envelopes come from, and where its writes go.
//!
//! This is the one place that knows which sources a target has: the
//! file whose writes go to `horizon-logd` needs a socket, so on `wasm`
//! only the file this process alone writes and the in-memory source
//! exist. Everything above this file works on the report a source
//! returns, not on how it was obtained.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::event::{Envelope, ReadReport};
use crate::store::{memory, types::StoreError};
use crate::wire::{IngestReply, IngestRequest};

#[derive(Clone)]
pub(crate) enum Source {
    /// The project's `events.jsonl` for reads, `horizon-logd` for writes.
    #[cfg(not(target_family = "wasm"))]
    Log(Arc<LogSource>),
    /// The project's `events.jsonl`, which this process is the one writer
    /// of: it reads and appends to it itself.
    Own(Arc<PathBuf>),
    /// A fixed list of envelopes. Reads fold them; writes are refused.
    Memory(Arc<Vec<Envelope>>),
}

/// The two paths the log-backed source is addressed by: the event file it
/// folds, and the daemon socket it sends writes to.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct LogSource {
    pub(crate) events: PathBuf,
    pub(crate) socket: PathBuf,
}

impl Source {
    /// Reads the current envelopes.
    pub(crate) fn report(&self) -> Result<ReadReport, StoreError> {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Log(log) => crate::store::file::read_locked(&log.events),
            Self::Own(path) => Ok(crate::store::file::read(path)?),
            Self::Memory(envelopes) => Ok(memory::report(envelopes)),
        }
    }

    /// Performs one write operation.
    pub(crate) async fn ingest(&self, request: IngestRequest) -> Result<IngestReply, StoreError> {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Log(log) => crate::store::logd::ingest(log, request).await,
            Self::Own(path) => Ok(crate::write::perform(path, request)?.0),
            Self::Memory(_) => Err(StoreError::ReadOnly),
        }
    }

    /// The event file this source reads. An in-memory source has no file
    /// and reports an empty path.
    pub(crate) fn path(&self) -> &Path {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Log(log) => &log.events,
            Self::Own(path) => path,
            Self::Memory(_) => Path::new(""),
        }
    }
}
