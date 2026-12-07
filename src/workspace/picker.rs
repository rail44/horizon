//! The lists the shell shows to search and pick from: the palette, the
//! views a new pane can show, the configuration's layouts, and the places
//! a pane can be moved to. Each is a `horizon_components::Picker`, sized as
//! the workspace's lists are, and searches what it lists the same way.

use horizon_components::{Picker, PickerRow};
use horizon_ui::{Callback, Component, El};

use super::styles;

/// A list of the `rows` given for what is typed, with `picked` told the
/// value of the row picked: Enter says `enter`, and Escape closes the
/// list.
pub(super) fn view<T: 'static>(
    rows: impl Fn(String) -> Vec<PickerRow<T>> + 'static,
    picked: impl Fn(T) + 'static,
    enter: &str,
) -> El {
    Picker {
        rows: Callback::new(rows),
        on_pick: Callback::new(picked),
        enter: enter.to_string(),
        prompt: "Search...".into(),
        nothing: None,
        escape: ("close".to_string(), None),
    }
    .view()
    .class(styles::PICKER)
}

/// Whether `text` holds what is typed, in either case; with nothing typed,
/// everything does.
pub(super) fn holds(query: &str, text: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty() || text.to_ascii_lowercase().contains(&query)
}
