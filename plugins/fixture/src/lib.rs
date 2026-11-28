//! Views the shell's tests drive the host of extensions with
//! (`tests/preview.rs`): each small, and each there for one thing the
//! host does for a guest. A pane of it is made on the view's name.
//!
//! The shell does not come with it.
#![cfg(target_family = "wasm")]

mod views;

#[horizon_ui::plugin(
    name = "fixture",
    title = "Fixture",
    uses = [
        "modal",
        "workspace",
        "agent-program",
        "horizon-ext:fixture-provider/counter",
        "horizon-ext:agent/sessions"
    ]
)]
mod fixture {
    /// Run apart from the view (the view `calls` runs it): done once the
    /// keys have gone from a pane with no session (the view's) to one with
    /// a session.
    #[call]
    pub async fn wait_for_focus(note: String) {
        let _ = note;
        let watching = horizon_ui::guest::bindings::horizon::ui::workspace::Watch::new();
        let mut left_a_session = false;
        loop {
            match horizon_ui::guest::focus() {
                None => left_a_session = true,
                Some(_) if left_a_session => return,
                Some(_) => {}
            }
            watching.changed().await;
        }
    }

    #[command(
        title = "Show Over, Alone",
        description = "Put a view over the workspace, with no pane."
    )]
    pub fn show_over_alone() {
        crate::views::show_over();
    }

    #[command(title = "Do Nothing", description = "Carry out nothing.")]
    pub fn do_nothing() {}

    #[command(
        title = "Show Words Over",
        description = "Put the words it is given over the workspace."
    )]
    pub fn show_words_over(words: String, times: u32) {
        crate::views::show_words_over(&words.repeat(times as usize));
    }

    pub mod pane {
        use std::cell::RefCell;

        /// What a pane keeps: which of the views it shows.
        pub struct State {
            pub view: String,
        }

        thread_local! {
            static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
        }

        pub fn mount(state: Option<State>) -> u64 {
            let view = state.map_or_default(|state| state.view);
            SHOWN.with(|shown| *shown.borrow_mut() = view.clone());
            let mounted = horizon_ui::guest::mount(|| crate::views::view(&view));
            mounted.unwrap_or_default()
        }

        pub fn state() -> State {
            State {
                view: SHOWN.with(|shown| shown.borrow().clone()),
            }
        }

        #[create]
        pub fn create(view: String) -> Result<State, String> {
            match crate::views::NAMES.contains(&view.as_str()) {
                true => Ok(State { view }),
                false => Err(format!("the fixture has no view named `{view}`")),
            }
        }

        #[command(title = "Show Over", description = "Put a view over the workspace.")]
        pub fn show_over() {
            crate::views::show_over();
        }
    }
}
