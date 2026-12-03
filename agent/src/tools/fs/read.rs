//! `fs_read`: a window of a text file's lines, numbered.

use std::fs;

use super::super::input::{READ_LINE_CAP, READ_LINE_MAX, ReadFile, bounded};
use super::super::output::{FileRead, Response, error};
use super::super::place::Place;
use super::safety::resolve_read_path;

/// The longest line shown whole.
pub(crate) const MAX_LINE_LEN: usize = 2000;
/// The most characters of content one read carries.
pub(crate) const MAX_CONTENT_CHARS: usize = 50_000;

pub(in crate::tools) fn execute(
    place: &Place,
    input: &ReadFile,
    allow_out_of_root: bool,
) -> Response {
    let path_arg = input.path.as_str();
    let resolved = match resolve_read_path(place, path_arg, allow_out_of_root) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let metadata = match fs::metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(_) if !resolved.exists() => return error(format!("`{path_arg}` does not exist")),
        Err(cause) => return error(format!("cannot read `{path_arg}`: {cause}")),
    };
    if metadata.is_dir() {
        return error(format!("`{path_arg}` is a directory, not a file"));
    }
    let content = match fs::read_to_string(&resolved) {
        Ok(content) => content,
        Err(cause) => return error(format!("cannot read `{path_arg}` as UTF-8 text: {cause}")),
    };
    let mut output = render(&content, input);
    place.reached(&resolved);
    if let Ok(mtime) = metadata.modified() {
        place.record_mtime(resolved, mtime);
    }
    output.path = path_arg.into();
    output.content_version = super::super::place::content_version(&metadata);
    Response::succeeded(output)
}

fn render(content: &str, input: &ReadFile) -> FileRead {
    let offset = usize::try_from(bounded(input.offset, 1, 1, u64::MAX)).unwrap_or(usize::MAX);
    let limit = bounded(input.limit, READ_LINE_CAP, 1, READ_LINE_MAX) as usize;
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start_index = offset.saturating_sub(1).min(total_lines);
    let requested_end_index = start_index.saturating_add(limit).min(total_lines);
    let mut truncated_line_count = 0usize;
    let mut rendered = String::new();
    let mut rendered_chars = 0usize;
    let mut rendered_line_count = 0usize;
    let mut capped_by_chars = false;
    for (position, line) in lines[start_index..requested_end_index].iter().enumerate() {
        let line_number = start_index + position + 1;
        let was_truncated = line.chars().count() > MAX_LINE_LEN;
        let text: String = line.chars().take(MAX_LINE_LEN).collect();
        let mut rendered_line = format!("{line_number:>6}\t{text}");
        if was_truncated {
            rendered_line.push_str(" …[line truncated]");
        }
        rendered_line.push('\n');
        let line_chars = rendered_line.chars().count();
        if rendered_chars.saturating_add(line_chars) > MAX_CONTENT_CHARS {
            capped_by_chars = true;
            break;
        }
        if was_truncated {
            truncated_line_count += 1;
        }
        rendered.push_str(&rendered_line);
        rendered_chars += line_chars;
        rendered_line_count += 1;
    }
    let end_index = start_index + rendered_line_count;
    let next_offset = (end_index < total_lines).then_some(end_index + 1);
    let mut notices = Vec::new();
    if let (true, Some(next)) = (capped_by_chars, next_offset) {
        notices.push(format!(
            "Output stopped at the {MAX_CONTENT_CHARS}-character cap after lines {}-{end_index} \
             of {total_lines}. Continue with `offset` {next}.",
            start_index + 1,
        ));
    } else if let (true, Some(next)) = (requested_end_index < total_lines, next_offset) {
        notices.push(format!(
            "Showing lines {}-{end_index} of {total_lines}. Continue with `offset` {next} or \
             pass a larger `limit`.",
            start_index + 1,
        ));
    } else if total_lines == 0 {
        notices.push("File is empty.".to_string());
    } else if start_index >= total_lines {
        notices.push(format!(
            "`offset` {offset} is beyond the end of the file ({total_lines} lines)."
        ));
    }
    if truncated_line_count > 0 {
        notices.push(format!(
            "{truncated_line_count} line(s) were longer than {MAX_LINE_LEN} characters and were \
             truncated."
        ));
    }
    FileRead {
        path: String::new(),
        content_version: None,
        start_line: start_index + 1,
        end_line: end_index,
        total_lines,
        truncated: next_offset.is_some() || truncated_line_count > 0,
        next_offset,
        content_chars: rendered_chars,
        notice: (!notices.is_empty()).then(|| notices.join(" ")),
        content: rendered,
    }
}
