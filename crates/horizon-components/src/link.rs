//! An inline link whose destination is handled by the view.

use horizon_ui::Class;

mod styles {
    horizon_ui::css_module! {"
        .link { color: var(--accent); cursor: pointer; }
        .link:hover { text-decoration: underline; }
    "}
}

/// An inline link's look: the element it is put on holds the link's
/// content and does what a click on it does.
pub const LINK: Class = styles::LINK;
