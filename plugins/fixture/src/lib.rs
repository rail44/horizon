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
        use horizon_ui::guest::Mounted;
        use horizon_ui::{Accessor, Callback, Setter};

        /// What a pane keeps: which of the views it shows.
        #[derive(Clone)]
        pub struct State {
            pub view: String,
        }

        #[derive(Clone, Copy)]
        pub enum Command {
            #[command(title = "Show Over", description = "Put a view over the workspace.")]
            ShowOver,
        }

        pub fn mount(state: Accessor<Option<State>>, _: Setter<Option<State>>) -> Mounted<Command> {
            let view = state.with_untracked(|state| state.as_ref().map(|state| state.view.clone()));
            Mounted {
                view: crate::views::view(&view.unwrap_or_default())
                    .unwrap_or_else(|| horizon_ui::el("div")),
                title: None,
                run: Some(Callback::new(|command| match command {
                    Command::ShowOver => crate::views::show_over(),
                })),
            }
        }

        #[create]
        pub fn create(view: String) -> Result<State, String> {
            match crate::views::NAMES.contains(&view.as_str()) {
                true => Ok(State { view }),
                false => Err(format!("the fixture has no view named `{view}`")),
            }
        }
    }
}
