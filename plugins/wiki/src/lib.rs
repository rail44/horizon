//! The wiki view, an extension: a page of the project wiki with the
//! owner's comment threads anchored in it. A pane keeps the page's file,
//! which a link followed moves.
//!
//! The pages and the threads are files in Horizon's own data, which the
//! extension is lent to write in: a comment is a line appended to the
//! page's log. The extension hands it to the thread's agent session and
//! writes the answer back (`answer`).
//!
//! The view itself is `view`.
#![cfg(target_family = "wasm")]

mod answer;
mod navigation;
mod view;

#[horizon_ui::plugin(
    name = "wiki",
    title = "Wiki",
    access(read = ["/"], write = ["{data}/wiki"]),
    uses = ["horizon-ext:agent/sessions"]
)]
mod wiki {
    /// Answers what the owner has asked in a thread (`crate::answer`).
    #[call]
    pub async fn answer_thread(store: String, page: String, root: String) {
        crate::answer::answer_thread(store, page, root).await;
    }

    /// Answers what is left unanswered on a page (`crate::answer`).
    #[call]
    pub async fn settle_threads(store: String, page: String) {
        crate::answer::settle_threads(store, page).await;
    }

    pub mod pane {
        use std::path::PathBuf;

        use horizon_ui::guest::Mounted;
        use horizon_ui::{Accessor, Callback, Component, Setter};

        use crate::navigation::Navigation;
        use crate::view::Wiki;

        /// What a pane keeps: the file of the page it shows.
        #[derive(Clone)]
        pub struct State {
            pub path: Option<String>,
        }

        pub fn mount(state: Accessor<Option<State>>, set_state: Setter<Option<State>>) -> Mounted {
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
                view: Wiki {
                    path,
                    can_go_back: Accessor::from(move || navigation.can_go_back()),
                    on_follow: Callback::new(move |path| navigation.follow(path)),
                    on_back: Callback::new(move |()| navigation.back()),
                    open_url,
                }
                .view(),
                // The pane is titled for the page shown.
                title: Some(Accessor::from(move || {
                    path.with(|path| {
                        (path.as_deref().and_then(|path| path.file_name()))
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
                })),
                run: None,
            }
        }

        #[create]
        pub fn create(page: Option<String>, directory: WorkingDirectory) -> Result<State, String> {
            let page = page.unwrap_or_else(|| "index".to_string());
            let directory = PathBuf::from(directory.path());
            let store = horizon_wiki::Store::for_dir(&directory).ok_or_else(|| {
                format!("{} is not in a repository with a wiki", directory.display())
            })?;
            // Where a thread's agent session is to work.
            if let Some(root) = horizon_wiki::store::project_root(&directory) {
                let _ = store.remember_project(&root);
            }
            let path = store.page_path(&page).map_err(|error| error.to_string())?;
            if !path.is_file() {
                return Err(format!("the wiki has no page `{page}`"));
            }
            Ok(State {
                path: Some(path.to_string_lossy().into_owned()),
            })
        }
    }
}
