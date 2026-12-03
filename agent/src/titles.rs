//! A session's title (docs/agent-oikit-runtime-design.md, "タイトル"): made
//! once, from the first thing the person asks, by `small_model` (the
//! session's own model when there is none), alongside the turn and at the
//! lowest effort, with no tools. A title that does not come within
//! [`TIMEOUT`] is not made; the client then names the session by its first
//! message, as it does until a title comes.

use std::time::Duration;

use oi_kit_provider_types::conversation::message::Message;

use crate::provider::Model;

/// How long a title may take.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);
/// The most of the first message the model is given, in characters.
const MAX_INPUT: usize = 1_000;
/// The longest title kept, in characters.
const MAX_TITLE: usize = 80;

const SYSTEM: &str = "You name sessions of a coding agent for a list of them. Reply with \
the title alone, on one line: about three to seven words, in the language of the request, \
with no quotes and no closing punctuation. Keep file names, issue numbers and error codes \
as they are written. Name the request; do not answer it or carry it out.";

/// The title `model` gives a session whose first request is `request`;
/// `None` when it gives none in time.
pub(crate) async fn title(model: &Model, request: &str) -> Option<String> {
    let request: String = request.chars().take(MAX_INPUT).collect();
    let asked = [Message::user().with_text(format!("<request>\n{request}\n</request>"))];
    let answer = model.provider.complete(&model.config, SYSTEM, &asked, &[]);
    let (answer, _) = tokio::time::timeout(TIMEOUT, answer).await.ok()?.ok()?;
    cleaned(&answer.as_concat_text())
}

/// The title in `answer`: its first line with words, without quotes or a
/// closing mark, at most [`MAX_TITLE`] characters.
fn cleaned(answer: &str) -> Option<String> {
    let line = answer
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let quotes = |c: char| matches!(c, '"' | '\'' | '`' | '“' | '”' | '「' | '」');
    let marks = |c: char| matches!(c, '.' | '。' | '!' | '?' | '！' | '？');
    let mut line = line;
    loop {
        let trimmed = line.trim_matches(quotes).trim_end_matches(marks).trim();
        if trimmed == line {
            break;
        }
        line = trimmed;
    }
    let title: String = line.chars().take(MAX_TITLE).collect();
    (!title.is_empty()).then_some(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_its_answers_first_line_without_quotes_or_a_closing_mark() {
        assert_eq!(
            cleaned("\n  \"Fix the login bug.\"\nmore"),
            Some("Fix the login bug".into())
        );
        assert_eq!(
            cleaned("「ログインの不具合を直す」。"),
            Some("ログインの不具合を直す".into())
        );
        assert_eq!(cleaned("  \n \"\" "), None);
        assert_eq!(
            cleaned(&"a".repeat(200)).unwrap().chars().count(),
            MAX_TITLE
        );
    }
}
