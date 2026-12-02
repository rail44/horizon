//! Where a store's envelopes come from, and where its writes go.
//!
//! This is the one place that knows which sources there are. Everything
//! above this file works on the report a source returns, not on how it
//! was obtained.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::event::{Envelope, ReadReport};
use crate::store::{memory, types::StoreError};
use crate::write::{Reply, Request};

/// What carries a write to the board's one writer, and brings back what
/// it answers.
pub type Writer = Arc<dyn Fn(Request) -> Result<Reply, StoreError> + Send + Sync>;

#[derive(Clone)]
pub(crate) enum Source {
    /// The project's `events.jsonl`, which this process is the one writer
    /// of: it reads and appends to it itself.
    Own(Arc<PathBuf>),
    /// The project's `events.jsonl` for reads; its writes handed to the
    /// board's one writer, in another process.
    Through(Arc<PathBuf>, Writer),
    /// A fixed list of envelopes. Reads fold them; writes are refused.
    Memory(Arc<Vec<Envelope>>),
}

impl Source {
    /// Reads the current envelopes.
    pub(crate) fn report(&self) -> Result<ReadReport, StoreError> {
        match self {
            Self::Own(path) | Self::Through(path, _) => Ok(crate::store::file::read(path)?),
            Self::Memory(envelopes) => Ok(memory::report(envelopes)),
        }
    }

    /// Performs one write operation.
    pub(crate) async fn ingest(&self, request: Request) -> Result<Reply, StoreError> {
        match self {
            Self::Own(path) => Ok(crate::write::perform(path, request)?.0),
            Self::Through(_, writer) => writer(request),
            Self::Memory(_) => Err(StoreError::ReadOnly),
        }
    }

    /// The event file this source reads. An in-memory source has no file
    /// and reports an empty path.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Own(path) | Self::Through(path, _) => path,
            Self::Memory(_) => Path::new(""),
        }
    }
}
