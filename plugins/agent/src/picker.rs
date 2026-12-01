//! The model picker, over the workspace (moved from the shell's
//! `src/workspace/models.rs`): a group of the session's models, then one
//! of them, as its config option of the `model` category offers them.
//! Above the groups, the session's reasoning effort, when it has one: a
//! step of its own listing its entries. Typing narrows the rows; Enter or
//! a click picks one, Escape steps back or leaves.

use horizon_components::{Picker, PickerRow};
use horizon_session_model::agent_model::{Choice, EffortSelection, ModelChoices};
use horizon_ui::{Accessor, Callback, Component, Keyed, el, signal};

use crate::shown::SHOWING;

mod styles {
    horizon_ui::css_module! {"
        .model-picker { display: flex; flex-direction: column;
                        width: 480px; max-height: 60vh;
                        background: var(--surface-raised); color: var(--text);
                        border: var(--line) solid var(--border); border-radius: var(--radius);
                        font-family: var(--font-family); font-size: var(--body-size);
                        line-height: var(--body-line); outline: none; }
    "}
}

/// Which list the picker shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Providers,
    Models(usize),
    Effort,
}

/// A step is told apart by which it is: another is made anew, empty of
/// what was typed into the one before.
impl Keyed for Stage {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

fn holds(text: &str, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty() || text.to_ascii_lowercase().contains(&query)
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
                        about: match level.value == effort.current.value {
                            true => "current".to_string(),
                            false => String::new(),
                        },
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

/// Opens the picker over the session the pane shows; at its effort step
/// when `at_effort` and the session has one.
pub fn open(at_effort: bool) {
    let Some((choices, session)) = SHOWING.with_borrow(|showing| {
        let showing = showing.as_ref()?;
        Some((showing.choices, showing.session.clone()))
    }) else {
        return;
    };
    let has_effort = choices.with_untracked(|(_, effort)| effort.is_some());
    horizon_ui::guest::modal(move |close| {
        let (stage, set_stage) = signal(match (at_effort, has_effort) {
            (true, true) => Stage::Effort,
            _ => Stage::Providers,
        });
        let step = move |at: Stage| {
            let (close, leaving, session) = (close.clone(), close.clone(), session.clone());
            Picker {
                // The rows, as the session's choices change while it is
                // open.
                rows: Callback::new(move |query: String| {
                    choices.with(|(models, effort)| rows(at, &query, models, effort))
                }),
                on_pick: Callback::new(move |pick: Pick| match pick {
                    Pick::Effort => set_stage.set(Stage::Effort),
                    Pick::Provider(group) => set_stage.set(Stage::Models(group)),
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
                }),
                enter: "pick".to_string(),
                prompt: "choose".into(),
                nothing: Some("Nothing matches".into()),
                // Escape steps back to the groups, and from there leaves.
                escape: (
                    "back".to_string(),
                    Some(Callback::new(move |()| match at {
                        Stage::Providers => leaving.close(),
                        _ => set_stage.set(Stage::Providers),
                    })),
                ),
            }
        };
        el("div").class(styles::MODEL_PICKER).children(
            Accessor::from(move || vec![stage.get()])
                .map_keyed(move |at| step(at.get_untracked()).view()),
        )
    });
}
