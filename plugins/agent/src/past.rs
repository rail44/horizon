//! The sessions of before one not started can be opened as, asked of its
//! person over the workspace: those its agent lists in the directory it is
//! to work in (ACP's `session/list` with a `cwd`), the one written to last
//! first, each by its title and how long ago that was
//! (`horizon_session_model::agent_display::past`). Typing narrows the
//! rows; Enter or a click picks one; Escape, or anything else that takes
//! the list away, picks none.

use std::cell::Cell;
use std::rc::Rc;

use horizon_components::{Picker, PickerRow};
use horizon_session_model::agent_display::past;
use horizon_session_model::agent_view::adapter::unix_epoch_ms;
use horizon_ui::{Callback, el, on_cleanup};

use crate::client;
use crate::wait::Slot;

mod styles {
    horizon_ui::css_module! {"
        .past-sessions { display: flex; flex-direction: column; width: 560px; max-height: 400px; }
    "}
}

/// The workspace's id of the session picked among those the agent `agent`
/// lists in `directory`; none when the list is taken away without one.
pub async fn ask(agent: &str, directory: &str) -> Result<Option<String>, String> {
    let sessions = client::past(agent, directory).await?;
    let picked = Slot::new();
    let waited = picked.clone();
    // The answer is the first given: a pick, or none as the list goes.
    let given = Rc::new(Cell::new(false));
    let answer = move |id: Option<String>| {
        if !given.replace(true) {
            picked.fill(id);
        }
    };
    horizon_ui::guest::modal(move |close| {
        let left = answer.clone();
        on_cleanup(move || left(None));
        let (choosing, leaving) = (close.clone(), close);
        let picker = Picker {
            rows: Callback::new(move |query: String| {
                (past::rows(&sessions, &query, unix_epoch_ms()).into_iter())
                    .map(|row| PickerRow {
                        value: row.id,
                        name: row.name,
                        about: row.about,
                        danger: false,
                        disabled: false,
                    })
                    .collect()
            }),
            on_pick: Callback::new(move |id: String| {
                answer(Some(id));
                choosing.close();
            }),
            enter: "open".to_string(),
            prompt: "session".into(),
            nothing: Some(past::NONE.into()),
            escape: (
                "close".to_string(),
                Some(Callback::new(move |()| leaving.close())),
            ),
        };
        el("div").class(styles::PAST_SESSIONS).child(picker)
    });
    Ok(waited.take().await)
}
