//! `fs_read`: a window of a text file's lines, numbered.

use std::fs;

use super::super::Working;
use super::super::input::{READ_LINE_CAP, READ_LINE_MAX, ReadFile, bounded};
use super::super::output::{FileRead, Response, error};
use super::safety::resolve_read_path;

/// The longest line shown whole.
pub(crate) const MAX_LINE_LEN: usize = 2000;
/// The most characters of content one read carries.
pub(crate) const MAX_CONTENT_CHARS: usize = 50_000;

pub(in crate::tools) fn execute(
    place: &Working,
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
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let window = Window::of(total_lines, input);
    let rendered = render_lines(&lines, &window);
    let end = window.start + rendered.line_count;
    let next = next_offset(end, total_lines);
    FileRead {
        path: String::new(),
        content_version: None,
        start_line: window.start + 1,
        end_line: end,
        total_lines,
        truncated: next.is_some() || rendered.truncated_lines > 0,
        next_offset: next,
        content_chars: rendered.chars,
        notice: notices(&window, &rendered, total_lines),
        content: rendered.text,
    }
}

/// The lines one read asks for: `limit` lines from `offset`, within the file.
struct Window {
    /// The line the read was asked to start at, 1-based.
    offset: usize,
    /// The index of the first line shown, 0-based.
    start: usize,
    /// The index one past the last line asked for, 0-based.
    requested_end: usize,
}

impl Window {
    fn of(total_lines: usize, input: &ReadFile) -> Self {
        let offset = usize::try_from(bounded(input.offset, 1, 1, u64::MAX)).unwrap_or(usize::MAX);
        let limit = bounded(input.limit, READ_LINE_CAP, 1, READ_LINE_MAX) as usize;
        let start = offset.saturating_sub(1).min(total_lines);
        Self {
            offset,
            start,
            requested_end: start.saturating_add(limit).min(total_lines),
        }
    }
}

/// What the lines of a window render to.
#[derive(Default)]
struct Rendered {
    text: String,
    chars: usize,
    line_count: usize,
    truncated_lines: usize,
    capped_by_chars: bool,
}

/// The window's lines, numbered and cut to the caps.
fn render_lines(lines: &[&str], window: &Window) -> Rendered {
    let mut rendered = Rendered::default();
    for (position, line) in lines[window.start..window.requested_end].iter().enumerate() {
        let (text, truncated) = numbered_line(line, window.start + position + 1);
        let chars = text.chars().count();
        if rendered.chars.saturating_add(chars) > MAX_CONTENT_CHARS {
            rendered.capped_by_chars = true;
            break;
        }
        if truncated {
            rendered.truncated_lines += 1;
        }
        rendered.text.push_str(&text);
        rendered.chars += chars;
        rendered.line_count += 1;
    }
    rendered
}

/// One line as a read shows it: its number and text, and whether the text was
/// cut at the line cap.
fn numbered_line(line: &str, number: usize) -> (String, bool) {
    let truncated = line.chars().count() > MAX_LINE_LEN;
    let text: String = line.chars().take(MAX_LINE_LEN).collect();
    let mut rendered = format!("{number:>6}\t{text}");
    if truncated {
        rendered.push_str(" …[line truncated]");
    }
    rendered.push('\n');
    (rendered, truncated)
}

/// Where a read of `total_lines` lines that ends at `end` continues, when the
/// file goes on.
fn next_offset(end: usize, total_lines: usize) -> Option<usize> {
    (end < total_lines).then_some(end + 1)
}

/// What the read says of where it stopped, if anything.
fn notices(window: &Window, rendered: &Rendered, total_lines: usize) -> Option<String> {
    let end = window.start + rendered.line_count;
    let next = next_offset(end, total_lines);
    let mut notices = Vec::new();
    if let (true, Some(next)) = (rendered.capped_by_chars, next) {
        notices.push(capped_notice(window.start, end, total_lines, next));
    } else if let (true, Some(next)) = (window.requested_end < total_lines, next) {
        notices.push(showing_notice(window.start, end, total_lines, next));
    } else if total_lines == 0 {
        notices.push("File is empty.".to_string());
    } else if window.start >= total_lines {
        notices.push(beyond_notice(window.offset, total_lines));
    }
    if rendered.truncated_lines > 0 {
        notices.push(truncated_notice(rendered.truncated_lines));
    }
    (!notices.is_empty()).then(|| notices.join(" "))
}

/// The notice of a read stopped at the character cap.
fn capped_notice(start: usize, end: usize, total_lines: usize, next: usize) -> String {
    format!(
        "Output stopped at the {MAX_CONTENT_CHARS}-character cap after lines {}-{end} \
         of {total_lines}. Continue with `offset` {next}.",
        start + 1,
    )
}

/// The notice of a window that stops short of the end of the file.
fn showing_notice(start: usize, end: usize, total_lines: usize, next: usize) -> String {
    format!(
        "Showing lines {}-{end} of {total_lines}. Continue with `offset` {next} or \
         pass a larger `limit`.",
        start + 1,
    )
}

/// The notice of a window that starts past the end of the file.
fn beyond_notice(offset: usize, total_lines: usize) -> String {
    format!("`offset` {offset} is beyond the end of the file ({total_lines} lines).")
}

/// The notice of lines cut at the line cap.
fn truncated_notice(lines: usize) -> String {
    format!(
        "{lines} line(s) were longer than {MAX_LINE_LEN} characters and were \
         truncated."
    )
}
