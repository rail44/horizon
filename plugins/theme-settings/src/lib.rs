//! The theme settings, an extension: the seed the shell's theme is
//! derived from, on controls. A pane of it keeps nothing: the seed is the
//! shell's (`horizon:ui/theme`).
//!
//! The view itself is `view`.
#![cfg(target_family = "wasm")]

mod view;

#[horizon_ui::plugin(
    name = "theme-settings",
    title = "Theme Settings",
    access(theme = true)
)]
mod theme_settings {
    /// The theme's seed, to change and save.
    #[view(
        pane,
        icon = "../../crates/horizon-components/icons/phosphor/palette.svg"
    )]
    pub mod settings {
        pub struct Settings;

        impl horizon_ui::Component for Settings {
            fn view(self) -> horizon_ui::El {
                crate::view::view()
            }
        }
    }
}
