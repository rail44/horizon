//! A write to the board: what it makes of the board as it was read, and
//! the line it appends. The checks and the computing a write needs -- a
//! new task's number, a rank between two others, a parent or a
//! dependency that would make a cycle -- are made against the whole
//! board, read just before.
//!
//! [`perform`] is for the board's one writer; a writer among others takes
//! a lock around it ([`perform_locked`]).

mod messages;
mod prepare;
mod relationships;

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::event::{BoardEvent, Envelope, SCHEMA, VERSION};
use crate::store::{StoreError, read_events};
use crate::wire::{IngestReply, IngestRequest};

pub use prepare::{Prepared, prepare};

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn invalid(text: &str) -> StoreError {
    StoreError::Invalid(text.into())
}

/// What a write appends: `event`, as now.
fn envelope(event: BoardEvent) -> Envelope {
    Envelope {
        schema: SCHEMA.to_string(),
        version: VERSION,
        at: unix_ms(),
        event,
    }
}

/// Reads the board at `path` and appends what `request` makes of it, for
/// the board's one writer: its answer, and the line appended, counted
/// from one, if a line was.
pub fn perform(
    path: &Path,
    request: IngestRequest,
) -> Result<(IngestReply, Option<u64>), StoreError> {
    perform_locked(path, |_| Ok(()), request)
}

/// [`perform`], with `lock` taken on the file for writing before it is
/// read: what a writer among others serialises on.
pub fn perform_locked(
    path: &Path,
    lock: impl FnOnce(&File) -> std::io::Result<()>,
    request: IngestRequest,
) -> Result<(IngestReply, Option<u64>), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    lock(&file)?;
    let report = read_events(path)?;
    if report.corrupt_count > 0 || report.skipped_count > 0 || report.torn_trailing {
        return Err(invalid(
            "Board contains unreadable or legacy records; import or repair an isolated copy before writing",
        ));
    }
    let Prepared { event, reply } = prepare(&report, request)?;
    let Some(event) = event else {
        return Ok((reply, None));
    };
    append(&mut file, &envelope(event))?;
    Ok((reply, Some(report.line_count + 1)))
}

fn append(file: &mut File, envelope: &Envelope) -> Result<(), StoreError> {
    // (One write of the whole line: a reader finds it whole, or not yet.)
    let mut line = serde_json::to_vec(envelope)?;
    line.push(b'\n');
    file.write_all(&line)?;
    file.flush()?;
    Ok(())
}
