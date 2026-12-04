//! A session's title (docs/agent-oikit-runtime-design.md, "タイトル"): made
//! once, from the first thing the person asks, by `small_model` (the
//! session's own model when there is none), alongside the turn and at the
//! lowest effort, with no tools. A title that does not come within
//! [`TIMEOUT`] is not made; the client then names the session by its first
//! message, as it does until a title comes.

use std::time::Duration;

use oi_kit_provider_types::conversation::message::Message;
use serde::{Deserialize, Serialize};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use rmcp::model::Role;

use crate::parts::{Part, Show, Shown};
use crate::provider::Model;
use crate::record::{Folded, Record, State, fold};

/// The name a title is kept under in the record.
const PART: &str = "title";
/// How far into a record [`listed`] reads, in bytes: where the title made
/// from the first request is.
const LISTING_REACH: u64 = 256 * 1024;

/// A title given, and what gave it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Given {
    pub(crate) title: String,
    pub(crate) by: By,
}

/// What gave a session its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum By {
    /// A model, from the first request.
    Model,
    /// The `task` call that started the session: its description.
    Task,
}

impl Given {
    /// What the record keeps of the title.
    pub(crate) fn state(&self) -> State {
        State::of(PART, self)
    }
}

/// The title given last in `folded`.
pub(crate) fn of(folded: &Folded) -> Option<String> {
    (folded.states(PART).filter_map(read).last()).map(|given| given.title)
}

/// The title given last near the start of `record`; a cheap read for a
/// listing of every session.
pub(crate) fn listed(record: &Record) -> Option<String> {
    (record
        .states_within(PART, LISTING_REACH)
        .iter()
        .filter_map(read)
        .next_back())
    .map(|given| given.title)
}

fn read(value: &serde_json::Value) -> Option<Given> {
    serde_json::from_value(value.clone()).ok()
}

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

/// What makes a session's title: the model, when one is to make it, for
/// the session as its record is folded.
pub(crate) type Maker = Box<dyn Fn(&Folded) -> Option<Model> + Send + Sync>;

/// A session's title as a part of it: made once, from the first thing a
/// person asks, alongside the turn; shown again when the session resumes.
pub(crate) struct Titling {
    record: Record,
    maker: Maker,
    /// Whether a title was asked for here: a second request can come
    /// before the first is in the record.
    asked: AtomicBool,
    show: Mutex<Option<Show>>,
}

impl Titling {
    pub(crate) fn new(record: Record, maker: Maker) -> Self {
        Self {
            record,
            maker,
            asked: AtomicBool::new(false),
            show: Mutex::default(),
        }
    }

    fn folded(&self) -> Option<Folded> {
        Some(fold(&self.record.lines().ok()?))
    }
}

impl Part for Titling {
    fn show_to(&self, show: Show) {
        *self.show.lock().unwrap_or_else(PoisonError::into_inner) = Some(show);
    }

    fn resumed(&self) -> Vec<Shown> {
        (self.folded().as_ref().and_then(of).into_iter())
            .map(Shown::Title)
            .collect()
    }

    /// Makes the title when `text` is the first thing a person asks and
    /// the session has none yet.
    fn prompted(&self, text: &str) {
        let Some(folded) = self.folded() else {
            return;
        };
        let asked = (folded.conversation.iter()).any(|message| {
            message.role == Role::User && message.is_user_visible() && !message.is_tool_response()
        });
        if asked || of(&folded).is_some() || self.asked.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(model) = (self.maker)(&folded) else {
            return;
        };
        let (record, text) = (self.record.clone(), text.to_string());
        let show = (self.show.lock().unwrap_or_else(PoisonError::into_inner)).clone();
        tokio::spawn(async move {
            let Some(title) = title(&model, &text).await else {
                return;
            };
            let given = Given {
                title: title.clone(),
                by: By::Model,
            };
            if record.keep(given.state()).is_ok()
                && let Some(show) = show
            {
                show(Shown::Title(title));
            }
        });
    }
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
