//! The list of the workspace's sessions, an extension: the terminals and
//! the agents by the project each works in, what each is doing, and what
//! can be done to the chosen one. A pane of it keeps nothing: the
//! sessions are the shell's (`horizon:ui/sessions`), and so is what is
//! done to them (`horizon:ui/session-control`). The chosen session is
//! where the workspace shows its cursor, while the focus is in the list,
//! and otherwise it follows the workspace's cursor and focus
//! (`horizon:ui/workspace`).
//!
//! What the list is made of -- the order, what a search finds -- is
//! `list`, and the view is `view`.
#![cfg(target_family = "wasm")]

mod list;
mod view;

#[horizon_ui::plugin(
    name = "sessions",
    title = "Sessions",
    uses = [
        "sessions",
        "session-control",
        "modal",
        "workspace.focus",
        "workspace.cursor",
        "workspace.set-cursor",
        "workspace.watch"
    ]
)]
mod sessions {
    /// The list of the workspace's sessions.
    #[view(pane)]
    pub mod list {
        pub struct List;

        impl horizon_ui::Component for List {
            fn view(self) -> horizon_ui::El {
                crate::view::pane()
            }
        }
    }

    #[command(
        title = "Manage Sessions",
        description = "Open the list of sessions, to go to one or terminate it."
    )]
    pub fn manage_sessions() {
        horizon_ui::guest::modal(crate::view::over);
    }
}
