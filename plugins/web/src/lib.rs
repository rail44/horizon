//! A web page in a pane: an address to type, and under it the page, which
//! a program of its own draws (`horizon:ui/drawing`). The program is
//! `horizon-web-engine` (`engine/`), or the one the extension's settings
//! name (`program`, a command).
//!
//! What is here is what is the extension's: which program, the address,
//! and what the pane keeps. The page's picture, and what its person does
//! to it, go between the program and the shell.
#![cfg(target_family = "wasm")]

mod view;

#[horizon_ui::plugin(name = "web", title = "Web", access(start = true))]
mod web {
    /// A pane's view of a page.
    #[view(
        pane,
        icon = "../../crates/horizon-components/icons/phosphor/app-window.svg"
    )]
    pub mod page {
        use horizon_ui::{Accessor, Callback, Component, El};

        /// What a pane keeps: the page it is on.
        #[derive(Clone)]
        pub struct State {
            pub url: String,
        }

        pub struct Page {
            /// What the workspace keeps of the pane.
            pub state: Accessor<State>,
            /// Told the state to keep.
            pub on_state: Callback<State>,
        }

        impl Component for Page {
            fn view(self) -> El {
                let Page { state, on_state } = self;
                crate::view::page(
                    state.with_untracked(|state| state.url.clone()),
                    Callback::new(move |url| on_state.run(State { url })),
                )
            }
        }

        #[create]
        pub fn create(url: String) -> State {
            State { url }
        }
    }
}
