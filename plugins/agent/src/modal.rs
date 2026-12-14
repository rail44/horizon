//! A question asked of the extension's person over the workspace, answered
//! by picking one of a list: the answer is the first given -- a pick, or
//! none as the list goes, whether Escape or anything else takes it away.
//! What is asked, and the rows, are the asker's (`chooser.rs`,
//! `past.rs`).

use std::cell::Cell;
use std::rc::Rc;

use horizon_components::{Picker, PickerRow};
use horizon_ui::{Callback, Class, el, on_cleanup};

use crate::wait::Slot;

/// Asks over the workspace which of the rows `rows` gives for what is typed
/// is picked, the list in a div of `class`: `enter` says what a pick does,
/// `prompt` what the field says while nothing is typed, and `nothing` what
/// the list says while no row matches. The answer is the first given: a
/// pick, or none as the list goes.
pub async fn ask(
    class: Class,
    rows: impl Fn(String) -> Vec<PickerRow<String>> + 'static,
    enter: &str,
    prompt: &str,
    nothing: Option<&str>,
) -> Option<String> {
    let picked = Slot::new();
    let waited = picked.clone();
    // The answer is the first given: a pick, or none as the list goes.
    let given = Rc::new(Cell::new(false));
    let answer = move |value: Option<String>| {
        if !given.replace(true) {
            picked.fill(value);
        }
    };
    horizon_ui::guest::modal(move |close| {
        let left = answer.clone();
        on_cleanup(move || left(None));
        let (choosing, leaving) = (close.clone(), close);
        let picker = Picker {
            rows: Callback::new(rows),
            on_pick: Callback::new(move |value: String| {
                answer(Some(value));
                choosing.close();
            }),
            enter: enter.to_string(),
            prompt: prompt.into(),
            nothing: nothing.map(|nothing| nothing.into()),
            escape: (
                "close".to_string(),
                Some(Callback::new(move |()| leaving.close())),
            ),
        };
        el("div").class(class).child(picker)
    });
    waited.take().await
}
