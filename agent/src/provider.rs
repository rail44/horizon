//! The models sessions run on: each `[[providers]]` entry of `config.toml`
//! the agent reaches, the models each one lists, and `default_model`, which
//! a session starts on (docs/agent-oikit-runtime-design.md, "実行時の切り替え").
//! A session switches among them through its config options.
//!
//! An entry is reached on OpenAI's chat-completions wire at its `base_url`
//! (the vendor's own endpoint when it has none), with the key from its
//! `api_key_env` (the vendor's own variable when it names none). Vendors
//! with a wire of their own (`anthropic`) are not carried over yet.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use horizon_config::{RawConfig, ResolvedProviderConfig};
use oi_kit_provider_types::base::Provider;
use oi_kit_provider_types::canonical::{CanonicalModel, maybe_get_canonical_model};
use oi_kit_provider_types::model::ModelConfig;
use oi_kit_provider_types::thinking::ThinkingEffort;
use oi_kit_providers::api_client::{ApiClient, AuthMethod};
use oi_kit_providers::openai::OpenAiProviderBuilder;
use oi_kit_providers::openai_compatible::OpenAiCompatibleProvider;
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::context::{Window, window};
use crate::record::Folded;

/// A model of a provider entry, as a session names it.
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

/// A provider entry the agent reaches, and the models it lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub(crate) provider: String,
    pub(crate) models: Vec<String>,
}

/// An entry the agent reaches: where, and with which key.
struct Reached {
    entry: ResolvedProviderConfig,
    host: String,
    secret: Option<String>,
}

/// Every model a session can run on, and the one it starts on.
pub(crate) struct Models {
    reached: Vec<Reached>,
    default: Choice,
    /// `small_model`, when it names an entry the agent reaches.
    small: Option<Choice>,
    default_effort: Option<ThinkingEffort>,
    /// `default_model`'s `context_window`.
    default_window: Option<usize>,
    built: Mutex<HashMap<Choice, Model>>,
    listed: OnceCell<Vec<Group>>,
}

impl Models {
    /// The models of `config`, keys read by `key`; or why there is none to
    /// run on: no `default_model`, or its entry not reached.
    pub(crate) fn read(
        config: &RawConfig,
        key: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let pair = config.resolved_default_model()?;
        let entries = config.resolved_providers().providers;
        let default_entry = (entries.iter())
            .find(|entry| entry.name == pair.provider)
            .ok_or_else(|| format!("no [[providers]] entry named `{}`", pair.provider))?;
        reach(default_entry, &key)?;
        let reached: Vec<Reached> = (entries.into_iter())
            .filter_map(|entry| {
                let (host, secret) = reach(&entry, &key).ok()?;
                Some(Reached {
                    entry,
                    host,
                    secret,
                })
            })
            .collect();
        let small = (config.resolved_small_model().ok())
            .map(|small| Choice {
                provider: small.provider.name,
                model: small.model,
            })
            .filter(|small| (reached.iter()).any(|at| at.entry.name == small.provider));
        Ok(Self {
            reached,
            default: Choice {
                provider: pair.provider,
                model: pair.model,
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
    pub(crate) fn titling(&self, session: &Choice) -> Result<Model, String> {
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

    /// Whether `choice` names an entry the agent reaches.
    pub(crate) fn reaches(&self, choice: &Choice) -> bool {
        (self.reached.iter()).any(|reached| reached.entry.name == choice.provider)
    }

    /// `choice` as a model to run on; or why it is not.
    pub(crate) fn model(&self, choice: &Choice) -> Result<Model, String> {
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(model) = built.get(choice) {
            return Ok(model.clone());
        }
        let reached = (self.reached.iter())
            .find(|reached| reached.entry.name == choice.provider)
            .ok_or_else(|| format!("provider `{}` is not reached", choice.provider))?;
        // The listing is read with the provider's own key; a client that
        // cannot be built leaves the window to the catalog.
        let listing = ApiClient::with_timeout_and_tls(
            reached.host.clone(),
            auth(reached.secret.clone()),
            window::LISTING_TIMEOUT,
            None,
        )
        .ok();
        let configured = (*choice == self.default)
            .then_some(self.default_window)
            .flatten();
        let model = Model {
            provider: provider(&reached.entry, reached.host.clone(), reached.secret.clone())?,
            config: ModelConfig::new(&choice.model),
            window: Arc::new(Window::new(
                &choice.model,
                configured,
                listing,
                vec![reached.entry.name.clone(), reached.entry.vendor.clone()],
            )),
        };
        built.insert(choice.clone(), model.clone());
        Ok(model)
    }

    /// The models each reached entry lists, read once a process; an entry
    /// whose listing does not read lists none.
    pub(crate) async fn groups(&self) -> &[Group] {
        self.listed
            .get_or_init(|| async {
                let mut groups = Vec::new();
                for reached in &self.reached {
                    groups.push(Group {
                        provider: reached.entry.name.clone(),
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

    /// `config` asking for `effort`. OpenAI's own endpoint is given it as
    /// oi-kit's effort, which its provider sends the way each model takes
    /// it (the Responses API's for those that need it); any other endpoint,
    /// as the request's `reasoning_effort`, which OpenAI's chat-completions
    /// wire carries for any model.
    pub(crate) fn with_effort(
        &self,
        choice: &Choice,
        config: ModelConfig,
        effort: ThinkingEffort,
    ) -> ModelConfig {
        let native = (self.reached.iter())
            .any(|reached| reached.entry.name == choice.provider && is_openai(reached));
        if native {
            return config.with_thinking_effort(effort);
        }
        let word = self.wire_effort(choice, effort);
        config.with_merged_request_params(
            [("reasoning_effort".to_string(), Value::from(word))].into(),
        )
    }

    /// The word `effort` is sent as for `choice`: the first of the words
    /// that level prefers that the catalog lists for the model, or the
    /// first word when it lists none.
    pub(crate) fn wire_effort(&self, choice: &Choice, effort: ThinkingEffort) -> String {
        let preferred = preferred_words(effort);
        let listed = self
            .catalog(choice)
            .and_then(|model| model.reasoning_efforts);
        (listed.as_deref())
            .and_then(|listed| {
                (preferred.iter()).find(|word| listed.iter().any(|value| value == *word))
            })
            .unwrap_or(&preferred[0])
            .to_string()
    }

    fn catalog(&self, choice: &Choice) -> Option<CanonicalModel> {
        let reached = (self.reached.iter()).find(|reached| reached.entry.name == choice.provider);
        let names = (reached.into_iter())
            .flat_map(|reached| [reached.entry.name.as_str(), reached.entry.vendor.as_str()]);
        names
            .into_iter()
            .find_map(|name| maybe_get_canonical_model(name, &choice.model))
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

/// The words a level is sent as on OpenAI's wire, most preferred first:
/// oi-kit's own order.
fn preferred_words(effort: ThinkingEffort) -> &'static [&'static str] {
    match effort {
        ThinkingEffort::Off => &["none", "minimal", "low"],
        ThinkingEffort::Low => &["low", "minimal", "medium", "high", "xhigh"],
        ThinkingEffort::Medium => &["medium", "high", "low", "xhigh"],
        ThinkingEffort::High => &["high", "medium", "xhigh", "low"],
        ThinkingEffort::Max => &["max", "xhigh", "high", "medium", "low"],
    }
}

/// The models `reached`'s `/models` lists, in its order.
async fn listed(reached: &Reached) -> Vec<String> {
    let Ok(client) = ApiClient::with_timeout_and_tls(
        reached.host.clone(),
        auth(reached.secret.clone()),
        window::LISTING_TIMEOUT,
        None,
    ) else {
        return Vec::new();
    };
    match client.api_get("models").await {
        Ok(response) if response.status.is_success() => {
            response.payload.as_ref().map(model_ids).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// The ids of a `/models` listing: its entries under `data`, or the
/// listing itself.
pub(crate) fn model_ids(listing: &Value) -> Vec<String> {
    let entries = listing.get("data").unwrap_or(listing);
    (entries.as_array().into_iter().flatten())
        .filter_map(|entry| entry.get("id")?.as_str().map(str::to_string))
        .collect()
}

/// Where `entry` is reached, and its key as `key` reads it; or why it is
/// not reached.
fn reach(
    entry: &ResolvedProviderConfig,
    key: impl Fn(&str) -> Option<String>,
) -> Result<(String, Option<String>), String> {
    let endpoint = Endpoint::of(entry)?;
    let variable = (entry.api_key_env.clone()).unwrap_or_else(|| endpoint.key_variable.to_string());
    let secret = key(&variable).filter(|key| !key.is_empty());
    if secret.is_none() && endpoint.needs_key {
        return Err(format!(
            "provider `{}` has no key: `{variable}` is not set",
            entry.name
        ));
    }
    let host = (entry.base_url.clone()).unwrap_or_else(|| endpoint.url.to_string());
    Ok((host, secret))
}

fn auth(secret: Option<String>) -> AuthMethod {
    secret.map_or(AuthMethod::NoAuth, AuthMethod::BearerToken)
}

/// `entry` as a provider at `host`, with `secret` for its key.
fn provider(
    entry: &ResolvedProviderConfig,
    host: String,
    secret: Option<String>,
) -> Result<Arc<dyn Provider>, String> {
    let failed = |error: anyhow::Error| format!("provider `{}`: {error}", entry.name);
    // OpenAI itself is reached by oi-kit's own provider of it, which sends
    // a model that needs the Responses API there.
    if entry.vendor == "openai" && is_openai_host(&host) {
        let client = ApiClient::new_with_tls(OPENAI_ORIGIN.to_string(), auth(secret), None)
            .map_err(failed)?;
        let provider = OpenAiProviderBuilder::new(client)
            .name(entry.name.clone())
            .native_openai(true)
            .build();
        return Ok(Arc::new(provider));
    }
    let client = ApiClient::new_with_tls(host, auth(secret), None).map_err(failed)?;
    Ok(Arc::new(OpenAiCompatibleProvider::new(
        entry.name.clone(),
        client,
        String::new(),
    )))
}

/// OpenAI's own endpoint, which its provider adds its paths to.
const OPENAI_ORIGIN: &str = "https://api.openai.com";

/// Whether `host` is OpenAI's own endpoint.
fn is_openai_host(host: &str) -> bool {
    host.trim_end_matches('/')
        .strip_prefix(OPENAI_ORIGIN)
        .is_some_and(|rest| rest.is_empty() || rest == "/v1")
}

fn is_openai(reached: &Reached) -> bool {
    reached.entry.vendor == "openai" && is_openai_host(&reached.host)
}

/// Where a vendor is reached when its entry says nothing more.
struct Endpoint {
    url: &'static str,
    key_variable: &'static str,
    /// Whether a request without a key is refused, so a missing key is
    /// told before any request.
    needs_key: bool,
}

impl Endpoint {
    fn of(entry: &ResolvedProviderConfig) -> Result<Self, String> {
        match entry.vendor.as_str() {
            "openai" => Ok(Self {
                url: "https://api.openai.com/v1",
                key_variable: "OPENAI_API_KEY",
                needs_key: true,
            }),
            // A local ollama answers without a key; ollama.com does not.
            "ollama" => Ok(Self {
                url: "http://localhost:11434/v1",
                key_variable: "OLLAMA_API_KEY",
                needs_key: entry.base_url.is_some(),
            }),
            vendor => Err(format!(
                "provider `{}`: vendor `{vendor}` is not reached by this agent yet",
                entry.name
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(text: &str) -> Models {
        let config = horizon_config::parse(text).unwrap();
        Models::read(&config, |_| Some("key".to_string())).unwrap()
    }

    const TWO_PROVIDERS: &str = "default_model = { provider = \"local\", model = \"m\", effort = \"xhigh\" }\n\
         [[providers]]\nname = \"local\"\nvendor = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
         [[providers]]\nname = \"other\"\nvendor = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\n";

    #[test]
    fn openai_itself_is_told_apart_from_endpoints_that_speak_its_wire() {
        assert!(is_openai_host("https://api.openai.com/v1"));
        assert!(is_openai_host("https://api.openai.com/v1/"));
        assert!(is_openai_host("https://api.openai.com"));
        assert!(!is_openai_host("https://api.deepinfra.com/v1/openai"));
        assert!(!is_openai_host("https://api.openai.com.example/v1"));
    }

    #[test]
    fn openai_itself_takes_the_effort_as_oi_kits_and_other_endpoints_as_reasoning_effort() {
        let models = models(
            "default_model = { provider = \"openai\", model = \"gpt-6.2-sol\" }\n\
             [[providers]]\nname = \"openai\"\nvendor = \"openai\"\n\
             [[providers]]\nname = \"deepinfra\"\nvendor = \"openai\"\n\
             base_url = \"https://api.deepinfra.com/v1/openai\"\n",
        );
        let native = Choice::of_value("openai/gpt-6.2-sol").unwrap();
        let config = models.with_effort(
            &native,
            ModelConfig::new("gpt-6.2-sol"),
            ThinkingEffort::High,
        );
        let params = config.request_params.unwrap_or_default();
        assert!(params.contains_key("thinking_effort"), "{params:?}");
        assert!(!params.contains_key("reasoning_effort"), "{params:?}");

        let other = Choice::of_value("deepinfra/deepseek-ai/DeepSeek-V4.1-Flash").unwrap();
        let config = models.with_effort(&other, ModelConfig::new("m"), ThinkingEffort::High);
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
        let models = models(TWO_PROVIDERS);
        assert_eq!(models.default_effort(), ThinkingEffort::High);
    }

    #[test]
    fn every_reached_entry_is_a_choice_and_an_unknown_model_takes_every_level() {
        let models = models(TWO_PROVIDERS);
        let other = Choice::of_value("other/n").unwrap();
        assert!(models.reaches(&other));
        assert!(!models.reaches(&Choice::of_value("missing/n").unwrap()));
        assert_eq!(models.efforts(&other), EFFORTS);
        // With no catalog entry, a level goes as its first word.
        assert_eq!(models.wire_effort(&other, ThinkingEffort::Off), "none");
        assert_eq!(models.wire_effort(&other, ThinkingEffort::Max), "max");
    }

    #[test]
    fn a_listing_names_its_models_under_data_or_as_itself() {
        let listing = serde_json::json!({ "data": [{ "id": "a" }, { "id": "b" }, { "no": 1 }] });
        assert_eq!(model_ids(&listing), ["a", "b"]);
        assert_eq!(model_ids(&serde_json::json!([{ "id": "c" }])), ["c"]);
        assert!(model_ids(&serde_json::json!({ "object": "list" })).is_empty());
    }

    fn entry(
        vendor: &str,
        base_url: Option<&str>,
        api_key_env: Option<&str>,
    ) -> ResolvedProviderConfig {
        ResolvedProviderConfig {
            name: "entry".to_string(),
            vendor: vendor.to_string(),
            base_url: base_url.map(str::to_string),
            api_key_env: api_key_env.map(str::to_string),
            decision_url: None,
        }
    }

    /// `entry` reached and made a provider, its key read by `key`.
    fn provider(
        entry: &ResolvedProviderConfig,
        key: impl Fn(&str) -> Option<String>,
    ) -> Result<Arc<dyn Provider>, String> {
        let (host, secret) = reach(entry, key)?;
        super::provider(entry, host, secret)
    }

    #[test]
    fn an_entry_without_its_key_is_refused_by_the_variable_it_names() {
        let error = provider(&entry("openai", None, Some("MY_KEY")), |_| None)
            .err()
            .unwrap();
        assert!(error.contains("`MY_KEY`"), "{error}");
        let error = provider(&entry("openai", None, None), |_| None)
            .err()
            .unwrap();
        assert!(error.contains("`OPENAI_API_KEY`"), "{error}");
    }

    #[test]
    fn a_local_ollama_needs_no_key_and_a_remote_one_does() {
        assert!(provider(&entry("ollama", None, None), |_| None).is_ok());
        assert!(
            provider(
                &entry("ollama", Some("https://ollama.com/v1"), None),
                |_| None
            )
            .is_err()
        );
    }

    #[test]
    fn an_entry_with_its_key_is_reached() {
        let named = |var: &str| (var == "MY_KEY").then(|| "secret".to_string());
        let provider = provider(
            &entry("openai", Some("http://127.0.0.1:9/v1"), Some("MY_KEY")),
            named,
        );
        assert_eq!(provider.unwrap().get_name(), "entry");
    }

    #[test]
    fn a_vendor_not_carried_over_is_told() {
        let error = provider(&entry("anthropic", None, None), |_| Some("key".into()))
            .err()
            .unwrap();
        assert!(error.contains("`anthropic`"), "{error}");
    }
}
