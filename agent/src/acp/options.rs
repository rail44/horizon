//! A session's config options (docs/agent-oikit-runtime-design.md, "実行時
//! の切り替え", "部品とクライアント"): the model it runs on, grouped by the
//! provider entry that lists it, its reasoning effort when the model takes
//! one, and the settings its parts give it. A change is recorded, and the
//! session runs on it from its next turn on.

use agent_client_protocol::v2::schema as v2;

use super::rpc::RpcError;
use crate::parts::{Set, Setting, SettingValue};
use crate::provider::{Choice, EFFORTS, Group, Models, Selection, effort_of_word, effort_word};
use crate::record::Entry;

/// The option of the model.
pub(crate) const MODEL: &str = "model";
/// The option of the effort.
pub(crate) const EFFORT: &str = "effort";
/// The options of a session on `selection`, the models those `groups` list
/// to choose from (and the session's own model, listed or not).
pub(crate) fn options(
    models: &Models,
    selection: &Selection,
    groups: &[Group],
) -> Vec<v2::SessionConfigOption> {
    let current = &selection.choice;
    let mut groups = groups.to_vec();
    match groups
        .iter_mut()
        .find(|group| group.provider == current.provider)
    {
        Some(group) if !group.models.contains(&current.model) => {
            group.models.insert(0, current.model.clone());
        }
        Some(_) => {}
        None => groups.push(Group {
            provider: current.provider.clone(),
            models: vec![current.model.clone()],
        }),
    }
    let groups = (groups.into_iter())
        .filter(|group| !group.models.is_empty())
        .map(|group| {
            let entries = (group.models.iter())
                .map(|model| {
                    let choice = Choice {
                        provider: group.provider.clone(),
                        model: model.clone(),
                    };
                    v2::SessionConfigSelectOption::new(choice.value(), model.clone())
                })
                .collect();
            v2::SessionConfigSelectGroup::new(group.provider.clone(), group.provider, entries)
        })
        .collect();
    let mut options = vec![
        v2::SessionConfigOption::select(
            MODEL,
            "Model",
            current.value(),
            v2::SessionConfigSelectOptions::Grouped(groups),
        )
        .category(v2::SessionConfigOptionCategory::Model),
    ];
    if let Some(effort) = selection.effort {
        let levels = (models.efforts(current).into_iter())
            .map(|level| v2::SessionConfigSelectOption::new(effort_word(level), effort_word(level)))
            .collect();
        options.push(
            v2::SessionConfigOption::select(
                EFFORT,
                "Effort",
                effort_word(effort),
                v2::SessionConfigSelectOptions::Ungrouped(levels),
            )
            .category(v2::SessionConfigOptionCategory::ThoughtLevel),
        );
    }
    options
}

/// The options of `settings`, the parts' settings of a session.
pub(crate) fn of_settings(settings: Vec<Setting>) -> Vec<v2::SessionConfigOption> {
    (settings.into_iter())
        .map(|setting| {
            let option = match setting.value {
                SettingValue::One { current, of } => {
                    let picks = (of.into_iter())
                        .map(|pick| {
                            v2::SessionConfigSelectOption::new(pick.id, pick.name)
                                .description(pick.description.to_string())
                        })
                        .collect();
                    v2::SessionConfigOption::select(
                        setting.id,
                        setting.name,
                        current,
                        v2::SessionConfigSelectOptions::Ungrouped(picks),
                    )
                }
                SettingValue::Toggle(on) => {
                    v2::SessionConfigOption::boolean(setting.id, setting.name, on)
                }
            };
            let option = match setting.description {
                Some(description) => option.description(description.to_string()),
                None => option,
            };
            match setting.mode {
                true => option.category(v2::SessionConfigOptionCategory::Mode),
                false => option,
            }
        })
        .collect()
}

/// What a client sets an option to, as a setting reads it.
pub(crate) fn set_of(value: &v2::SessionConfigOptionValue) -> Set<'_> {
    match value {
        v2::SessionConfigOptionValue::Id { value } => Set::Id(value.0.as_ref()),
        v2::SessionConfigOptionValue::Boolean { value } => Set::Bool(*value),
        #[allow(unreachable_patterns)]
        _ => Set::Other,
    }
}

/// The entry that records setting the model's option `config_id` to
/// `value` for a session on `selection`; why not, for an option it does
/// not have or a value the option does not take.
pub(crate) fn change(
    models: &Models,
    selection: &Selection,
    config_id: &str,
    value: &v2::SessionConfigOptionValue,
) -> Result<Entry, RpcError> {
    let v2::SessionConfigOptionValue::Id { value } = value else {
        return Err(RpcError::invalid_params(format!(
            "`{config_id}` takes a value id"
        )));
    };
    let value = value.0.as_ref();
    match config_id {
        MODEL => {
            let choice = (Choice::of_value(value))
                .filter(|choice| models.reaches(choice))
                .ok_or_else(|| RpcError::invalid_params(format!("no model `{value}` here")))?;
            Ok(Entry::ModelChange {
                provider: choice.provider,
                model: choice.model,
            })
        }
        EFFORT => {
            let effort = (effort_of_word(value))
                .filter(|_| selection.effort.is_some())
                .filter(|effort| models.efforts(&selection.choice).contains(effort))
                .filter(|effort| EFFORTS.contains(effort))
                .ok_or_else(|| {
                    RpcError::invalid_params(format!(
                        "the model `{}` does not take the effort `{value}`",
                        selection.choice.value()
                    ))
                })?;
            Ok(Entry::ThinkingLevelChange {
                level: effort_word(effort).to_string(),
            })
        }
        other => Err(RpcError::invalid_params(format!(
            "Unknown config option {other}"
        ))),
    }
}
