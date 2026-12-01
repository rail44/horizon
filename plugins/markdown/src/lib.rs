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
        use std::path::PathBuf;

        use horizon_ui::guest::Mounted;
        use horizon_ui::{Accessor, Callback, Component, Setter};

        use crate::navigation::Navigation;
        use crate::view::Markdown;

        /// What a pane keeps: the file it shows.
        #[derive(Clone)]
        pub struct State {
            pub path: Option<String>,
        }

        #[derive(Clone, Copy)]
        pub enum Command {
            #[command(
                title = "Back",
                description = "Go back to the file a link was followed from."
            )]
            Back,
        }

        pub fn mount(
            state: Accessor<Option<State>>,
            set_state: Setter<Option<State>>,
        ) -> Mounted<Command> {
            let path = Accessor::from(move || {
                state.with(|state| state.as_ref()?.path.as_ref().map(PathBuf::from))
            });
            let navigation = Navigation::new(
                path,
                Callback::new(move |path: PathBuf| {
                    set_state.set(Some(State {
                        path: Some(path.to_string_lossy().into_owned()),
                    }))
                }),
            );
            let open_url = Callback::new(|url: String| horizon_ui::guest::open_url(&url));
            Mounted {
                view: Markdown {
                    path,
                    can_go_back: Accessor::from(move || navigation.can_go_back()),
                    on_follow: Callback::new(move |path| navigation.follow(path)),
                    on_back: Callback::new(move |()| navigation.back()),
                    open_url,
                }
                .view(),
                // The pane is titled for the file shown.
                title: Some(Accessor::from(move || {
                    path.with(|path| {
                        (path.as_deref().and_then(|path| path.file_name()))
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
                })),
                run: Some(Callback::new(move |command| match command {
                    Command::Back => navigation.back(),
                })),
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
