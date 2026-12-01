//! The theme settings, an extension: the seed the shell's theme is
//! derived from, on controls. A pane of it keeps nothing: the seed is the
//! shell's (`horizon:ui/theme`).
//!
//! The view itself is `view`.
#![cfg(target_family = "wasm")]

mod view;

#[horizon_ui::plugin(name = "theme-settings", title = "Theme Settings", uses = ["theme"])]
mod theme_settings {
    pub mod pane {
        pub fn mount() -> horizon_ui::guest::Mounted {
            horizon_ui::guest::Mounted {
                view: crate::view::view(),
                title: None,
                run: None,
            }
        }
    }
}
