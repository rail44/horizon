//! The file tools: `fs_read`, `fs_glob`, `fs_grep`, `fs_write`, `fs_edit`.

mod edit;
mod glob;
pub(super) mod grep;
mod locks;
mod patch;
pub(super) mod read;
pub(super) mod safety;
mod traverse;
mod write;

use std::path::Path;

use super::output::{Response, error};
use super::place::Place;

pub(super) use edit::execute as edit;
pub(super) use glob::execute as glob;
pub(super) use grep::execute as grep;
pub(super) use read::execute as read;
pub(super) use write::execute as write;

/// Whether `resolved` is unchanged since the session last read or wrote
/// it; why not, as the model is told.
fn check_staleness(place: &Place, resolved: &Path, display_path: &str) -> Result<(), Response> {
    let Some(recorded) = place.recorded_mtime(resolved) else {
        return Err(error(format!(
            "`{display_path}` has not been read this session — read it first"
        )));
    };
    let current = std::fs::metadata(resolved)
        .and_then(|metadata| metadata.modified())
        .map_err(|cause| error(format!("cannot stat `{display_path}`: {cause}")))?;
    if current != recorded {
        return Err(error(format!(
            "`{display_path}` changed on disk — read it again"
        )));
    }
    Ok(())
}

/// Records `resolved`'s version as the session now knows it; the version.
fn record(place: &super::Working, resolved: &Path) -> Option<String> {
    place.reached(resolved);
    let metadata = std::fs::metadata(resolved).ok()?;
    if let Ok(mtime) = metadata.modified() {
        place.record_mtime(resolved.to_path_buf(), mtime);
    }
    super::place::content_version(&metadata)
}

/// Records, from what earlier calls answered, the version each file was at
/// when the session last read, wrote or edited it, so a session started
/// again over its record edits what it read before without reading it
/// again, unless the file changed since.
pub(crate) fn restore_versions<'a>(
    place: &Place,
    answered: impl IntoIterator<Item = (&'a str, &'a serde_json::Value)>,
) {
    for (tool, output) in answered {
        let versions: Vec<(&str, &str)> = match tool {
            "fs_read" | "fs_write" => (output.get("path").and_then(|path| path.as_str()))
                .zip(
                    output
                        .get("content_version")
                        .and_then(|version| version.as_str()),
                )
                .into_iter()
                .collect(),
            "fs_edit" => (output.get("edits").and_then(|edits| edits.as_array()))
                .into_iter()
                .flatten()
                .filter_map(|receipt| {
                    (receipt.get("path").and_then(|path| path.as_str())).zip(
                        receipt
                            .get("content_version")
                            .and_then(|version| version.as_str()),
                    )
                })
                .collect(),
            _ => continue,
        };
        for (path, version) in versions {
            if let (Some(mtime), Ok(resolved)) = (
                super::place::version_mtime(version),
                safety::resolve_read_path(place, path, true),
            ) {
                place.record_mtime(resolved, mtime);
            }
        }
    }
}
