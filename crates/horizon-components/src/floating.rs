//! A surface that floats over what it is in: a menu's items, a select's
//! options, what is carried by the pointer.

use horizon_ui::Class;

mod styles {
    horizon_ui::css_module! {"
        .floating { border: var(--line) solid var(--border); border-radius: var(--radius-large);
                    background: var(--background); box-shadow: var(--shadow-popup); }
    "}
}

/// A floating surface's look: the ground, a line round it, its corners and
/// its shadow. The element it is put on says where it is and how large.
pub const FLOATING: Class = styles::FLOATING;
