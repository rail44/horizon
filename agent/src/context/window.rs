//! A model's context window, found once a process: what `default_model`'s
//! `context_window` says, else what the provider's `/models` listing
//! declares for the model, else oi-kit's model catalog, else the configured
//! default window, else nothing. A model that is an alias or a router takes
//! the window of the model its responses name. Without a window the context
//! is not managed.

use std::time::Duration;

use oi_kit_provider_types::canonical::maybe_get_canonical_model;
use oi_kit_providers::api_client::ApiClient;
use serde_json::Value;
use tokio::sync::OnceCell;

/// How long the listing is waited for before the catalog is asked.
pub(crate) const LISTING_TIMEOUT: Duration = Duration::from_secs(10);

/// A session whose last response named a model.
pub(crate) trait ObservedModel {
    /// The model the last response named, when that response came after
    /// the model was last switched.
    fn observed_model(&self) -> Option<&str> {
        None
    }
}

/// Where a model's window is found, and the window once it was.
pub(crate) struct Window {
    model: String,
    /// `default_model`'s `context_window` for the default model itself.
    configured: Option<usize>,
    /// `default_model`'s `context_window`, for a model neither the listing
    /// nor the catalog knows.
    fallback: Option<usize>,
    /// The provider's endpoint, with its key, to read the listing from.
    listing: Option<ApiClient>,
    /// The id the catalog is asked under.
    catalog: String,
    /// The listing's payload, read at most once.
    listed: OnceCell<Option<Value>>,
    found: OnceCell<Option<usize>>,
}

impl Window {
    pub(crate) fn new(
        model: &str,
        configured: Option<usize>,
        fallback: Option<usize>,
        listing: Option<ApiClient>,
        catalog: String,
    ) -> Self {
        Self {
            model: model.to_string(),
            configured,
            fallback,
            listing,
            catalog,
            listed: OnceCell::new(),
            found: OnceCell::new(),
        }
    }

    /// A window that is `tokens`, asked of nothing.
    #[cfg(test)]
    pub(crate) fn known(tokens: Option<usize>) -> Self {
        Self {
            found: OnceCell::new_with(Some(tokens)),
            configured: tokens,
            ..Self::new("", None, None, None, String::new())
        }
    }

    /// The window in tokens; `None` when nothing says it.
    pub(crate) async fn tokens(&self) -> Option<usize> {
        *self.found.get_or_init(|| self.find(&self.model)).await
    }

    /// The window for `model`, when a response named one other than the
    /// model selected: an alias or router's underlying model.
    pub(crate) async fn tokens_for(&self, model: &str) -> Option<usize> {
        if model.is_empty() || model == self.model {
            return self.tokens().await;
        }
        self.find(model).await
    }

    /// The window for the model a response named, else for the model
    /// selected.
    pub(crate) async fn tokens_for_session(&self, observed: Option<&str>) -> Option<usize> {
        match observed {
            Some(model) => self.tokens_for(model).await,
            None => self.tokens().await,
        }
    }

    async fn find(&self, model: &str) -> Option<usize> {
        if model == self.model
            && let Some(tokens) = self.configured.filter(|tokens| *tokens > 0)
        {
            return Some(tokens);
        }
        if let Some(tokens) = self.listed(model).await {
            return Some(tokens);
        }
        if let Some(tokens) = maybe_get_canonical_model(&self.catalog, model)
            .map(|model| model.limit.context)
            .filter(|tokens| *tokens > 0)
        {
            return Some(tokens);
        }
        self.fallback.filter(|tokens| *tokens > 0)
    }

    async fn listed(&self, model: &str) -> Option<usize> {
        let payload = self
            .listed
            .get_or_init(|| async {
                let client = self.listing.as_ref()?;
                let response = client.api_get("models").await.ok()?;
                response
                    .status
                    .is_success()
                    .then_some(response.payload)
                    .flatten()
            })
            .await;
        payload
            .as_ref()
            .and_then(|listing| declared(listing, model))
    }
}

/// The fields providers declare a model's window in on its entry of an
/// OpenAI-shaped `/models` listing; none of them is OpenAI's own.
const DECLARED: &[&[&str]] = &[
    &["context_length"],
    &["metadata", "context_length"],
    &["context_window"],
    &["max_context_length"],
];

/// The window `listing` declares for `model`: the first of [`DECLARED`] its
/// entry has as a positive number. The entries are under `data`, or are
/// the listing itself.
pub(crate) fn declared(listing: &Value, model: &str) -> Option<usize> {
    let entries = listing.get("data").unwrap_or(listing).as_array()?;
    let entry =
        (entries.iter()).find(|entry| entry.get("id").and_then(Value::as_str) == Some(model))?;
    DECLARED.iter().find_map(|path| {
        let value = (path.iter()).try_fold(entry, |value, key| value.get(key))?;
        let tokens = value.as_u64().filter(|tokens| *tokens > 0)?;
        usize::try_from(tokens).ok()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_listing_declares_the_window_in_the_field_its_provider_uses() {
        let deepinfra = json!({ "data": [
            { "id": "other", "metadata": { "context_length": 1 } },
            { "id": "m", "metadata": { "context_length": 1_048_576, "max_tokens": 1_048_576 } },
        ] });
        assert_eq!(declared(&deepinfra, "m"), Some(1_048_576));
        let groq = json!({ "data": [{ "id": "m", "context_window": 131_072 }] });
        assert_eq!(declared(&groq, "m"), Some(131_072));
        let mistral = json!({ "data": [{ "id": "m", "max_context_length": 32_768 }] });
        assert_eq!(declared(&mistral, "m"), Some(32_768));
        // Together's listing is the array itself.
        let together = json!([{ "id": "m", "context_length": 8_192 }]);
        assert_eq!(declared(&together, "m"), Some(8_192));
    }

    #[test]
    fn a_listing_without_a_positive_window_for_the_model_declares_none() {
        let openai = json!({ "data": [{ "id": "m", "object": "model", "owned_by": "x" }] });
        assert_eq!(declared(&openai, "m"), None);
        let zero = json!({ "data": [{ "id": "m", "context_length": 0 }] });
        assert_eq!(declared(&zero, "m"), None);
        let null =
            json!({ "data": [{ "id": "m", "context_length": null, "context_window": 4_096 }] });
        assert_eq!(declared(&null, "m"), Some(4_096));
        let elsewhere = json!({ "data": [{ "id": "other", "context_length": 9 }] });
        assert_eq!(declared(&elsewhere, "m"), None);
    }

    #[tokio::test]
    async fn the_configured_window_is_taken_first_and_nothing_known_is_none() {
        let configured = Window::new("m", Some(65_536), None, None, "nowhere".into());
        assert_eq!(configured.tokens().await, Some(65_536));
        let unknown = Window::new("no-such-model-anywhere", None, None, None, "nowhere".into());
        assert_eq!(unknown.tokens().await, None);
    }

    #[tokio::test]
    async fn an_alias_takes_the_window_of_the_model_a_response_names() {
        let alias = Window::new("auto", None, None, None, "openai".into());
        assert_eq!(alias.tokens().await, None);
        assert_eq!(alias.tokens_for("gpt-4o").await, Some(128_000));
        assert_eq!(alias.tokens_for("no-such-model-anywhere").await, None);
    }

    #[tokio::test]
    async fn the_configured_window_is_the_selected_models_and_a_fallback_for_another() {
        let alias = Window::new("auto", Some(65_536), Some(65_536), None, "openai".into());
        assert_eq!(alias.tokens().await, Some(65_536));
        assert_eq!(alias.tokens_for("gpt-4o").await, Some(128_000));
        assert_eq!(
            alias.tokens_for("no-such-model-anywhere").await,
            Some(65_536)
        );
    }

    #[tokio::test]
    async fn an_unknown_model_takes_the_configured_default_window() {
        let unknown = Window::new("no-such-model-anywhere", None, None, None, "nowhere".into());
        assert_eq!(unknown.tokens().await, None);
        let defaulted = Window::new(
            "no-such-model-anywhere",
            None,
            Some(65_536),
            None,
            "nowhere".into(),
        );
        assert_eq!(defaulted.tokens().await, Some(65_536));
        assert_eq!(defaulted.tokens_for("another-unknown").await, Some(65_536));
    }
}
