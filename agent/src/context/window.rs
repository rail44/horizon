//! A model's context window, found once a process: what `default_model`'s
//! `context_window` says, else what the provider's `/models` listing
//! declares for the model, else oi-kit's model catalog, else nothing.
//! Without a window the context is not managed.

use std::time::Duration;

use oi_kit_provider_types::canonical::maybe_get_canonical_model;
use oi_kit_providers::api_client::ApiClient;
use serde_json::Value;
use tokio::sync::OnceCell;

/// How long the listing is waited for before the catalog is asked.
pub(crate) const LISTING_TIMEOUT: Duration = Duration::from_secs(10);

/// Where a model's window is found, and the window once it was.
pub(crate) struct Window {
    model: String,
    configured: Option<usize>,
    /// The provider's endpoint, with its key, to read the listing from.
    listing: Option<ApiClient>,
    /// The names the catalog is asked under, in order.
    catalog: Vec<String>,
    found: OnceCell<Option<usize>>,
}

impl Window {
    pub(crate) fn new(
        model: &str,
        configured: Option<usize>,
        listing: Option<ApiClient>,
        catalog: Vec<String>,
    ) -> Self {
        Self {
            model: model.to_string(),
            configured,
            listing,
            catalog,
            found: OnceCell::new(),
        }
    }

    /// A window that is `tokens`, asked of nothing.
    #[cfg(test)]
    pub(crate) fn known(tokens: Option<usize>) -> Self {
        Self {
            found: OnceCell::new_with(Some(tokens)),
            ..Self::new("", None, None, Vec::new())
        }
    }

    /// The window in tokens; `None` when nothing says it.
    pub(crate) async fn tokens(&self) -> Option<usize> {
        *self.found.get_or_init(|| self.find()).await
    }

    async fn find(&self) -> Option<usize> {
        if let Some(tokens) = self.configured.filter(|tokens| *tokens > 0) {
            return Some(tokens);
        }
        if let Some(client) = &self.listing
            && let Ok(response) = client.api_get("models").await
            && response.status.is_success()
            && let Some(tokens) =
                (response.payload.as_ref()).and_then(|listing| declared(listing, &self.model))
        {
            return Some(tokens);
        }
        (self.catalog.iter())
            .find_map(|provider| maybe_get_canonical_model(provider, &self.model))
            .map(|model| model.limit.context)
            .filter(|tokens| *tokens > 0)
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
        let configured = Window::new("m", Some(65_536), None, vec!["nowhere".into()]);
        assert_eq!(configured.tokens().await, Some(65_536));
        let unknown = Window::new("no-such-model-anywhere", None, None, vec!["nowhere".into()]);
        assert_eq!(unknown.tokens().await, None);
    }
}
