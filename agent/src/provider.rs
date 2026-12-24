//! The models sessions run on: each provider that is set up
//! (docs/provider-configuration.md), the models each one lists, and
//! `default_model`, which a session starts on
//! (docs/agent-oikit-runtime-design.md, "実行時の切り替え"). A session
//! switches among them through its config options.
//!
//! A provider is reached by oi-kit's provider of its kind, with its key
//! from the keystore. One whose key is not there is still a choice: a turn
//! on it ends at once, asking for the key.

pub(crate) mod known;
pub(crate) mod setup;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::config::Config;
use async_trait::async_trait;
use futures::StreamExt;
use oi_kit_provider_types::base::{MessageStream, ModelInfo, Provider};
use oi_kit_provider_types::canonical::{CanonicalModel, maybe_get_canonical_model};
use oi_kit_provider_types::conversation::message::Message;
use oi_kit_provider_types::conversation::token_usage::{CostSource, ProviderUsage};
use oi_kit_provider_types::errors::ProviderError;
use oi_kit_provider_types::model::ModelConfig;
use oi_kit_provider_types::retry::RetryConfig;
use oi_kit_provider_types::thinking::ThinkingEffort;
use rmcp::model::Tool;
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::context::{Window, window};
use crate::keys::Keys;
use crate::record::Folded;
use known::{Definition, Key};
use setup::{Home, Setup};

/// A model of a provider, as a session names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Choice {
    pub(crate) provider: String,
    pub(crate) model: String,
}

impl Choice {
    /// The value a config option gives it: `provider/model`.
    pub(crate) fn value(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    /// The choice a config option's `value` names; a provider's name has no
    /// `/`, a model's may.
    pub(crate) fn of_value(value: &str) -> Option<Self> {
        let (provider, model) = value.split_once('/')?;
        (!provider.is_empty() && !model.is_empty()).then(|| Self {
            provider: provider.to_string(),
            model: model.to_string(),
        })
    }
}

/// A provider, the model asked of it, and the model's context window.
#[derive(Clone)]
pub(crate) struct Model {
    pub(crate) provider: Arc<dyn Provider>,
    pub(crate) config: ModelConfig,
    pub(crate) window: Arc<Window>,
}

/// A provider whose usage carries what the model costs, from the catalog,
/// when the provider reported no cost of its own.
pub(crate) struct Priced {
    inner: Arc<dyn Provider>,
    /// The provider's id in oi-kit's model catalog.
    catalog: String,
}

impl Priced {
    pub(crate) fn new(inner: Arc<dyn Provider>, catalog: &str) -> Self {
        Self {
            inner,
            catalog: catalog.to_string(),
        }
    }
}

/// `usage` with its cost from `catalog` when the provider reported none.
fn priced(catalog: &str, mut usage: ProviderUsage) -> ProviderUsage {
    if usage.cost.is_none()
        && let Some(cost) = maybe_get_canonical_model(catalog, &usage.model)
            .and_then(|model| model.cost.estimate_cost(&usage.usage))
    {
        usage.cost = Some(cost);
        usage.cost_source = Some(CostSource::Estimated);
    }
    usage
}

#[async_trait]
impl Provider for Priced {
    fn get_name(&self) -> &str {
        self.inner.get_name()
    }

    fn provider_session_id(&self) -> Option<String> {
        self.inner.provider_session_id()
    }

    async fn resume(&self, session_id: &str) -> Result<(), ProviderError> {
        self.inner.resume(session_id).await
    }

    async fn stream(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let inner = self
            .inner
            .stream(model_config, system, messages, tools)
            .await?;
        let catalog = self.catalog.clone();
        Ok(Box::pin(inner.map(move |item| {
            item.map(|(message, usage)| (message, usage.map(|usage| priced(&catalog, usage))))
        })))
    }

    fn retry_config(&self) -> RetryConfig {
        self.inner.retry_config()
    }

    async fn fetch_supported_models(&self) -> Result<Vec<String>, ProviderError> {
        self.inner.fetch_supported_models().await
    }

    async fn fetch_model_info(&self, model_name: &str) -> Result<ModelInfo, ProviderError> {
        self.inner.fetch_model_info(model_name).await
    }

    fn skip_canonical_filtering(&self) -> bool {
        self.inner.skip_canonical_filtering()
    }

    async fn get_context_limit(&self, model: &str, override_limit: Option<usize>) -> usize {
        self.inner.get_context_limit(model, override_limit).await
    }
}

/// A provider that is set up, and the models it lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub(crate) provider: String,
    pub(crate) models: Vec<String>,
}

/// Why there is no model to run on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreached {
    pub why: String,
    /// Whether `rad-agent configure` is what gives it one: a provider that
    /// is not set up, or one whose key is not stored.
    pub configure: bool,
}

impl Unreached {
    fn told(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            configure: false,
        }
    }

    fn configure(why: impl std::fmt::Display) -> Self {
        Self {
            why: format!("{why}: run `rad-agent configure`"),
            configure: true,
        }
    }
}

impl std::fmt::Display for Unreached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl From<Unreached> for String {
    fn from(unreached: Unreached) -> Self {
        unreached.why
    }
}

/// The providers that are set up at `home`: those of `providers/`, then
/// the built-in ones `setup` turns on, in its order. A name that is both
/// is the file's.
pub(crate) fn set_up(home: &Home, setup: &Setup) -> Result<Vec<Definition>, String> {
    let mut set_up = known::custom(home.custom()?);
    let built_in = known::built_in();
    for name in &setup.enabled {
        if set_up.iter().any(|known| known.name == *name) {
            continue;
        }
        match built_in.iter().find(|known| known.name == *name) {
            Some(known) => set_up.push(known.clone()),
            None => {
                eprintln!("rad-agent: providers.toml turns on `{name}`, which is not a provider")
            }
        }
    }
    Ok(set_up)
}

/// A provider that is set up: reached, or why not.
struct Reached {
    known: Definition,
    key: Option<String>,
    provider: Result<Arc<dyn Provider>, Unreached>,
}

impl Reached {
    fn of(known: Definition, keys: &dyn Keys) -> Self {
        let (key, unread) = match known.key {
            Key::None => (None, None),
            Key::Needed | Key::Taken => match keys.get(&known.name) {
                Ok(key) => (key.filter(|key| !key.is_empty()), None),
                Err(why) => (None, Some(why)),
            },
        };
        let provider = match (known.key, &key, unread) {
            (Key::Needed, None, Some(why)) => Err(Unreached::told(format!(
                "provider `{}`: its key was not read: {why}",
                known.name
            ))),
            (Key::Needed, None, None) => Err(Unreached::configure(format_args!(
                "provider `{}` has no key",
                known.name
            ))),
            _ => known.provider(key.clone()).map_err(Unreached::told),
        };
        Self {
            known,
            key,
            provider,
        }
    }
}

/// Every model a session can run on, and the one it starts on.
pub(crate) struct Models {
    reached: Vec<Reached>,
    default: Choice,
    /// `small_model`, when it names a provider that is set up.
    small: Option<Choice>,
    default_effort: Option<ThinkingEffort>,
    /// `default_model`'s `context_window`: taken first for the default
    /// model, and for a model neither the listing nor the catalog knows.
    default_window: Option<usize>,
    built: Mutex<HashMap<Choice, Model>>,
    listed: OnceCell<Vec<Group>>,
}

impl Models {
    /// The models of the providers `set_up`, their keys read from `keys`;
    /// or why there is none to run on: no `default_model`, or its provider
    /// not set up.
    pub(crate) fn read(
        config: &Config,
        set_up: Vec<Definition>,
        keys: &dyn Keys,
    ) -> Result<Self, Unreached> {
        let pair = config.resolved_default_model().map_err(Unreached::told)?;
        if !set_up.iter().any(|known| known.name == pair.provider) {
            return Err(Unreached::configure(format_args!(
                "default_model: provider `{}` is not set up",
                pair.provider
            )));
        }
        let reached: Vec<Reached> = (set_up.into_iter())
            .map(|known| Reached::of(known, keys))
            .collect();
        for unreached in reached.iter().filter_map(|at| at.provider.as_ref().err()) {
            eprintln!("rad-agent: {unreached}");
        }
        let small = (config.resolved_small_model().ok())
            .map(|small| Choice {
                provider: small.provider.clone(),
                model: small.model.clone(),
            })
            .filter(|small| (reached.iter()).any(|at| at.known.name == small.provider));
        Ok(Self {
            reached,
            default: Choice {
                provider: pair.provider.clone(),
                model: pair.model.clone(),
            },
            small,
            default_effort: pair.effort.as_deref().and_then(effort_of_word),
            default_window: pair.context_window,
            built: Mutex::default(),
            listed: OnceCell::new(),
        })
    }

    /// What a title is made with for a session on `session`:
    /// `small_model`, or the session's own model when there is none, at the
    /// lowest effort it takes.
    pub(crate) fn titling(&self, session: &Choice) -> Result<Model, Unreached> {
        let choice = self.small.as_ref().unwrap_or(session);
        let mut model = self.model(choice)?;
        if let Some(lowest) = self.efforts(choice).first() {
            model.config = self.with_effort(choice, model.config, *lowest);
        }
        Ok(model)
    }

    /// The model a session starts on.
    pub(crate) fn default_choice(&self) -> &Choice {
        &self.default
    }

    /// The effort a session starts with, when its model takes one.
    pub(crate) fn default_effort(&self) -> ThinkingEffort {
        self.default_effort.unwrap_or(ThinkingEffort::Medium)
    }

    fn at(&self, provider: &str) -> Option<&Reached> {
        (self.reached.iter()).find(|reached| reached.known.name == provider)
    }

    /// Whether `choice` names a provider that is set up.
    pub(crate) fn reaches(&self, choice: &Choice) -> bool {
        self.at(&choice.provider).is_some()
    }

    /// `choice` as a model to run on; or why it is not.
    pub(crate) fn model(&self, choice: &Choice) -> Result<Model, Unreached> {
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(model) = built.get(choice) {
            return Ok(model.clone());
        }
        let reached = self.at(&choice.provider).ok_or_else(|| {
            Unreached::configure(format_args!("provider `{}` is not set up", choice.provider))
        })?;
        let configured = (*choice == self.default)
            .then_some(self.default_window)
            .flatten();
        let model = Model {
            provider: Arc::new(Priced::new(
                reached.provider.clone()?,
                reached.known.catalog_id(),
            )),
            config: ModelConfig::new(&choice.model),
            // The listing is read with the provider's own key; a provider
            // with none to read leaves the window to the catalog.
            window: Arc::new(Window::new(
                &choice.model,
                configured,
                self.default_window,
                (reached.known).listing(reached.key.clone(), window::LISTING_TIMEOUT),
                reached.known.catalog_id().to_string(),
            )),
        };
        built.insert(choice.clone(), model.clone());
        Ok(model)
    }

    /// The models each provider lists, read once a process; one that is not
    /// reached, or whose listing does not read, lists what its definition
    /// names or its catalog has.
    pub(crate) async fn groups(&self) -> &[Group] {
        self.listed
            .get_or_init(|| async {
                let mut groups = Vec::new();
                for reached in &self.reached {
                    groups.push(Group {
                        provider: reached.known.name.clone(),
                        models: listed(reached).await,
                    });
                }
                groups
            })
            .await
    }

    /// The groups, when they were read already.
    pub(crate) fn groups_read(&self) -> Option<&[Group]> {
        self.listed.get().map(Vec::as_slice)
    }

    /// The efforts `choice` takes; none when the catalog says it does not
    /// reason, every level when the catalog does not know it.
    pub(crate) fn efforts(&self, choice: &Choice) -> Vec<ThinkingEffort> {
        if self.catalog(choice).and_then(|model| model.reasoning) == Some(false) {
            return Vec::new();
        }
        EFFORTS.to_vec()
    }

    /// `config` asking for `effort`. OpenAI's own endpoint, a provider of
    /// another wire, and an endpoint on OpenAI's chat-completions wire whose
    /// model the catalog lists effort words for are given it as oi-kit's
    /// effort, which the provider sends the way the model takes it (the
    /// catalog's word as `reasoning_effort`, and the thinking toggle where
    /// the provider has one). A model the catalog lists no word for is sent
    /// the level's own word as the request's `reasoning_effort`.
    pub(crate) fn with_effort(
        &self,
        choice: &Choice,
        config: ModelConfig,
        effort: ThinkingEffort,
    ) -> ModelConfig {
        let known = self.at(&choice.provider).map(|reached| &reached.known);
        let oi_kits = known.is_some_and(|known| known.is_openai() || !known.speaks_openai());
        let listed = self
            .catalog(choice)
            .and_then(|model| model.reasoning_efforts)
            .is_some_and(|words| !words.is_empty());
        if oi_kits || listed {
            return config.with_thinking_effort(effort);
        }
        let word = match effort {
            ThinkingEffort::Off => "none",
            ThinkingEffort::Low => "low",
            ThinkingEffort::Medium => "medium",
            ThinkingEffort::High => "high",
            ThinkingEffort::Max => "max",
        };
        config.with_merged_request_params(
            [("reasoning_effort".to_string(), Value::from(word))].into(),
        )
    }

    fn catalog(&self, choice: &Choice) -> Option<CanonicalModel> {
        let id = self.at(&choice.provider)?.known.catalog_id();
        maybe_get_canonical_model(id, &choice.model)
    }
}

/// The models `reached` lists, as its provider reads them.
async fn listed(reached: &Reached) -> Vec<String> {
    let named = || reached.known.models();
    let Ok(provider) = &reached.provider else {
        return named();
    };
    let asked = tokio::time::timeout(window::LISTING_TIMEOUT, provider.fetch_supported_models());
    match asked.await {
        Ok(Ok(models)) if !models.is_empty() => models,
        _ => named(),
    }
}

/// The levels of effort, lowest first.
pub(crate) const EFFORTS: [ThinkingEffort; 5] = [
    ThinkingEffort::Off,
    ThinkingEffort::Low,
    ThinkingEffort::Medium,
    ThinkingEffort::High,
    ThinkingEffort::Max,
];

/// The word an effort's config option value is.
pub(crate) fn effort_word(effort: ThinkingEffort) -> &'static str {
    match effort {
        ThinkingEffort::Off => "off",
        ThinkingEffort::Low => "low",
        ThinkingEffort::Medium => "medium",
        ThinkingEffort::High => "high",
        ThinkingEffort::Max => "max",
    }
}

/// The effort a word names: a config option's value, or `config.toml`'s
/// `effort`, whose `none`, `minimal` and `xhigh` take the nearest level.
/// What a session runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) choice: Choice,
    /// `None` for a model that takes none.
    pub(crate) effort: Option<ThinkingEffort>,
}

/// What the session of `folded` runs on of `models`: what its record
/// switched to last, else the defaults. A model whose entry is no longer
/// reached is left for the default; an effort the model does not take, for
/// the default effort.
pub(crate) fn selection(models: &Models, folded: &Folded) -> Selection {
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
    Selection { choice, effort }
}

pub(crate) fn effort_of_word(word: &str) -> Option<ThinkingEffort> {
    match word {
        "off" | "none" => Some(ThinkingEffort::Off),
        "low" | "minimal" => Some(ThinkingEffort::Low),
        "medium" => Some(ThinkingEffort::Medium),
        "high" | "xhigh" => Some(ThinkingEffort::High),
        "max" => Some(ThinkingEffort::Max),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Held;
    use oi_kit_provider_types::base::stream_from_single_message;
    use oi_kit_provider_types::conversation::token_usage::Usage;

    /// The providers `local` and `other`, endpoints nothing answers at.
    fn endpoints() -> Vec<Definition> {
        known::custom(vec![
            known::endpoint("local", "http://127.0.0.1:9/v1"),
            known::endpoint("other", "http://127.0.0.1:9/v1"),
        ])
    }

    fn models(text: &str, set_up: Vec<Definition>, keys: &[(&str, &str)]) -> Models {
        let config = crate::config::parse(text).unwrap();
        Models::read(&config, set_up, &Held::of(keys)).unwrap()
    }

    const ON_LOCAL: &str =
        "default_model = { provider = \"local\", model = \"m\", effort = \"xhigh\" }\n";

    #[test]
    fn the_effort_goes_as_oi_kits_where_the_model_takes_it_and_as_the_levels_word_otherwise() {
        let mut set_up: Vec<Definition> = (known::built_in().into_iter())
            .filter(|known| ["openai", "anthropic"].contains(&known.name.as_str()))
            .collect();
        set_up.extend(known::custom(vec![known::endpoint(
            "deepinfra",
            "https://api.deepinfra.com/v1/openai",
        )]));
        let models = models(
            "default_model = { provider = \"openai\", model = \"gpt-6.2-sol\" }\n",
            set_up,
            &[
                ("openai", "key"),
                ("deepinfra", "key"),
                ("anthropic", "key"),
            ],
        );
        for oi_kits in [
            "openai/gpt-6.2-sol",
            "anthropic/claude-opus-4-6",
            "deepinfra/deepseek-ai/DeepSeek-V4.1-Flash",
        ] {
            let oi_kits = Choice::of_value(oi_kits).unwrap();
            let config = models.with_effort(&oi_kits, ModelConfig::new("m"), ThinkingEffort::High);
            let params = config.request_params.unwrap_or_default();
            assert!(params.contains_key("thinking_effort"), "{params:?}");
            assert!(!params.contains_key("reasoning_effort"), "{params:?}");
        }

        let unknown = Choice::of_value("deepinfra/no-such-model").unwrap();
        let config = models.with_effort(&unknown, ModelConfig::new("m"), ThinkingEffort::High);
        let params = config.request_params.unwrap_or_default();
        assert_eq!(
            params.get("reasoning_effort"),
            Some(&Value::from("high")),
            "{params:?}"
        );
        assert!(!params.contains_key("thinking_effort"), "{params:?}");
    }

    #[test]
    fn a_choice_is_its_provider_and_model_split_at_the_first_slash() {
        let choice = Choice::of_value("local/org/model").unwrap();
        assert_eq!(choice.provider, "local");
        assert_eq!(choice.model, "org/model");
        assert_eq!(choice.value(), "local/org/model");
        assert!(Choice::of_value("no-slash").is_none());
        assert!(Choice::of_value("/m").is_none());
    }

    #[test]
    fn the_configured_effort_takes_the_nearest_level() {
        assert_eq!(effort_of_word("none"), Some(ThinkingEffort::Off));
        assert_eq!(effort_of_word("minimal"), Some(ThinkingEffort::Low));
        assert_eq!(effort_of_word("xhigh"), Some(ThinkingEffort::High));
        assert_eq!(effort_of_word("huge"), None);
        let models = models(ON_LOCAL, endpoints(), &[("local", "key")]);
        assert_eq!(models.default_effort(), ThinkingEffort::High);
    }

    #[test]
    fn every_provider_set_up_is_a_choice_and_an_unknown_model_takes_every_level() {
        let models = models(ON_LOCAL, endpoints(), &[("local", "key"), ("other", "key")]);
        let other = Choice::of_value("other/n").unwrap();
        assert!(models.reaches(&other));
        assert!(!models.reaches(&Choice::of_value("missing/n").unwrap()));
        assert_eq!(models.efforts(&other), EFFORTS);
        // With no catalog entry, a level goes as its own word.
        for (effort, word) in [(ThinkingEffort::Off, "none"), (ThinkingEffort::Max, "max")] {
            let config = models.with_effort(&other, ModelConfig::new("n"), effort);
            let params = config.request_params.unwrap_or_default();
            assert_eq!(
                params.get("reasoning_effort"),
                Some(&Value::from(word)),
                "{params:?}"
            );
        }
    }

    #[test]
    fn a_provider_without_its_key_is_a_choice_that_asks_to_be_configured() {
        let models = models(ON_LOCAL, endpoints(), &[("other", "key")]);
        let unkeyed = Choice::of_value("local/m").unwrap();
        assert!(models.reaches(&unkeyed));
        let Err(unreached) = models.model(&unkeyed) else {
            panic!("a provider without its key gave a model");
        };
        assert!(unreached.configure);
        assert_eq!(
            unreached.why,
            "provider `local` has no key: run `rad-agent configure`"
        );
        assert!(models.model(&Choice::of_value("other/m").unwrap()).is_ok());
    }

    #[test]
    fn a_default_model_on_a_provider_not_set_up_asks_to_be_configured() {
        let config = crate::config::parse(ON_LOCAL).unwrap();
        let Err(unreached) = Models::read(&config, Vec::new(), &Held::default()) else {
            panic!("there were models with no provider set up");
        };
        assert!(unreached.configure);
        assert!(
            unreached
                .why
                .starts_with("default_model: provider `local` is not set up"),
            "{}",
            unreached.why
        );
        let unset = crate::config::parse("").unwrap();
        let Err(unreached) = Models::read(&unset, endpoints(), &Held::default()) else {
            panic!("there were models with no default_model");
        };
        assert!(!unreached.configure);
    }

    #[tokio::test]
    async fn a_provider_that_is_not_reached_lists_what_its_catalog_has() {
        let set_up: Vec<Definition> = (known::built_in().into_iter())
            .filter(|known| known.name == "deepseek")
            .collect();
        let named = set_up[0].models();
        assert!(!named.is_empty());
        let models = models(
            "default_model = { provider = \"deepseek\", model = \"deepseek-flash\" }\n",
            set_up,
            &[],
        );
        assert_eq!(
            models.groups().await,
            [Group {
                provider: "deepseek".to_string(),
                models: named,
            }]
        );
    }

    #[tokio::test]
    async fn the_configured_default_window_covers_a_model_the_catalog_does_not_know() {
        let set_up: Vec<Definition> = (known::built_in().into_iter())
            .filter(|known| known.name == "anthropic")
            .collect();
        let models = models(
            "default_model = { provider = \"anthropic\", model = \"claude-sonnet-4.6\", context_window = 65536 }\n",
            set_up,
            &[("anthropic", "key")],
        );
        let unknown = Choice::of_value("anthropic/no-such-model").unwrap();
        assert_eq!(
            models.model(&unknown).unwrap().window.tokens().await,
            Some(65_536)
        );
        let known = Choice::of_value("anthropic/claude-opus-4.6").unwrap();
        assert_eq!(
            models.model(&known).unwrap().window.tokens().await,
            Some(1_000_000)
        );
    }

    #[test]
    fn a_usage_without_a_cost_is_priced_from_the_catalog() {
        let usage = ProviderUsage::new(
            "gpt-4o".to_string(),
            Usage::new(Some(1_000), Some(100), Some(1_100)),
        );
        let estimated = priced("openai", usage.clone());
        let expected = maybe_get_canonical_model("openai", "gpt-4o")
            .and_then(|model| model.cost.estimate_cost(&usage.usage));
        assert!(expected.is_some(), "the catalog prices gpt-4o");
        assert_eq!(estimated.cost, expected);
        assert_eq!(estimated.cost_source, Some(CostSource::Estimated));

        // A cost the provider reported is kept.
        let mut reported = usage.clone();
        reported.cost = Some(0.25);
        reported.cost_source = Some(CostSource::ProviderReported);
        let kept = priced("openai", reported);
        assert_eq!(kept.cost, Some(0.25));
        assert_eq!(kept.cost_source, Some(CostSource::ProviderReported));

        // A model the catalog does not know is left without a cost.
        let unknown = ProviderUsage::new("no-such-model".to_string(), usage.usage);
        assert_eq!(priced("openai", unknown).cost, None);
    }

    #[tokio::test]
    async fn the_priced_provider_puts_the_catalog_cost_on_the_usage_it_streams() {
        struct Answering;

        #[async_trait]
        impl Provider for Answering {
            fn get_name(&self) -> &str {
                "answering"
            }

            async fn stream(
                &self,
                _model_config: &ModelConfig,
                _system: &str,
                _messages: &[Message],
                _tools: &[Tool],
            ) -> Result<MessageStream, ProviderError> {
                Ok(stream_from_single_message(
                    Message::assistant().with_text("hi").with_id("a"),
                    ProviderUsage::new(
                        "gpt-4o".to_string(),
                        Usage::new(Some(1_000), Some(100), Some(1_100)),
                    ),
                ))
            }
        }

        let provider = Priced::new(Arc::new(Answering), "openai");
        let stream = provider
            .stream(&ModelConfig::new("m"), "", &[], &[])
            .await
            .unwrap();
        let items: Vec<_> = stream.collect().await;
        let (_, usage) = items.into_iter().next().unwrap().unwrap();
        let usage = usage.expect("usage");
        assert!(usage.cost.is_some(), "{usage:?}");
        assert_eq!(usage.cost_source, Some(CostSource::Estimated));
    }

    #[test]
    fn the_providers_set_up_are_the_files_and_then_the_built_in_ones_turned_on() {
        let dir = std::env::temp_dir().join(format!("rad-agent-set-up-{}", std::process::id()));
        let home = Home::at(&dir);
        home.save(&setup::Setup {
            enabled: vec![
                "deepseek".to_string(),
                "openai".to_string(),
                "nothing".to_string(),
            ],
            ..setup::Setup::default()
        })
        .unwrap();
        home.save_custom(&known::endpoint(
            "deepinfra",
            "https://api.deepinfra.com/v1/openai",
        ))
        .unwrap();
        // A file named as a built-in provider is that provider here.
        home.save_custom(&known::endpoint("openai", "http://127.0.0.1:9/v1"))
            .unwrap();
        let set_up = set_up(&home, &home.setup().unwrap()).unwrap();
        let mut names: Vec<&str> = set_up.iter().map(|known| known.name.as_str()).collect();
        assert_eq!(names.pop(), Some("deepseek"));
        names.sort_unstable();
        assert_eq!(names, ["deepinfra", "openai"]);
        let openai = set_up.iter().find(|known| known.name == "openai").unwrap();
        assert!(!openai.is_openai());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
