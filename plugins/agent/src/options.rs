//! The session's other options, over the workspace: every config option
//! that is neither its model nor its effort (its approval mode, a switch of
//! the agent's own), as the session offers them. A select lists its
//! entries as a step of its own; a boolean is turned over when it is
//! picked. Typing narrows the rows; Enter or a click picks one, Escape
//! steps back or leaves.

use horizon_components::PickerRow;
use horizon_session_model::agent_model::{OptionValue, OtherOption};

use crate::modal::{current_note, holds, stages};
use crate::shown::{Chosen, Showing};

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

#[derive(Clone)]
enum Pick {
    Entries(usize),
    Set { option: String, value: String },
    Turn { option: String, to: bool },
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
                        let about = current_note(choice.value == current.value);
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
    let (options, set) = (showing.options, showing.set.clone());
    stages(
        styles::OPTIONS_PICKER,
        Stage::Options,
        "choose",
        "No option matches",
        // The rows, as the session's options change while it is open.
        move |at, query| options.with(|options| rows(at, &query, options)),
        move |pick, set_stage, close| match pick {
            Pick::Entries(place) => set_stage.set(Stage::Entries(place)),
            Pick::Set { option, value } => {
                close.close();
                set(option, Chosen::Value(value));
            }
            Pick::Turn { option, to } => {
                close.close();
                set(option, Chosen::Switch(to));
            }
        },
        // Escape steps back to the options, and from there leaves.
        |at| match at {
            Stage::Options => ("close", None),
            Stage::Entries(_) => ("back", Some(Stage::Options)),
        },
    );
}
