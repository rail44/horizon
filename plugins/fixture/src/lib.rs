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
    access(fetch = ["first.example", "second.example"], start = true, workspace = true),
    uses = [
        "horizon-ext:fixture-provider/counter",
        "horizon-ext:agent/sessions",
        "horizon-ext:credentials/http"
    ]
)]
mod fixture {
    /// What a sum was worked out over.
    #[background]
    pub struct Summed {
        pub sum: u64,
        pub of: Vec<u64>,
    }

    /// The sum of what is below `n`, worked out over `milliseconds`
    /// without a pause.
    #[background]
    pub async fn sum(n: u64, milliseconds: u32) -> Result<Summed, String> {
        let began = std::time::Instant::now();
        let mut turns = 0u64;
        while began.elapsed().as_millis() < u128::from(milliseconds) {
            turns = std::hint::black_box(turns.wrapping_add(1));
        }
        Ok(Summed {
            sum: (0..n).sum(),
            of: (0..n).collect(),
        })
    }

    /// Makes an element, which what is in the background cannot.
    #[background]
    pub async fn draw() {
        let _ = horizon_ui::el("div");
    }

    #[command(
        title = "Show Over, Alone",
        description = "Put a view over the workspace, with no pane."
    )]
    pub fn show_over_alone() {
        crate::views::show_over();
    }

    #[command(
        title = "End Session",
        description = "Ask the shell to end the session it is given."
    )]
    pub fn end_session(session: String) {
        horizon_ui::guest::bindings::horizon::ui::session_control::terminate(&session);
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

    /// How many sessions the workspace holds, which its manifest says it
    /// reads.
    #[command(
        title = "Count Sessions",
        description = "Count the sessions of the workspace."
    )]
    pub fn count_sessions() -> Result<String, String> {
        let (state, _) = horizon_ui::guest::bindings::horizon::ui::workspace::workspace();
        Ok(state.sessions.len().to_string())
    }

    #[command(
        title = "Count Words",
        description = "Answer how many words it is given; none is refused."
    )]
    pub async fn count_words(words: String) -> Result<String, String> {
        match words.split_whitespace().count() {
            0 => Err("no words to count".to_string()),
            counted => Ok(counted.to_string()),
        }
    }

    /// One of the fixture's views, by its name. (Its icon: a circle.)
    #[view(pane, icon = "icon.svg")]
    pub mod named {
        use horizon_ui::commands::Command;
        use horizon_ui::guest::Place;
        use horizon_ui::{Accessor, Component, El};

        /// What a pane keeps: which of the views it shows.
        #[derive(Clone)]
        pub struct State {
            pub view: String,
        }

        pub struct Named {
            pub state: Accessor<State>,
        }

        impl Component for Named {
            fn view(self) -> El {
                // (Its view does not change what it shows.)
                let Named { state } = self;
                let view = state.with_untracked(|state| state.view.clone());
                crate::views::view(&view)
                    .unwrap_or_else(|| horizon_ui::el("div"))
                    .commands(vec![
                        Command::new("show-over", "Show Over", crate::views::show_over)
                            .description("Put a view over the workspace."),
                        Command::new("show-words-beside", "Show Words Beside", || {
                            show_words("beside", Place::Beside)
                        }),
                        Command::new("show-words-aside", "Show Words Aside", || {
                            show_words("aside", Place::Aside)
                        }),
                        Command::new("show-words-here", "Show Words Here", || {
                            show_words("here", Place::Here)
                        }),
                        Command::new("show-words-in-a-new-tab", "Show Words in a New Tab", || {
                            show_words("in a new tab", Place::NewTab)
                        }),
                    ])
            }
        }

        /// The fixture's other view, on `words`, where `place` says.
        fn show_words(words: &str, place: Place) {
            let state = super::words::State {
                words: words.to_string(),
            };
            horizon_ui::guest::show(&state, place);
        }

        #[create]
        pub fn create(view: String) -> Result<State, String> {
            match crate::views::NAMES.contains(&view.as_str()) {
                true => Ok(State { view }),
                false => Err(format!("the fixture has no view named `{view}`")),
            }
        }
    }

    /// The words another view of the fixture's shows it, beside it, in
    /// its place or in a new tab.
    #[view(pane, title = "Words")]
    pub mod words {
        use horizon_ui::{Accessor, Component, El, el};

        #[derive(Clone)]
        pub struct State {
            pub words: String,
        }

        pub struct Words {
            pub state: Accessor<State>,
        }

        impl Component for Words {
            fn view(self) -> El {
                let Words { state } = self;
                let words = move || state.with(|state| format!("words {}", state.words));
                el("div").attr("tabindex", "0").text(words)
            }
        }
    }
}
