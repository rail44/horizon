//! Every fixed label the pane draws. The conversation's own text is data and
//! is never looked up here.

use super::Task;

/// The running session's state chip.
pub const RUNNING: &str = "Running";
pub const STOPPED: &str = "Stopped";
pub const FAILED: &str = "Failed";
pub const TOKEN_LIMIT: &str = "Token limit";
pub const REQUEST_LIMIT: &str = "Request limit";
pub const REFUSED: &str = "Refused";
pub const UNKNOWN: &str = "Unknown";
pub const BUSY: &str = "Busy";
pub const PAUSED: &str = "Paused";
pub const PLAN: &str = "Plan";
pub const ALL_DONE: &str = "All done";

/// How many of a plan's entries are not done yet.
pub fn left(count: usize) -> String {
    format!("{count} left")
}

/// A count of tokens, shortened: `950`, `12.3k`, `200k`, `1.2M`.
pub fn tokens(count: u64) -> String {
    let short = |value: f64, unit: &str| {
        let text = format!("{value:.1}");
        let text = text.strip_suffix(".0").unwrap_or(&text);
        format!("{text}{unit}")
    };
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => short(count as f64 / 1_000.0, "k"),
        _ => short(count as f64 / 1_000_000.0, "M"),
    }
}

/// A cost: dollars as `$0.42`, any other unit after its amount.
pub fn cost(amount: f64, currency: &str) -> String {
    match currency {
        "USD" => format!("${amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

/// Where a command asked for would run.
pub fn in_directory(cwd: &str) -> String {
    format!("in {cwd}")
}
pub const STOP: &str = "Stop";
pub const APPROVE: &str = "Approve";
pub const DENY: &str = "Deny";
/// The chip on the pending approval's row.
pub const APPROVAL_NEEDED: &str = "Approval needed";
pub const THINKING: &str = "Thinking";
pub const PLACEHOLDER: &str = "Write a message";
/// Said above the composer when an image is pasted for an agent that takes
/// none.
pub const NO_IMAGES: &str = "This agent takes no images";
/// Said above the composer when an image pasted is too large to attach.
pub const IMAGE_TOO_LARGE: &str = "This image is too large to attach";
/// Said in place of the files after an `@` while they are being listed.
pub const LISTING_FILES: &str = "Listing files";
/// Said in place of the files after an `@` when none matches.
pub const NO_FILES: &str = "No file matches";
pub const PLACEHOLDER_ENDED: &str = "This session has ended";
/// Said in the column of a session not started.
pub const NOT_STARTED: &str = "A message starts a new session.";
/// What opens a session of before in place of one not started.
pub const OPEN_PAST: &str = "Open a past session";
pub const PLACEHOLDER_UNREACHABLE: &str = "Runtime unreachable";
/// What follows the `Enter` key chip in the composer.
pub const SEND_HINT: &str = "to send";
pub const SESSION_ENDED: &str = "Session ended";
pub const RUNTIME_UNREACHABLE: &str = "Runtime unreachable";

/// A receipt line's count of failed calls.
pub fn failed_calls(count: usize) -> String {
    format!("{count} failed")
}

/// The line under an output whose tail was cut.
pub fn more_lines(count: usize) -> String {
    format!("… {count} more lines")
}

/// One background task's line.
pub fn task_line(task: &Task) -> String {
    format!(
        "Background · {} · {} · {}",
        task.description, task.elapsed, task.activity
    )
}

/// Every label the pane can draw, the counted ones at `count` and the task
/// line over `task`.
pub fn all(count: usize, task: &Task) -> Vec<String> {
    let mut all: Vec<String> = [
        RUNNING,
        STOPPED,
        FAILED,
        STOP,
        APPROVE,
        DENY,
        APPROVAL_NEEDED,
        THINKING,
        PLACEHOLDER,
        NO_IMAGES,
        IMAGE_TOO_LARGE,
        LISTING_FILES,
        NO_FILES,
        PLACEHOLDER_ENDED,
        PLACEHOLDER_UNREACHABLE,
        SEND_HINT,
        SESSION_ENDED,
        RUNTIME_UNREACHABLE,
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    all.extend([failed_calls(count), more_lines(count), task_line(task)]);
    all
}
