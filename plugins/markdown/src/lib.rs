//! The Markdown view, an extension: a pane keeps the file it shows,
//! which a link followed moves, and `back` goes back along the links.
//! The view itself is `view`.
//!
//! The module below is all there is of the extension's shape: its WIT
//! world, its exports and its manifest are made from it
//! (`horizon_ui::plugin`).
#![cfg(target_family = "wasm")]

mod navigation;
mod view;

#[horizon_ui::plugin(name = "markdown", title = "Markdown", access(read = ["/"]))]
mod markdown {
    pub mod pane {
        use std::cell::Cell;
        use std::path::PathBuf;

        use horizon_ui::reactive_graph::effect::Effect;
        use horizon_ui::reactive_graph::traits::{Get, GetUntracked};
        use horizon_ui::reactive_graph::wrappers::read::Signal;
        use horizon_ui::{Callback, Component};

        use crate::navigation::Navigation;
        use crate::view::Markdown;

        /// What a pane keeps: the file it shows.
        pub struct State {
            pub path: Option<String>,
        }

        thread_local! {
            /// Which file the pane shows, and the way back: what the view
            /// is given, and what the pane's state and commands read.
            static NAVIGATION: Cell<Option<Navigation>> = const { Cell::new(None) };
        }

        pub fn mount(state: Option<State>) -> u64 {
            let path = state.and_then(|state| state.path).map(PathBuf::from);
            let mounted = horizon_ui::guest::mount(|| {
                let navigation = Navigation::new(path);
                NAVIGATION.set(Some(navigation));
                // The pane is titled for the file shown.
                Effect::new(move |_| {
                    let path = navigation.path.get();
                    if let Some(name) = path.as_deref().and_then(|path| path.file_name()) {
                        horizon_ui::guest::set_title(&name.to_string_lossy());
                    }
                });
                let open_url = Callback::new(|url: String| horizon_ui::guest::open_url(&url));
                Some(
                    Markdown {
                        path: navigation.path.into(),
                        can_go_back: Signal::derive(move || navigation.can_go_back()),
                        on_follow: Callback::new(move |path| navigation.follow(path)),
                        on_back: Callback::new(move |()| navigation.back()),
                        open_url,
                    }
                    .view(),
                )
            });
            mounted.unwrap_or_default()
        }

        pub fn state() -> State {
            let path = NAVIGATION
                .get()
                .and_then(|navigation| navigation.path.get_untracked());
            State {
                path: path.map(|path| path.to_string_lossy().into_owned()),
            }
        }

        #[create(file(types = ["text/markdown"]))]
        pub fn create(file: File) -> State {
            State {
                path: Some(file.path()),
            }
        }

        #[command(
            title = "Back",
            description = "Go back to the file a link was followed from."
        )]
        pub fn back() {
            if let Some(navigation) = NAVIGATION.get() {
                navigation.back();
            }
        }
    }
}
