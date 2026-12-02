//! The session's other options, over the workspace: every config option
//! that is neither its model nor its effort (its approval mode, a switch of
//! the agent's own), as the session offers them. A select lists its
//! entries as a step of its own; a boolean is turned over when it is
//! picked. Typing narrows the rows; Enter or a click picks one, Escape
//! steps back or leaves.

use horizon_components::{Picker, PickerRow};
use horizon_session_model::agent_model::{OptionValue, OtherOption};
use horizon_ui::{Accessor, Callback, Component, Keyed, el, signal};

use crate::agent::exports::horizon_ext::agent::sessions::GuestSession;
use crate::shown::Showing;

mod styles {
    horizon_ui::css_module! {"
        .options-picker { display: flex; flex-direction: column; width: 560px; max-height: 400px; }
    "}
}

/// Which list the picker shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Options,
    Entries(usize),
}

/// A step is told apart by which it is: another is made anew, empty of
/// what was typed into the one before.
impl Keyed for Stage {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

#[derive(Clone)]
enum Pick {
    Entries(usize),
    Set { option: String, value: String },
    Turn { option: String, to: bool },
}

fn holds(text: &str, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty() || text.to_ascii_lowercase().contains(&query)
}

fn row(value: Pick, name: String, about: String) -> PickerRow<Pick> {
    PickerRow {
        value,
        name,
        about,
        danger: false,
        disabled: false,
    }
}

fn rows(stage: Stage, query: &str, options: &[OtherOption]) -> Vec<PickerRow<Pick>> {
    match stage {
        Stage::Options => (options.iter().enumerate())
            .filter(|(_, option)| holds(&option.name, query))
            .map(|(place, option)| match &option.value {
                OptionValue::Select { current, .. } => row(
                    Pick::Entries(place),
                    option.name.clone(),
                    current.name.clone(),
                ),
                OptionValue::Boolean(on) => row(
                    Pick::Turn {
                        option: option.config_id.clone(),
                        to: !on,
                    },
                    option.name.clone(),
                    if *on { "on" } else { "off" }.to_string(),
                ),
            })
            .collect(),
        Stage::Entries(place) => (options.get(place).into_iter())
            .flat_map(|option| match &option.value {
                OptionValue::Select { current, choices } => (choices.iter())
                    .filter(|choice| holds(&choice.name, query))
                    .map(|choice| {
                        let about = match choice.value == current.value {
                            true => "current".to_string(),
                            false => String::new(),
                        };
                        let pick = Pick::Set {
                            option: option.config_id.clone(),
                            value: choice.value.clone(),
                        };
                        row(pick, choice.name.clone(), about)
                    })
                    .collect(),
                OptionValue::Boolean(_) => Vec::new(),
            })
            .collect(),
    }
}

/// Opens the picker over the session the pane shows (`showing`).
pub fn open(showing: &Showing) {
    let (options, session) = (showing.options, showing.session.clone());
    horizon_ui::guest::modal(move |close| {
        let (stage, set_stage) = signal(Stage::Options);
        let step = move |at: Stage| {
            let (close, leaving, session) = (close.clone(), close.clone(), session.clone());
            Picker {
                // The rows, as the session's options change while it is
                // open.
                rows: Callback::new(move |query: String| {
                    options.with(|options| rows(at, &query, options))
                }),
                on_pick: Callback::new(move |pick: Pick| match pick {
                    Pick::Entries(place) => set_stage.set(Stage::Entries(place)),
                    Pick::Set { option, value } => {
                        close.close();
                        let session = session.clone();
                        // The session says so itself when it has changed.
                        horizon_ui::guest::spawn(async move {
                            let held = session.borrow().clone();
                            if let Some(held) = held {
                                let _ = held.set_option(option, value).await;
                            }
                        });
                    }
                    Pick::Turn { option, to } => {
                        close.close();
                        let session = session.clone();
                        horizon_ui::guest::spawn(async move {
                            let held = session.borrow().clone();
                            if let Some(held) = held {
                                let _ = held.set_switch(option, to).await;
                            }
                        });
                    }
                }),
                enter: "pick".to_string(),
                prompt: "choose".into(),
                nothing: Some("No option matches".into()),
                // Escape steps back to the options, and from there leaves.
                escape: (
                    match at {
                        Stage::Options => "close",
                        Stage::Entries(_) => "back",
                    }
                    .to_string(),
                    Some(Callback::new(move |()| match at {
                        Stage::Options => leaving.close(),
                        Stage::Entries(_) => set_stage.set(Stage::Options),
                    })),
                ),
            }
        };
        el("div").class(styles::OPTIONS_PICKER).children(
            Accessor::from(move || vec![stage.get()])
                .map_keyed(move |at| step(at.get_untracked()).view()),
        )
    });
}
