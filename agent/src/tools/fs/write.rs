//! `fs_write`: a file's whole content, written; an existing file only once
//! the session has read it and it has not changed since.

use std::fs;

use super::super::input::WriteFile;
use super::super::output::{FileWritten, Response, error};
use super::super::place::Place;
use super::locks::FileLocks;
use super::safety::resolve_path;

pub(in crate::tools) fn execute(place: &Place, input: &WriteFile) -> Response {
    let path_arg = input.path.as_str();
    let content = input.content.as_str();
    let resolved = match resolve_path(place, path_arg) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let locks = FileLocks::acquire([resolved.clone()]);
    let _guards = locks.hold();
    let existed = resolved.exists();
    let mut before = None;
    if existed {
        if resolved.is_dir() {
            return error(format!("`{path_arg}` is a directory, not a file"));
        }
        if let Err(error) = super::check_staleness(place, &resolved, path_arg) {
            return error;
        }
        before = fs::read_to_string(&resolved).ok();
    } else if let Some(parent) = resolved.parent()
        && let Err(cause) = fs::create_dir_all(parent)
    {
        return error(format!(
            "failed to create parent directories for `{path_arg}`: {cause}"
        ));
    }
    if let Err(cause) = fs::write(&resolved, content) {
        return error(format!("failed to write `{path_arg}`: {cause}"));
    }
    let content_version = super::record(place, &resolved);
    let patch = match (existed, &before) {
        (true, None) => None,
        _ => super::patch::written(&resolved, before.as_deref(), content),
    };
    Response::succeeded(FileWritten {
        path: path_arg.into(),
        bytes_written: content.len(),
        created: !existed,
        content_version,
    })
    .with_patch(patch)
}
