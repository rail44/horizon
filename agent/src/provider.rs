//! The model a session runs on: `config.toml`'s `default_model` and the
//! `[[providers]]` entry it names, reached through oi-kit-providers.
//!
//! An entry is reached on OpenAI's chat-completions wire at its `base_url`
//! (the vendor's own endpoint when it has none), with the key from its
//! `api_key_env` (the vendor's own variable when it names none). Vendors
//! with a wire of their own (`anthropic`) are not carried over yet.

use std::sync::Arc;

use horizon_config::{RawConfig, ResolvedProviderConfig};
use oi_kit_provider_types::base::Provider;
use oi_kit_provider_types::model::ModelConfig;
use oi_kit_providers::api_client::{ApiClient, AuthMethod};
use oi_kit_providers::openai_compatible::OpenAiCompatibleProvider;

use crate::context::{Window, window};

/// A provider, the model asked of it, and the model's context window.
#[derive(Clone)]
pub(crate) struct Model {
    pub(crate) provider: Arc<dyn Provider>,
    pub(crate) config: ModelConfig,
    pub(crate) window: Arc<Window>,
}

/// The `default_model` of `config`, its key read by `key`, or why there is
/// none to run on.
pub(crate) fn default_model(
    config: &RawConfig,
    key: impl Fn(&str) -> Option<String>,
) -> Result<Model, String> {
    let pair = config.resolved_default_model()?;
    let entry = (config.resolved_providers().providers.into_iter())
        .find(|entry| entry.name == pair.provider)
        .ok_or_else(|| format!("no [[providers]] entry named `{}`", pair.provider))?;
    let (host, secret) = reach(&entry, key)?;
    // The listing is read with the provider's own key; a client that cannot
    // be built leaves the window to the catalog.
    let listing = ApiClient::with_timeout_and_tls(
        host.clone(),
        auth(secret.clone()),
        window::LISTING_TIMEOUT,
        None,
    )
    .ok();
    Ok(Model {
        provider: provider(&entry, host, secret)?,
        config: ModelConfig::new(&pair.model),
        window: Arc::new(Window::new(
            &pair.model,
            pair.context_window,
            listing,
            vec![entry.name.clone(), entry.vendor.clone()],
        )),
    })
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
    let client = ApiClient::new_with_tls(host, auth(secret), None)
        .map_err(|error| format!("provider `{}`: {error}", entry.name))?;
    Ok(Arc::new(OpenAiCompatibleProvider::new(
        entry.name.clone(),
        client,
        String::new(),
    )))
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
