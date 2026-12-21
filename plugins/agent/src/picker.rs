//! The model picker, over the workspace (moved from the shell's
//! `src/workspace/models.rs`): a group of the session's models, then one
//! of them, as its config option of the `model` category offers them.
//! Above the groups, the session's reasoning effort, when it has one: a
//! step of its own listing its entries. Typing narrows the rows; Enter or
//! a click picks one, Escape steps back or leaves.

use horizon_components::PickerRow;
use horizon_session_model::agent_model::{Choice, EffortSelection, ModelChoices};

use crate::modal::{current_note, holds, stages};
use crate::shown::{Chosen, Showing};

mod styles {
    horizon_ui::css_module! {"
        .model-picker { display: flex; flex-direction: column; width: 560px; max-height: 400px; }
    "}
}

/// Which step the picker opens at: its groups, or the session's effort
/// where it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Providers,
    Effort,
}

/// Which list the picker shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Providers,
    Models(usize),
    Effort,
}

#[derive(Clone)]
enum Pick {
    Effort,
    Provider(usize),
    Set { option: String, value: String },
}

fn rows(
    stage: Stage,
    query: &str,
    models: &ModelChoices,
    effort: &Option<EffortSelection>,
) -> Vec<PickerRow<Pick>> {
    match stage {
        Stage::Effort => (effort.iter())
            .flat_map(|effort| {
                (effort.choices.iter())
                    .filter(|level| holds(&level.name, query))
                    .map(|level: &Choice| PickerRow {
                        value: Pick::Set {
                            option: effort.config_id.clone(),
                            value: level.value.clone(),
                        },
                        name: level.name.clone(),
                        about: current_note(level.value == effort.current.value),
                        danger: false,
                        disabled: false,
                    })
            })
            .collect(),
        Stage::Providers => {
            let current = models
                .current()
                .map(|(group, entry)| (group.to_string(), entry.name.clone()));
            let above = (effort.as_ref())
                .filter(|_| holds("effort", query))
                .map(|effort| PickerRow {
                    value: Pick::Effort,
                    name: "Effort".to_string(),
                    about: effort.current.name.clone(),
                    danger: false,
                    disabled: false,
                });
            above
                .into_iter()
                .chain(
                    (models.groups.iter().enumerate())
                        .filter(|(_, group)| holds(&group.name, query))
                        .map(|(place, group)| PickerRow {
                            value: Pick::Provider(place),
                            name: group.name.clone(),
                            about: (current.as_ref())
                                .filter(|(at, _)| *at == group.name)
                                .map(|(_, model)| model.clone())
                                .unwrap_or_default(),
                            danger: false,
                            disabled: false,
                        }),
                )
                .collect()
        }
        Stage::Models(group) => (models.groups.get(group).into_iter())
            .flat_map(|group| group.entries.iter())
            .filter(|entry| holds(&entry.name, query))
            .map(|entry| PickerRow {
                value: Pick::Set {
                    option: models.config_id.clone(),
                    value: entry.value.clone(),
                },
                name: entry.name.clone(),
                about: String::new(),
                danger: false,
                disabled: false,
            })
            .collect(),
    }
}

/// Opens the picker over the session the pane shows (`showing`), at the
/// step `start` asks for: its effort step, when the session has one.
pub fn open(showing: &Showing, start: Start) {
    let (choices, set) = (showing.choices, showing.set.clone());
    let has_effort = choices.with_untracked(|(_, effort)| effort.is_some());
    stages(
        styles::MODEL_PICKER,
        match (start, has_effort) {
            (Start::Effort, true) => Stage::Effort,
            _ => Stage::Providers,
        },
        "choose",
        "Nothing matches",
        // The rows, as the session's choices change while it is open.
        move |at, query| choices.with(|(models, effort)| rows(at, &query, models, effort)),
        move |pick, set_stage, close| match pick {
            Pick::Effort => set_stage.set(Stage::Effort),
            Pick::Provider(group) => set_stage.set(Stage::Models(group)),
            Pick::Set { option, value } => {
                close.close();
                set(option, Chosen::Value(value));
            }
        },
        // Escape steps back to the groups, and from there leaves.
        |at| match at {
            Stage::Providers => ("close", None),
            _ => ("back", Some(Stage::Providers)),
        },
    );
}
