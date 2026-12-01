//! `fs_grep`: the lines matching a regular expression in a file or under a
//! directory, each with where it is and what it says.

use std::fs;
use std::path::Path;

use globset::{Glob, GlobMatcher};
use regex::Regex;

use super::super::input::{GREP_RESULT_LIMIT, Grep, bounded};
use super::super::output::{Location, Matches, Response, error};
use super::super::place::Place;
use super::safety::resolve_read_path;
use super::traverse;

const MAX_OUTPUT_CHARS: usize = 50_000;
/// The longest line a match shows whole.
pub(crate) const MAX_LINE_CHARS: usize = 500;
/// How much one search reads at most.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default)]
struct Results {
    visited: usize,
    scan_truncated: bool,
    matches: Vec<Location>,
    total_matches: usize,
    bytes_read: u64,
    rendered_chars: usize,
    output_capped: bool,
}

fn location(path: &Path, line_number: usize, line: &str) -> Location {
    Location {
        path: path.display().to_string(),
        line_number,
        line: line.chars().take(MAX_LINE_CHARS).collect(),
        line_truncated: line.chars().count() > MAX_LINE_CHARS,
    }
}

fn scan_file(path: &Path, regex: &Regex, limit: usize, results: &mut Results) {
    // A binary or non-UTF-8 file is skipped rather than refused.
    let Ok(content) = fs::read_to_string(path) else {
        return;
    };
    results.bytes_read += content.len() as u64;
    for (index, line) in content.lines().enumerate() {
        if !regex.is_match(line) {
            continue;
        }
        results.total_matches += 1;
        if results.matches.len() >= limit || results.output_capped {
            continue;
        }
        let candidate = location(path, index + 1, line);
        let candidate_chars =
            serde_json::to_string(&candidate).map_or(0, |text| text.chars().count());
        if results.rendered_chars.saturating_add(candidate_chars) > MAX_OUTPUT_CHARS {
            results.output_capped = true;
            continue;
        }
        results.rendered_chars += candidate_chars;
        results.matches.push(candidate);
    }
}

pub(in crate::tools) fn execute(place: &Place, input: &Grep, allow_out_of_root: bool) -> Response {
    let base_arg = input.base_path.as_str();
    let pattern = input.pattern.as_str();
    let limit =
        usize::try_from(bounded(input.limit, GREP_RESULT_LIMIT, 1, u64::MAX)).unwrap_or(usize::MAX);
    let base = match resolve_read_path(place, base_arg, allow_out_of_root) {
        Ok(path) => path,
        Err(error) => return error,
    };
    if !base.is_dir() && !base.is_file() {
        return error(format!("`{base_arg}` is not a file or directory"));
    }
    let regex = match Regex::new(pattern) {
        Ok(regex) => regex,
        Err(cause) => return error(format!("invalid regex `{pattern}`: {cause}")),
    };
    let matcher = match input.glob.as_deref().map(Glob::new) {
        None => None,
        Some(Ok(glob)) => Some(glob.compile_matcher()),
        Some(Err(cause)) => {
            let glob = input.glob.as_deref().unwrap_or_default();
            return error(format!("invalid glob pattern `{glob}`: {cause}"));
        }
    };
    let results = scan(&base, &regex, matcher.as_ref(), limit);
    let mut note = Vec::new();
    if results.scan_truncated {
        note.push(traverse::scan_truncated_note(results.visited));
    }
    if results.output_capped {
        note.push(format!(
            "Returned matches stopped at the {MAX_OUTPUT_CHARS}-character output cap; narrow \
             the path or pattern."
        ));
    }
    let returned_count = results.matches.len();
    Response::succeeded(Matches {
        base_path: base_arg.into(),
        pattern: pattern.into(),
        returned_count,
        total_matches: results.total_matches,
        truncated: results.total_matches > returned_count
            || results.output_capped
            || results.scan_truncated,
        matches: results.matches,
        note: (!note.is_empty()).then(|| note.join(" ")),
    })
}

fn scan(base: &Path, regex: &Regex, matcher: Option<&GlobMatcher>, limit: usize) -> Results {
    let mut results = Results::default();
    if base.is_file() {
        if matcher.is_none_or(|matcher| matcher.is_match(base.file_name().unwrap_or_default())) {
            results.visited = 1;
            scan_file(base, regex, limit, &mut results);
        }
        return results;
    }
    for entry in traverse::walk(base) {
        if !entry
            .file_type()
            .is_some_and(|file_type| file_type.is_file())
        {
            continue;
        }
        if results.visited >= traverse::MAX_FILES || results.bytes_read >= MAX_BYTES {
            results.scan_truncated = true;
            break;
        }
        results.visited += 1;
        let relative = entry.path().strip_prefix(base).unwrap_or(entry.path());
        if matcher.is_some_and(|matcher| !matcher.is_match(relative)) {
            continue;
        }
        scan_file(entry.path(), regex, limit, &mut results);
    }
    results
}
