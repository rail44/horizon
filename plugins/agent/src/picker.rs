//! The model picker, over the workspace (moved from the shell's
//! `src/workspace/models.rs`): a group of the session's models, then one
//! of them, as its config option of the `model` category offers them.
//! Above the groups, the session's reasoning effort, when it has one: a
//! step of its own listing its entries. Typing narrows the rows; Enter or
//! a click picks one, Escape steps back or leaves.

use horizon_ui::Accessor;
use std::rc::Rc;

use horizon_components::{Field, LIST_ROW, Prompt, ROW_SELECTED};
use horizon_session_model::agent_model::{Choice, EffortSelection, ModelChoices};
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::signal;
use horizon_ui::{el, prevent_default, stop_propagation};
use keyboard_types::{Key, NamedKey};

use crate::shown::SHOWING;

mod styles {
    horizon_ui::css_module! {"
        .picker { display: flex; flex-direction: column; gap: var(--u4);
                  width: 480px; max-height: 60vh; padding: var(--u8);
                  background: var(--surface-raised); color: var(--text);
                  border: var(--line) solid var(--border); border-radius: var(--radius);
                  font-family: var(--font-family); font-size: var(--body-size);
                  line-height: var(--body-line); outline: none; }
        .rows { display: flex; flex-direction: column; overflow-y: scroll; }
        .row { display: flex; gap: var(--u8); padding: var(--u4) var(--u8); cursor: pointer; }
        .name { flex: 1; min-width: 0; }
        .about { color: var(--text-muted); }
        .saying { padding: var(--u4) var(--u8); color: var(--text-muted); }
    "}
}

/// Which list the picker shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Providers,
    Models(usize),
    Effort,
}

fn holds(text: &str, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty() || text.to_ascii_lowercase().contains(&query)
}

/// One row: what is picked, its name, and what is said beside it.
#[derive(Clone, PartialEq)]
struct Row {
    pick: Pick,
    name: String,
    about: String,
}

/// A row is told apart by what it says.
impl horizon_ui::Keyed for Row {
    type Key = (String, String);

    fn key(&self) -> Self::Key {
        (self.name.clone(), self.about.clone())
    }
}

#[derive(Clone, PartialEq)]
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
) -> Vec<Row> {
    match stage {
        Stage::Effort => (effort.iter())
            .flat_map(|effort| {
                (effort.choices.iter())
                    .filter(|level| holds(&level.name, query))
                    .map(|level: &Choice| Row {
                        pick: Pick::Set {
                            option: effort.config_id.clone(),
                            value: level.value.clone(),
                        },
                        name: level.name.clone(),
                        about: match level.value == effort.current.value {
                            true => "current".to_string(),
                            false => String::new(),
                        },
                    })
            })
            .collect(),
        Stage::Providers => {
            let current = models
                .current()
                .map(|(group, entry)| (group.to_string(), entry.name.clone()));
            let above = (effort.as_ref())
                .filter(|_| holds("effort", query))
                .map(|effort| Row {
                    pick: Pick::Effort,
                    name: "Effort".to_string(),
                    about: effort.current.name.clone(),
                });
            above
                .into_iter()
                .chain(
                    (models.groups.iter().enumerate())
                        .filter(|(_, group)| holds(&group.name, query))
                        .map(|(place, group)| Row {
                            pick: Pick::Provider(place),
                            name: group.name.clone(),
                            about: (current.as_ref())
                                .filter(|(at, _)| *at == group.name)
                                .map(|(_, model)| model.clone())
                                .unwrap_or_default(),
                        }),
                )
                .collect()
        }
        Stage::Models(group) => (models.groups.get(group).into_iter())
            .flat_map(|group| group.entries.iter())
            .filter(|entry| holds(&entry.name, query))
            .map(|entry| Row {
                pick: Pick::Set {
                    option: models.config_id.clone(),
                    value: entry.value.clone(),
                },
                name: entry.name.clone(),
                about: String::new(),
            })
            .collect(),
    }
}

/// Opens the picker over the session the pane shows; at its effort step
/// when `at_effort` and the session has one.
pub fn open(at_effort: bool) {
    let Some((models, effort, session)) = SHOWING.with_borrow(|showing| {
        let showing = showing.as_ref()?;
        let model = showing.model.borrow();
        Some((
            model.models.clone(),
            model.effort.clone(),
            showing.session.clone(),
        ))
    }) else {
        return;
    };
    horizon_ui::guest::modal(move |close| {
        let (stage, set_stage) = signal(match (at_effort, effort.is_some()) {
            (true, true) => Stage::Effort,
            _ => Stage::Providers,
        });
        let (query, set_query) = signal(String::new());
        let (chosen, set_chosen) = signal(0usize);
        let (models, effort) = (Rc::new(models), Rc::new(effort));
        let listed = {
            let (models, effort) = (models.clone(), effort.clone());
            move || rows(stage.get(), &query.get(), &models, &effort)
        };
        let pick = {
            let listed = listed.clone();
            let close = close.clone();
            move |index: usize| {
                let Some(row) = listed().into_iter().nth(index) else {
                    return;
                };
                match row.pick {
                    Pick::Effort => {
                        set_stage.set(Stage::Effort);
                        set_query.set(String::new());
                        set_chosen.set(0);
                    }
                    Pick::Provider(group) => {
                        set_stage.set(Stage::Models(group));
                        set_query.set(String::new());
                        set_chosen.set(0);
                    }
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
                }
            }
        };
        let input = el("input");
        let field = Field {
            input,
            prompt: Some(Prompt {
                text: Accessor::from(|| "choose".to_string()),
                shown: Accessor::from(move || query.get().is_empty()),
            }),
            value: Some(query),
            on_input: Some(horizon_ui::Callback::new(move |typed| set_query.set(typed))),
        };
        let list = {
            let (listed, empty) = (listed.clone(), listed.clone());
            let pick = pick.clone();
            el("div")
                .class(styles::ROWS)
                .children(
                    Accessor::from(move || listed().into_iter().enumerate().collect::<Vec<_>>())
                        .el_each(move |item| {
                            let (index, row) = &item.get();
                            let (index, pick) = (*index, pick.clone());
                            el("div")
                                .class(LIST_ROW)
                                .class(styles::ROW)
                                .class_dyn(move || (chosen.get() == index).then_some(ROW_SELECTED))
                                .child(el("span").class(styles::NAME).text(&row.name))
                                .child(el("span").class(styles::ABOUT).text(&row.about))
                                .on("click", move |_| pick(index))
                        }),
                )
                .when(
                    move || empty().is_empty(),
                    || el("div").class(styles::SAYING).text("Nothing matches"),
                )
        };
        let root = el("div")
            .class(styles::PICKER)
            .attr("tabindex", "0")
            .child(field)
            .child(list);
        input
            .on("input", move |event| {
                if let DomEventData::Input(_) = &event.data {
                    set_chosen.set(0);
                }
            })
            .on("keydown", move |event| {
                let DomEventData::KeyDown(key) = &event.data else {
                    return;
                };
                let count = listed().len();
                match &key.key {
                    Key::Named(NamedKey::ArrowDown) => {
                        set_chosen.set((chosen.get_untracked() + 1).min(count.saturating_sub(1)));
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        set_chosen.set(chosen.get_untracked().saturating_sub(1));
                    }
                    Key::Named(NamedKey::Enter) => pick(chosen.get_untracked()),
                    Key::Named(NamedKey::Escape) => {
                        if stage.get_untracked() == Stage::Providers {
                            close.close();
                        } else {
                            set_stage.set(Stage::Providers);
                            set_query.set(String::new());
                            set_chosen.set(0);
                        }
                    }
                    _ => return,
                }
                prevent_default();
                stop_propagation();
            })
            .focus();
        root
    });
}
