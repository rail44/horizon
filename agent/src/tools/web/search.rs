//! `web_search` through a search service, behind [`Search`] so another can
//! stand in. The one there is now is Exa's search API, its key
//! `EXA_API_KEY` read from the environment when the agent starts.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::HeaderValue;
use reqwest::{Client, Url, redirect};
use serde::{Deserialize, Serialize};

use super::{cut, read_capped};
use crate::tools::input::WebSearch as Input;
use crate::tools::output::{Response, SearchResult, WebSearch, error};

/// The environment variable Exa's key is read from.
pub(crate) const EXA_KEY: &str = "EXA_API_KEY";

const EXA_ENDPOINT: &str = "https://api.exa.ai/search";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_CONTENT_CHARACTERS: usize = 20_000;
const MAX_TITLE_CHARACTERS: usize = 500;
const MAX_URL_CHARACTERS: usize = 2_048;
const MAX_FIELD_CHARACTERS: usize = 500;

/// A search service.
#[async_trait]
pub(crate) trait Search: Send + Sync {
    /// At most `count` results for `query`, each with at most
    /// `max_characters` of what it says.
    async fn search(
        &self,
        query: &str,
        count: usize,
        max_characters: usize,
    ) -> Result<Vec<SearchResult>, String>;
}

/// Exa's search API.
pub(crate) struct Exa {
    client: Client,
    key: String,
}

impl Exa {
    /// Exa with `key`; `None` when no key is given.
    pub(crate) fn with_key(key: Option<String>) -> Option<Self> {
        let key = key.filter(|key| !key.trim().is_empty())?;
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .ok()?;
        Some(Self { client, key })
    }

    fn redact(&self, text: &str) -> String {
        text.replace(&self.key, "[REDACTED]")
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExaRequest<'a> {
    query: &'a str,
    num_results: usize,
    contents: ExaContents<'a>,
}

#[derive(Serialize)]
struct ExaContents<'a> {
    highlights: ExaHighlights<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExaHighlights<'a> {
    query: &'a str,
    max_characters: usize,
}

#[derive(Deserialize)]
struct ExaResponse {
    #[serde(default)]
    results: Vec<ExaResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExaResult {
    #[serde(default)]
    title: Option<String>,
    url: String,
    #[serde(default)]
    published_date: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    highlights: Vec<String>,
}

#[async_trait]
impl Search for Exa {
    async fn search(
        &self,
        query: &str,
        count: usize,
        max_characters: usize,
    ) -> Result<Vec<SearchResult>, String> {
        let body = ExaRequest {
            query,
            num_results: count,
            contents: ExaContents {
                highlights: ExaHighlights {
                    query,
                    max_characters,
                },
            },
        };
        let body = serde_json::to_vec(&body).map_err(|why| why.to_string())?;
        let mut key = HeaderValue::from_str(&self.key)
            .map_err(|_| format!("{EXA_KEY} is not a valid HTTP header value"))?;
        key.set_sensitive(true);
        let mut response = (self.client.post(EXA_ENDPOINT))
            .header("x-api-key", key)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|why| format!("Exa search request failed: {why}"))?;
        let status = response.status();
        let bytes = read_capped(&mut response, MAX_RESPONSE_BYTES, "Exa").await?;
        if !status.is_success() {
            let body = self.redact(String::from_utf8_lossy(&bytes).trim());
            return Err(format!(
                "Exa search returned HTTP {status}: {}",
                cut(&body, 2_000).0
            ));
        }
        let response: ExaResponse = serde_json::from_slice(&bytes)
            .map_err(|why| format!("Exa search returned invalid JSON: {why}"))?;
        let mut remaining = MAX_TOTAL_CONTENT_CHARACTERS;
        let mut results = Vec::new();
        for result in response.results.into_iter().take(count) {
            let Some(url) = public_url(self.redact(&result.url)) else {
                continue;
            };
            let content = match result.highlights.is_empty() {
                true => result.text.unwrap_or_default(),
                false => result.highlights.join("\n\n"),
            };
            let (content, _) = cut(&self.redact(&content), remaining.min(max_characters));
            remaining = remaining.saturating_sub(content.chars().count());
            let field = |value: Option<String>| {
                value.map(|value| cut(&self.redact(&value), MAX_FIELD_CHARACTERS).0)
            };
            results.push(SearchResult {
                title: cut(
                    &self.redact(&result.title.unwrap_or_default()),
                    MAX_TITLE_CHARACTERS,
                )
                .0,
                url,
                content,
                published_date: field(result.published_date),
                author: field(result.author),
            });
            if remaining == 0 {
                break;
            }
        }
        Ok(results)
    }
}

/// `url`, when it is an http(s) URL of a sensible length.
fn public_url(url: String) -> Option<String> {
    if url.chars().count() > MAX_URL_CHARACTERS {
        return None;
    }
    let parsed = Url::parse(&url).ok()?;
    matches!(parsed.scheme(), "http" | "https").then_some(url)
}

/// Searches for `input` with `service`.
pub(crate) async fn search(service: &dyn Search, input: &Input) -> Response {
    match (service.search(&input.query, input.count(), input.max_characters())).await {
        Ok(results) => Response::succeeded(WebSearch {
            query: input.query.clone(),
            results,
        }),
        Err(why) => error(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exa_needs_a_key_and_hides_it_in_what_it_answers() {
        assert!(Exa::with_key(None).is_none());
        assert!(Exa::with_key(Some("  ".into())).is_none());
        let exa = Exa::with_key(Some("secret-key".into())).unwrap();
        assert_eq!(exa.redact("bad key secret-key"), "bad key [REDACTED]");
        assert_eq!(public_url("ftp://example.com".into()), None);
        assert!(public_url("https://example.com/a".into()).is_some());
    }
}
