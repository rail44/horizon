//! A session's config options (docs/agent-oikit-runtime-design.md, "実行時
//! の切り替え", "judge と承認の方針"): the model it runs on, grouped by the
//! provider entry that lists it, its reasoning effort when the model takes
//! one, its approval mode, and, when there is a decision model, whether the
//! continuation check runs. A change is recorded, and the session runs
//! on it from its next turn on.

use agent_client_protocol_schema::v2;
use oi_kit_provider_types::thinking::ThinkingEffort;

use super::rpc::RpcError;
use crate::provider::{Choice, EFFORTS, Group, Models, effort_of_word, effort_word};
use crate::record::{Entry, Folded};

/// The option of the model.
pub(crate) const MODEL: &str = "model";
/// The option of the effort.
pub(crate) const EFFORT: &str = "effort";
/// The option of the approval mode.
pub(crate) const MODE: &str = "mode";
/// The option of the continuation check.
pub(crate) const CONTINUATION: &str = "continuation";
/// The mode that changes nothing beyond the session's temporary directory.
const READ_ONLY: &str = "read-only";
/// The mode a person is asked in whenever the containment tiers ask.
const ASK: &str = "ask";
/// The mode the judge decides in first.
const AUTO: &str = "auto";

/// How a session's calls are let run (docs/agent-oikit-runtime-design.md,
/// "judge と承認の方針").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A call that changes files or the repository, or runs outside the
    /// sandbox, is refused; the rest as in [`Mode::Ask`].
    ReadOnly,
    /// What the containment tiers ask about is put to a person.
    Ask,
    /// What the containment tiers ask about is put to the judge first.
    Auto,
}

impl Mode {
    /// The mode's value in the option.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::ReadOnly => READ_ONLY,
            Self::Ask => ASK,
            Self::Auto => AUTO,
        }
    }
}

/// How a session's calls are let run, and whether its turns are checked:
/// what holds whether or not there is a model to run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mechanisms {
    pub(crate) mode: Mode,
    /// Whether the continuation check runs.
    pub(crate) continuation: bool,
}

/// The mechanisms of the session of `folded`: what its record switched to
/// last, else the defaults. Without a decision model (`judging` false) it
/// runs in `ask` unless set to `read-only`, unchecked; with one, `auto` and
/// the check are the defaults.
pub(crate) fn mechanisms(folded: &Folded, judging: bool) -> Mechanisms {
    let mode = match folded.options.get(MODE).and_then(serde_json::Value::as_str) {
        Some(READ_ONLY) => Mode::ReadOnly,
        Some(ASK) => Mode::Ask,
        _ if judging => Mode::Auto,
        _ => Mode::Ask,
    };
    let continuation = (folded.options.get(CONTINUATION)).and_then(serde_json::Value::as_bool);
    Mechanisms {
        mode,
        continuation: judging && continuation.unwrap_or(true),
    }
}

/// What a session runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) choice: Choice,
    /// `None` for a model that takes none.
    pub(crate) effort: Option<ThinkingEffort>,
    pub(crate) mode: Mode,
    /// Whether the continuation check runs.
    pub(crate) continuation: bool,
}

/// What the session of `folded` runs on: what its record switched to last,
/// else the defaults. A model whose entry is no longer reached is left for
/// the default; an effort the model does not take, for the default effort.
/// Its mode and check are its [`mechanisms`].
pub(crate) fn selection(models: &Models, folded: &Folded, judging: bool) -> Selection {
    let recorded = (folded.model.clone())
        .map(|(provider, model)| Choice { provider, model })
        .filter(|choice| models.reaches(choice));
    let choice = recorded.unwrap_or_else(|| models.default_choice().clone());
    let efforts = models.efforts(&choice);
    let effort = (!efforts.is_empty()).then(|| {
        (folded.effort.as_deref())
            .and_then(effort_of_word)
            .filter(|effort| efforts.contains(effort))
            .unwrap_or_else(|| models.default_effort())
    });
    let Mechanisms { mode, continuation } = mechanisms(folded, judging);
    Selection {
        choice,
        effort,
        mode,
        continuation,
    }
}

/// The options of a session on `selection`, the models those `groups` list
/// to choose from (and the session's own model, listed or not).
pub(crate) fn options(
    models: &Models,
    selection: &Selection,
    groups: &[Group],
    judging: bool,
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
    options.extend(mechanism_options(
        Mechanisms {
            mode: selection.mode,
            continuation: selection.continuation,
        },
        judging,
    ));
    options
}

/// The options of the mechanisms, `mechanisms` their values: all a session
/// has when there is no model to run on.
pub(crate) fn mechanism_options(
    mechanisms: Mechanisms,
    judging: bool,
) -> Vec<v2::SessionConfigOption> {
    let mut modes = vec![
        v2::SessionConfigSelectOption::new(READ_ONLY, "Read only").description(
            "Read and run sandboxed commands; a call that changes files, or runs outside the \
             sandbox, is refused"
                .to_string(),
        ),
        v2::SessionConfigSelectOption::new(ASK, "Ask")
            .description("Ask before a call crosses the sandbox or the workspace".to_string()),
    ];
    if judging {
        modes.push(
            v2::SessionConfigSelectOption::new(AUTO, "Auto").description(
                "The judge decides such a call first, and asks when it does not clear it"
                    .to_string(),
            ),
        );
    }
    let mut options = vec![
        v2::SessionConfigOption::select(
            MODE,
            "Approval",
            mechanisms.mode.id(),
            v2::SessionConfigSelectOptions::Ungrouped(modes),
        )
        .category(v2::SessionConfigOptionCategory::Mode),
    ];
    if judging {
        options.push(
            v2::SessionConfigOption::boolean(
                CONTINUATION,
                "Continue the turn",
                mechanisms.continuation,
            )
            .description(
                "When a reply announces a next step without taking it, ask the decision model \
                 whether to go on"
                    .to_string(),
            ),
        );
    }
    options
}

/// The entry that records setting the mechanism `config_id` to `value`,
/// or why not; `None` for an option that is not a mechanism's.
pub(crate) fn change_mechanism(
    judging: bool,
    config_id: &str,
    value: &v2::SessionConfigOptionValue,
) -> Option<Result<Entry, RpcError>> {
    match (config_id, value) {
        (CONTINUATION, v2::SessionConfigOptionValue::Boolean { value }) if judging => {
            Some(Ok(Entry::OptionChange {
                config_id: CONTINUATION.to_string(),
                value: serde_json::Value::Bool(*value),
            }))
        }
        (CONTINUATION, _) if judging => Some(Err(RpcError::invalid_params(format!(
            "`{config_id}` takes a boolean"
        )))),
        (MODE, v2::SessionConfigOptionValue::Id { value }) => {
            let value = value.0.as_ref();
            Some(
                if [READ_ONLY, ASK].contains(&value) || (judging && value == AUTO) {
                    Ok(Entry::OptionChange {
                        config_id: MODE.to_string(),
                        value: serde_json::Value::from(value),
                    })
                } else {
                    Err(RpcError::invalid_params(format!("no mode `{value}`")))
                },
            )
        }
        (MODE, _) => Some(Err(RpcError::invalid_params(format!(
            "`{config_id}` takes a value id"
        )))),
        _ => None,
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
