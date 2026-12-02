//! Opening a store: the project's event file, found from a directory, and
//! who writes it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::store::Store;
use crate::store::source::Source;
use crate::store::types::StoreError;
use crate::write::{Reply, Request};

/// The main root of the project `dir` is in (so a linked worktree maps to
/// the same store as the main checkout), and that project's event file.
pub fn locate(dir: &Path) -> Result<(PathBuf, PathBuf), StoreError> {
    let root = crate::path::main_root(dir).ok_or(StoreError::NotInGitRepo)?;
    let events = crate::path::events_path(&root);
    Ok((root, events))
}

impl Store {
    /// The store at `path`, which this process is the one writer of: it
    /// reads the file and appends to it itself, with no lock
    /// (`crate::write::perform`).
    pub fn own(path: PathBuf) -> Self {
        Self {
            source: Source::Own(Arc::new(path)),
        }
    }

    /// The store at `path`, read here and written by the board's one
    /// writer, which `writer` hands each write to.
    pub fn through(
        path: PathBuf,
        writer: impl Fn(Request) -> Result<Reply, StoreError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Source::Through(Arc::new(path), Arc::new(writer)),
        }
    }
}
