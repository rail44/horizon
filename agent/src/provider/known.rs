//! The providers there are to set up: the built-in ones, which are
//! oi-kit's declared providers and the three this agent declares beside
//! them, and those of `providers/` (docs/provider-configuration.md). Each
//! is reached by oi-kit's own provider of its kind.

use std::sync::Arc;

use oi_kit_provider_types::base::Provider;
use oi_kit_provider_types::canonical::catalog_model_names;
use oi_kit_providers::api_client::{ApiClient, AuthMethod};
use oi_kit_providers::declarative::{
    DeclarativeProviderConfig, KeyResolver, ProviderEngine, deserialize_provider_config,
    fixed_provider_config_entries, from_json,
};
use oi_kit_providers::openai::{OpenAiProviderBuilder, derive_base_path};
use serde_json::json;

/// OpenAI's own endpoint, which its provider adds its paths to.
const OPENAI_ORIGIN: &str = "https://api.openai.com";

/// What this agent declares beside oi-kit's: the vendors oi-kit reaches
/// with a provider of their own and declares nowhere.
const OWN: &[&str] = &[
    r#"{"name": "anthropic", "engine": "anthropic", "display_name": "Anthropic",
        "description": "Claude models, at Anthropic's own endpoint",
        "api_key_env": "ANTHROPIC_API_KEY", "base_url": "https://api.anthropic.com",
        "models": []}"#,
    r#"{"name": "ollama", "engine": "openai", "display_name": "Ollama",
        "description": "Models a local Ollama serves",
        "api_key_env": "", "base_url": "http://localhost:11434/v1",
        "requires_auth": false, "models": []}"#,
];

/// Whether a provider is reached with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    /// It is not reached without one.
    Needed,
    /// It takes one, and is reached without.
    Taken,
    /// It takes none.
    None,
}

/// A provider there is to set up.
#[derive(Clone, Debug)]
pub(crate) struct Definition {
    /// What `config.toml`'s pairs and the keystore name it by.
    pub(crate) name: String,
    /// What a person is shown of it.
    pub(crate) display: String,
    pub(crate) about: Option<String>,
    pub(crate) key: Key,
    how: How,
}

#[derive(Clone, Debug)]
enum How {
    /// OpenAI itself, reached by oi-kit's provider of it, which sends a
    /// model that needs the Responses API there.
    OpenAi,
    Declared(Box<DeclarativeProviderConfig>),
}

/// The built-in providers: OpenAI, this agent's own declarations, and
/// oi-kit's, each named by its definition's file.
pub(crate) fn built_in() -> Vec<Definition> {
    let openai = Definition {
        name: "openai".to_string(),
        display: "OpenAI".to_string(),
        about: Some("GPT models, at OpenAI's own endpoint".to_string()),
        key: Key::Needed,
        how: How::OpenAi,
    };
    let own = (OWN.iter()).filter_map(|json| deserialize_provider_config(json).ok());
    let own = own.map(|config| declared(config.name.clone(), config));
    let fixed = (fixed_provider_config_entries().into_iter()).filter_map(|(file, json)| {
        let config = deserialize_provider_config(json).ok()?;
        // One that is told where it is by a variable it has no default
        // for is not reached from here.
        let placed = (config.env_vars.iter().flatten()).all(|var| !var.required);
        placed.then(|| declared(file.trim_end_matches(".json").to_string(), config))
    });
    std::iter::once(openai).chain(own).chain(fixed).collect()
}

/// The providers of `configs`, the files of `providers/`.
pub(crate) fn custom(configs: Vec<DeclarativeProviderConfig>) -> Vec<Definition> {
    (configs.into_iter())
        .map(|config| declared(config.name.clone(), config))
        .collect()
}

fn declared(name: String, mut config: DeclarativeProviderConfig) -> Definition {
    // oi-kit asks for a key by the name of a variable, and for none where
    // no variable is named; here the key is the provider's own.
    if config.requires_auth && config.auth.is_none() && config.api_key_env.is_empty() {
        config.api_key_env = "HORIZON".to_string();
    }
    let key = match (config.api_key_env.is_empty(), config.requires_auth) {
        (true, _) => Key::None,
        (false, true) => Key::Needed,
        (false, false) => Key::Taken,
    };
    Definition {
        name,
        display: config.display_name.clone(),
        about: config.description.clone(),
        key,
        how: How::Declared(Box::new(config)),
    }
}

/// An endpoint that speaks OpenAI's chat-completions wire at `base_url`,
/// as the file of the provider `name`. `base_url` is what an OpenAI client
/// is given: the paths are under it as it is written.
pub(crate) fn endpoint(name: &str, base_url: &str) -> DeclarativeProviderConfig {
    let base_url = base_url.trim().trim_end_matches('/');
    let path = (reqwest::Url::parse(base_url).ok())
        .map(|url| url.path().trim_matches('/').to_string())
        .unwrap_or_default();
    let chat = match path.is_empty() {
        true => "chat/completions".to_string(),
        false => format!("{path}/chat/completions"),
    };
    let config = json!({
        "name": name, "engine": "openai", "display_name": name,
        "base_url": base_url, "base_path": chat, "models": [],
    });
    deserialize_provider_config(&config.to_string()).expect("an endpoint's file")
}

/// A key oi-kit is given whatever variable it asks for.
struct Given(Option<String>);

#[derive(Debug)]
struct NoKey;

impl std::fmt::Display for NoKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no key is stored")
    }
}

impl std::error::Error for NoKey {}

impl KeyResolver for Given {
    type Error = NoKey;

    fn resolve_key(&self, _variable: &str) -> Result<String, NoKey> {
        self.0.clone().ok_or(NoKey)
    }
}

impl Definition {
    /// The provider, reached with `key`; why it is not one.
    pub(crate) fn provider(&self, key: Option<String>) -> Result<Arc<dyn Provider>, String> {
        let failed = |error: anyhow::Error| format!("provider `{}`: {error}", self.name);
        match &self.how {
            How::OpenAi => {
                let auth = key.map_or(AuthMethod::NoAuth, AuthMethod::BearerToken);
                let client = ApiClient::new_with_tls(OPENAI_ORIGIN.to_string(), auth, None)
                    .map_err(failed)?;
                let provider = OpenAiProviderBuilder::new(client)
                    .name(self.name.clone())
                    .native_openai(true)
                    .build();
                Ok(Arc::new(provider))
            }
            How::Declared(config) => {
                let json = serde_json::to_string(config).map_err(|error| failed(error.into()))?;
                (from_json(&json, None, Given(key)).map(Arc::from)).map_err(failed)
            }
        }
    }

    /// The endpoint whose `/models` lists the provider's models in
    /// OpenAI's shape, with `key`: the listing a model's window is read
    /// from. None for a provider of another wire, or one placed by a
    /// variable.
    pub(crate) fn listing(
        &self,
        key: Option<String>,
        timeout: std::time::Duration,
    ) -> Option<ApiClient> {
        let host = match &self.how {
            How::OpenAi => format!("{OPENAI_ORIGIN}/v1"),
            How::Declared(config) => {
                if config.engine != ProviderEngine::OpenAI || config.base_url.contains("${") {
                    return None;
                }
                let url = reqwest::Url::parse(&config.base_url).ok()?;
                let chat =
                    (config.base_path.clone()).unwrap_or_else(|| derive_base_path(url.path()));
                let under = chat.trim_matches('/').strip_suffix("chat/completions")?;
                let origin = url.origin().ascii_serialization();
                format!("{origin}/{}", under.trim_end_matches('/'))
            }
        };
        let auth = key.map_or(AuthMethod::NoAuth, AuthMethod::BearerToken);
        ApiClient::with_timeout_and_tls(host, auth, timeout, None).ok()
    }

    /// The models its definition names, or the ones oi-kit's catalog has
    /// for it when it names none, without asking it.
    pub(crate) fn models(&self) -> Vec<String> {
        match &self.how {
            How::OpenAi => catalog_model_names("openai"),
            How::Declared(config) => {
                let named: Vec<String> = config
                    .models
                    .iter()
                    .map(|model| model.name.clone())
                    .collect();
                if named.is_empty() {
                    catalog_model_names(config.catalog_id())
                } else {
                    named
                }
            }
        }
    }

    /// The names oi-kit's model catalog is asked under, in order.
    pub(crate) fn catalog(&self) -> Vec<String> {
        let mut names = vec![self.name.clone()];
        if let How::Declared(config) = &self.how {
            names.extend(config.catalog_provider_id.clone());
            names.push(config.name.clone());
            names.push(engine_word(&config.engine).to_string());
        }
        names.dedup();
        names
    }

    /// Whether it is OpenAI itself, whose provider takes an effort as
    /// oi-kit's own.
    pub(crate) fn is_openai(&self) -> bool {
        matches!(self.how, How::OpenAi)
    }

    /// Whether it is reached on OpenAI's chat-completions wire, which
    /// carries an effort as the request's `reasoning_effort`.
    pub(crate) fn speaks_openai(&self) -> bool {
        match &self.how {
            How::OpenAi => true,
            How::Declared(config) => config.engine == ProviderEngine::OpenAI,
        }
    }
}

fn engine_word(engine: &ProviderEngine) -> &'static str {
    match engine {
        ProviderEngine::OpenAI => "openai",
        ProviderEngine::Ollama => "ollama",
        ProviderEngine::Anthropic => "anthropic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_providers_are_named_by_their_definitions_files() {
        let built_in = built_in();
        let names: Vec<&str> = built_in.iter().map(|known| known.name.as_str()).collect();
        for name in [
            "openai",
            "anthropic",
            "ollama",
            "deepseek",
            "fireworks",
            "ollama_cloud",
        ] {
            assert!(names.contains(&name), "{name} in {names:?}");
        }
        // A definition's own name is not what it is named by here.
        assert!(!names.contains(&"custom_deepseek"));
        // One placed by a variable it has no default for is left out.
        assert!(!names.contains(&"tanzu"));
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "a name is there twice");
    }

    #[test]
    fn a_provider_is_reached_with_its_key_or_says_it_has_none() {
        let built_in = built_in();
        let of = |name: &str| built_in.iter().find(|known| known.name == name).unwrap();
        assert_eq!(of("deepseek").key, Key::Needed);
        assert_eq!(of("ollama").key, Key::None);
        assert_eq!(of("lmstudio").key, Key::Taken);
        assert!(of("deepseek").provider(Some("key".to_string())).is_ok());
        let unkeyed = of("deepseek").provider(None).err().unwrap();
        assert!(unkeyed.contains("no key is stored"), "{unkeyed}");
        assert!(of("ollama").provider(None).is_ok());
        assert!(of("lmstudio").provider(None).is_ok());
        assert!(of("anthropic").provider(Some("key".to_string())).is_ok());
        assert!(of("openai").provider(Some("key".to_string())).is_ok());
    }

    #[test]
    fn an_endpoint_is_reached_under_its_base_url_as_written() {
        let config = endpoint("deepinfra", "https://api.deepinfra.com/v1/openai/");
        assert_eq!(config.base_url, "https://api.deepinfra.com/v1/openai");
        assert_eq!(
            config.base_path.as_deref(),
            Some("v1/openai/chat/completions")
        );
        let known = custom(vec![config]).remove(0);
        assert_eq!(known.key, Key::Needed);
        assert!(known.provider(None).is_err());
        assert!(known.provider(Some("key".to_string())).is_ok());
        let listing = known
            .listing(None, std::time::Duration::from_secs(1))
            .unwrap();
        assert_eq!(listing.host(), "https://api.deepinfra.com/v1/openai");
        let bare = custom(vec![endpoint("local", "http://127.0.0.1:8080")]).remove(0);
        let listing = bare
            .listing(None, std::time::Duration::from_secs(1))
            .unwrap();
        assert_eq!(listing.host(), "http://127.0.0.1:8080/");
    }

    #[test]
    fn a_listing_is_under_what_a_definition_derives_its_chat_path_from() {
        let built_in = built_in();
        let of = |name: &str| built_in.iter().find(|known| known.name == name).unwrap();
        let listing = |name: &str| {
            (of(name).listing(None, std::time::Duration::from_secs(1)))
                .map(|client| client.host().to_string())
        };
        assert_eq!(
            listing("openai").as_deref(),
            Some("https://api.openai.com/v1")
        );
        assert_eq!(
            listing("deepseek").as_deref(),
            Some("https://api.deepseek.com/v1")
        );
        assert_eq!(
            listing("ollama").as_deref(),
            Some("http://localhost:11434/v1")
        );
        assert_eq!(listing("anthropic"), None);
        assert_eq!(listing("lmstudio"), None);
    }
}
