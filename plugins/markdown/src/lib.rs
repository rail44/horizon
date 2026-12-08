//! The Markdown view, an extension: a pane keeps the file it shows,
//! which a link followed moves, and `back` goes back along the links.
//! The view itself is `view`.
//!
//! The module below is all there is of the extension's shape: its WIT
//! world, its exports and its manifest are made from it
//! (`horizon_ui::plugin`).
#![cfg(target_family = "wasm")]

mod view;

#[horizon_ui::plugin(name = "markdown", title = "Markdown", access(read = ["/"]))]
mod markdown {
    /// A pane's view of a Markdown file, which a link followed moves.
    #[view(
        pane,
        icon = "../../crates/horizon-components/icons/phosphor/file-text.svg"
    )]
    pub mod document {
        use std::path::PathBuf;

        use horizon_components::Navigation;
        use horizon_ui::commands::Command;
        use horizon_ui::{Accessor, Callback, Component, El};

        use crate::view::Markdown;

        /// What a pane keeps: the file it shows.
        #[derive(Clone)]
        pub struct State {
            pub path: Option<String>,
        }

        pub struct Document {
            /// What the workspace keeps of the pane.
            pub state: Accessor<State>,
            /// Told the state to keep.
            pub on_state: Callback<State>,
        }

        impl Component for Document {
            fn view(self) -> El {
                let Document { state, on_state } = self;
                let path = Accessor::from(move || {
                    state.with(|state| state.path.as_ref().map(PathBuf::from))
                });
                let navigation = Navigation::new(
                    path,
                    Callback::new(move |path: PathBuf| {
                        on_state.run(State {
                            path: Some(path.to_string_lossy().into_owned()),
                        })
                    }),
                );
                let open_url = Callback::new(|url: String| horizon_ui::guest::open_url(&url));
                Markdown {
                    path,
                    can_go_back: Accessor::from(move || navigation.can_go_back()),
                    on_follow: Callback::new(move |path| navigation.follow(path)),
                    on_back: Callback::new(move |()| navigation.back()),
                    open_url,
                }
                .view()
                .commands(vec![
                    Command::new("back", "Back", move || navigation.back())
                        .description("Go back to the file a link was followed from."),
                ])
                // The pane is titled for the file shown.
                .title(move || {
                    path.with(|path| {
                        (path.as_deref().and_then(|path| path.file_name()))
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
                })
            }
        }

        #[create(file(types = ["text/markdown"]))]
        pub fn create(file: File) -> State {
            State {
                path: Some(file.path()),
            }
        }
    }
}
