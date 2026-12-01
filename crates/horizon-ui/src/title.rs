//! What a view says the pane it is in is called: kept in an attribute on
//! an element of the view ([`ATTRIBUTE`]), which the shell reads from the
//! document, as it reads the view's keys and commands.

use crate::El;
use crate::value::Value;

/// The attribute a view's element keeps its pane's title in.
pub const ATTRIBUTE: &str = "data-title";

impl El {
    /// The title of the pane this element's view is in, as it follows
    /// what the view shows: a value, or a closure that reads signals (as
    /// [`El::text`]). Said once, on the view's root; where it is empty,
    /// the pane keeps the title it had.
    pub fn title(self, title: impl Value<String>) -> Self {
        self.attr(ATTRIBUTE, title)
    }
}
