//! The selection and hover treatment for a list row.

use horizon_ui::Class;

mod styles {
    horizon_ui::css_module! {"
        .list-row { border: var(--line) solid transparent; border-radius: var(--radius); }
        .list-row:hover { background: var(--hover); }
        .list-row.selected { border-color: var(--accent); }
    "}
}

/// A list row's look: a border of `--line` in either state, so that being
/// selected doesn't shift its contents. The element it is put on has the
/// row's layout and behavior.
pub const LIST_ROW: Class = styles::LIST_ROW;

/// The selected state of a [`LIST_ROW`], independent of keyboard focus.
pub const ROW_SELECTED: Class = styles::SELECTED;
