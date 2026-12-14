//! The sessions of before one not started can be opened as, asked of its
//! person over the workspace: those its agent lists in the directory it is
//! to work in (ACP's `session/list` with a `cwd`), the one written to last
//! first, each by its title and how long ago that was
//! (`horizon_session_model::agent_display::past`). Typing narrows the
//! rows; Enter or a click picks one; Escape, or anything else that takes
//! the list away, picks none.

use horizon_components::PickerRow;
use horizon_session_model::agent_display::past;
use horizon_session_model::agent_view::adapter::unix_epoch_ms;

use crate::client;

mod styles {
    horizon_ui::css_module! {"
        .past-sessions { display: flex; flex-direction: column; width: 560px; max-height: 400px; }
    "}
}

/// The workspace's id of the session picked among those the agent `agent`
/// lists in `directory`; none when the list is taken away without one.
pub async fn ask(agent: &str, directory: &str) -> Result<Option<String>, String> {
    let sessions = client::past(agent, directory).await?;
    let picked = crate::modal::ask(
        styles::PAST_SESSIONS,
        move |query: String| {
            (past::rows(&sessions, &query, unix_epoch_ms()).into_iter())
                .map(|row| PickerRow {
                    value: row.id,
                    name: row.name,
                    about: row.about,
                    danger: false,
                    disabled: false,
                })
                .collect()
        },
        "open",
        "session",
        Some(past::NONE),
    )
    .await;
    Ok(picked)
}
