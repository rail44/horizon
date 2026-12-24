//! Where a path a file tool is given lands, and whether that is inside what
//! the session may read or write without asking.

use std::path::{Component, Path, PathBuf};

use super::super::output::{Response, error};
use super::super::place::Place;

/// `requested` resolved against `root` and the file system: symlinks of its
/// existing part followed, `..` refused.
fn canonicalize(requested: &str, root: &Path) -> Result<PathBuf, Response> {
    let requested_path = match Path::new(requested).is_absolute() {
        true => PathBuf::from(requested),
        false => root.join(requested),
    };
    if (requested_path.components()).any(|component| matches!(component, Component::ParentDir)) {
        return Err(error(format!(
            "path `{requested}` contains `..` — pass a path without it"
        )));
    }
    let requested_path: PathBuf = requested_path.components().collect();
    let mut trailing = Vec::new();
    let mut existing = requested_path.as_path();
    while !existing.exists() {
        let (Some(file_name), Some(parent)) = (existing.file_name(), existing.parent()) else {
            return Err(error(format!(
                "path `{requested}` has no existing ancestor to resolve against"
            )));
        };
        trailing.push(file_name.to_owned());
        existing = parent;
    }
    let mut resolved = existing
        .canonicalize()
        .map_err(|cause| error(format!("failed to resolve `{requested}`: {cause}")))?;
    for name in trailing.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

#[derive(Clone, Copy)]
enum Confinement {
    /// The workspace root alone: where the file tools write.
    WorkspaceRoot,
    /// What the session may read without asking: the workspace root, the
    /// project's granted trees and the session's temporary directory.
    ReadableRoots,
}

fn in_temp_dir(place: &Place, resolved: &Path) -> bool {
    (place.temp_dir())
        .and_then(|dir| dir.canonicalize().ok())
        .is_some_and(|dir| resolved.starts_with(dir))
}

fn within(place: &Place, resolved: &Path, confinement: Confinement) -> bool {
    if resolved.starts_with(place.root()) {
        return true;
    }
    match confinement {
        Confinement::WorkspaceRoot => false,
        Confinement::ReadableRoots => {
            (place.grants().trees.iter()).any(|tree| resolved.starts_with(tree))
                || in_temp_dir(place, resolved)
        }
    }
}

fn resolve(
    place: &Place,
    requested: &str,
    allow_out_of_root: bool,
    confinement: Confinement,
) -> Result<PathBuf, Response> {
    let resolved = canonicalize(requested, place.root())?;
    if !allow_out_of_root && !within(place, &resolved, confinement) {
        return Err(error(format!(
            "path `{requested}` escapes the workspace root `{}` — the fs tools can only touch \
             paths inside the session's workspace; write scratch files inside the workspace \
             rather than in a host temp dir",
            place.root().display()
        )));
    }
    Ok(resolved)
}

/// Where a write of `requested` lands, refused outside the workspace root.
pub(in crate::tools) fn resolve_path(place: &Place, requested: &str) -> Result<PathBuf, Response> {
    resolve(place, requested, false, Confinement::WorkspaceRoot)
}

/// Where a read of `requested` lands; outside what the session may read
/// without asking only when `allow_out_of_root` (the call was approved).
pub(in crate::tools) fn resolve_read_path(
    place: &Place,
    requested: &str,
    allow_out_of_root: bool,
) -> Result<PathBuf, Response> {
    resolve(
        place,
        requested,
        allow_out_of_root,
        Confinement::ReadableRoots,
    )
}

/// Whether reading `requested` reaches outside what the session may read
/// without asking.
pub(in crate::tools) fn escapes_root(place: &Place, requested: &str) -> bool {
    canonicalize(requested, place.root())
        .is_ok_and(|resolved| !within(place, &resolved, Confinement::ReadableRoots))
}

/// Whether a write of `requested` lands inside the workspace root, and not
/// in the session's temporary directory: the repository's primary checkout
/// when the session works in it.
pub(in crate::tools) fn writes_root(place: &Place, requested: &str) -> bool {
    canonicalize(requested, place.root())
        .is_ok_and(|resolved| resolved.starts_with(place.root()) && !in_temp_dir(place, &resolved))
}

/// Whether `requested` lands in the workspace root's own `.git` (a plain
/// checkout's directory, or a linked worktree's pointer file).
pub(in crate::tools) fn is_in_git_metadata(place: &Place, requested: &str) -> bool {
    let dot_git = place.root().join(".git");
    if std::fs::symlink_metadata(&dot_git).is_err() {
        return false;
    }
    let Ok(resolved) = canonicalize(requested, place.root()) else {
        return false;
    };
    let dot_git = dot_git.canonicalize().unwrap_or(dot_git);
    resolved.starts_with(&dot_git)
}
