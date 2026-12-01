//! `fs_glob`: the files under a directory whose relative path matches a
//! glob.

use globset::Glob as GlobPattern;

use super::super::input::{GLOB_RESULT_LIMIT, Glob, bounded};
use super::super::output::{Matches, Response, error};
use super::super::place::Place;
use super::safety::resolve_read_path;
use super::traverse;

pub(in crate::tools) fn execute(place: &Place, input: &Glob, allow_out_of_root: bool) -> Response {
    let base_arg = input.base_path.as_str();
    let pattern = input.pattern.as_str();
    let limit =
        usize::try_from(bounded(input.limit, GLOB_RESULT_LIMIT, 1, u64::MAX)).unwrap_or(usize::MAX);
    let base = match resolve_read_path(place, base_arg, allow_out_of_root) {
        Ok(path) => path,
        Err(error) => return error,
    };
    if !base.is_dir() {
        return error(format!("`{base_arg}` is not a directory"));
    }
    let matcher = match GlobPattern::new(pattern) {
        Ok(glob) => glob.compile_matcher(),
        Err(cause) => return error(format!("invalid glob pattern `{pattern}`: {cause}")),
    };
    let mut matches = Vec::new();
    let mut total_matches = 0usize;
    let mut visited = 0usize;
    let mut scan_truncated = false;
    for entry in traverse::walk(&base) {
        if !entry
            .file_type()
            .is_some_and(|file_type| file_type.is_file())
        {
            continue;
        }
        if visited >= traverse::MAX_FILES {
            scan_truncated = true;
            break;
        }
        visited += 1;
        let relative = entry.path().strip_prefix(&base).unwrap_or(entry.path());
        if !matcher.is_match(relative) {
            continue;
        }
        total_matches += 1;
        if matches.len() < limit {
            matches.push(entry.path().display().to_string());
        }
    }
    Response::succeeded(Matches {
        base_path: base_arg.into(),
        pattern: pattern.into(),
        returned_count: matches.len(),
        total_matches,
        truncated: total_matches > matches.len(),
        matches,
        note: scan_truncated.then(|| traverse::scan_truncated_note(visited)),
    })
}
