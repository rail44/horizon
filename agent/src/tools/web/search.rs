//! `web_search` through a search service, behind [`Search`] so another can
//! stand in. Exa answers it: through its search API with the key
//! `rad-agent configure` stored for it, read with the configuration, or
//! without a key through its public MCP server ([`ExaPublic`]), which a
//! person lets the session reach first. What one call returns of the
//! results' excerpts is capped in all ([`MAX_TOTAL_CONTENT_CHARACTERS`]).

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderValue, RETRY_AFTER};
use reqwest::{Client, StatusCode, Url, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::read_capped;
use crate::text::cut;
use crate::tools::input::WebSearch as Input;
use crate::tools::output::{Response, SearchResult, WebSearch, error};

/// Exa's key, which the search takes.
pub(crate) const KEY: crate::parts::KeyTaken = crate::parts::KeyTaken {
    part: "web_search",
    name: "exa",
    display: "Exa",
    about: "searches with Exa's API",
    without: "web_search goes through Exa's public search, which is limited",
};

const EXA_ENDPOINT: &str = "https://api.exa.ai/search";
/// Exa's public MCP server, which answers without a key.
const EXA_PUBLIC_ENDPOINT: &str = "https://mcp.exa.ai/mcp";
/// The host of [`EXA_PUBLIC_ENDPOINT`].
const EXA_PUBLIC_HOST: &str = "mcp.exa.ai";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// The excerpts one call returns in all, in characters: 10,000 tokens.
pub(crate) const MAX_TOTAL_CONTENT_CHARACTERS: usize = 40_000;
const MAX_TITLE_CHARACTERS: usize = 500;
const MAX_URL_CHARACTERS: usize = 2_048;
const MAX_FIELD_CHARACTERS: usize = 500;

/// A search service.
#[async_trait]
pub(crate) trait Search: Send + Sync {
    /// At most `count` results for `query`, each with what the service
    /// excerpts of it.
    async fn search(&self, query: &str, count: usize) -> Result<Vec<SearchResult>, String>;

    /// The host queries go to, when no key of the person's names the
    /// service: a person lets the session reach it first.
    fn asks_to_reach(&self) -> Option<&str> {
        None
    }
}

/// A client of a search service: HTTPS alone, no proxy, no redirect.
fn client() -> reqwest::ClientBuilder {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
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
        let client = client().build().ok()?;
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
    contents: ExaContents,
}

/// Exa's own excerpts, as long as it makes them.
#[derive(Serialize)]
struct ExaContents {
    highlights: bool,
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
    async fn search(&self, query: &str, count: usize) -> Result<Vec<SearchResult>, String> {
        let body = ExaRequest {
            query,
            num_results: count,
            contents: ExaContents { highlights: true },
        };
        let body = serde_json::to_vec(&body).map_err(|why| why.to_string())?;
        let mut key = HeaderValue::from_str(&self.key)
            .map_err(|_| "Exa's key is not a valid HTTP header value".to_string())?;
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
        Ok((response.results.into_iter().take(count))
            .filter_map(|result| {
                let content = match result.highlights.is_empty() {
                    true => result.text.unwrap_or_default(),
                    false => result.highlights.join("\n\n"),
                };
                found(
                    self.redact(&result.title.unwrap_or_default()),
                    self.redact(&result.url),
                    self.redact(&content),
                    result.published_date.map(|value| self.redact(&value)),
                    result.author.map(|value| self.redact(&value)),
                )
            })
            .collect())
    }
}

/// Exa's public MCP server, asked with no key: its search tool called
/// alone, without a session. It answers only over IPv4 reached directly.
pub(crate) struct ExaPublic {
    client: Client,
}

impl ExaPublic {
    pub(crate) fn new() -> Option<Self> {
        let client = (client().local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)))
            .build()
            .ok()?;
        Some(Self { client })
    }
}

/// The MCP call of Exa's search tool for `query`.
fn public_request(query: &str, count: usize) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "web_search_exa",
            "arguments": { "query": query, "numResults": count },
        },
    })
}

#[async_trait]
impl Search for ExaPublic {
    async fn search(&self, query: &str, count: usize) -> Result<Vec<SearchResult>, String> {
        let body =
            serde_json::to_vec(&public_request(query, count)).map_err(|why| why.to_string())?;
        let mut response = (self.client.post(EXA_PUBLIC_ENDPOINT))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body)
            .send()
            .await
            .map_err(|why| format!("Exa's public search request failed: {why}"))?;
        let status = response.status();
        let retry = (response.headers().get(RETRY_AFTER))
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = read_capped(&mut response, MAX_RESPONSE_BYTES, "Exa").await?;
        let results = public_answer(status, retry.as_deref(), &bytes)?;
        Ok(results.into_iter().take(count).collect())
    }

    fn asks_to_reach(&self) -> Option<&str> {
        Some(EXA_PUBLIC_HOST)
    }
}

/// What lifts the public server's limits, told with each of its failures.
const KEY_HINT: &str = "Searching without a key is limited by Exa; with a key of Exa's \
                        stored by `rad-agent configure` it is not.";

/// The results an answer of Exa's public server gives, or why there are
/// none.
fn public_answer(
    status: StatusCode,
    retry: Option<&str>,
    bytes: &[u8],
) -> Result<Vec<SearchResult>, String> {
    if status == StatusCode::TOO_MANY_REQUESTS {
        let wait = retry.map_or_else(String::new, |retry| format!(" (retry after {retry})"));
        return Err(format!(
            "Exa's public search refused the query: its free limit is reached{wait}. {KEY_HINT}"
        ));
    }
    let text = String::from_utf8_lossy(bytes);
    if !status.is_success() {
        return Err(format!(
            "Exa's public search returned HTTP {status}: {}. {KEY_HINT}",
            cut(text.trim(), 2_000).0
        ));
    }
    // One JSON object, or the events of a stream with it as their data.
    let message: Value = serde_json::from_str(text.trim())
        .ok()
        .or_else(|| {
            (text.lines())
                .filter_map(|line| line.strip_prefix("data:"))
                .find_map(|data| serde_json::from_str(data.trim()).ok())
        })
        .ok_or_else(|| "Exa's public search returned no JSON-RPC message".to_string())?;
    if let Some(failure) = message.get("error") {
        let said = failure["message"].as_str().unwrap_or("an error");
        return Err(format!(
            "Exa's public search failed: {}. {KEY_HINT}",
            cut(said, 2_000).0
        ));
    }
    let result = &message["result"];
    let said: String = (result["content"].as_array().into_iter().flatten())
        .filter_map(|content| content["text"].as_str())
        .collect::<Vec<_>>()
        .join(RULE);
    if result["isError"] == json!(true) {
        return Err(format!(
            "Exa's public search failed: {}. {KEY_HINT}",
            cut(said.trim(), 2_000).0
        ));
    }
    Ok(blocks(&said))
}

/// The rule between results in what Exa's search tool writes.
const RULE: &str = "\n\n---\n\n";
/// The fields of a result, each on a line of its own.
const FIELDS: [&str; 4] = ["Title:", "URL:", "Published:", "Author:"];

/// The results Exa's search tool writes as text: blocks apart by a rule,
/// each `Title:`, `URL:`, `Published:` and `Author:` on lines of their own,
/// then `Highlights:` (or `Text:`) and the excerpts to the block's end. A
/// rule in the excerpts, not followed by a result's first field, is theirs.
fn blocks(said: &str) -> Vec<SearchResult> {
    let mut parts: Vec<String> = Vec::new();
    for part in said.split(RULE) {
        let starts = FIELDS[..2]
            .iter()
            .any(|name| part.trim_start().starts_with(name));
        match parts.last_mut() {
            Some(last) if !starts => {
                last.push_str(RULE);
                last.push_str(part);
            }
            _ => parts.push(part.to_string()),
        }
    }
    (parts.iter()).filter_map(|part| block(part)).collect()
}

/// One result Exa's search tool writes.
fn block(part: &str) -> Option<SearchResult> {
    let mut fields: [Option<String>; 4] = Default::default();
    let mut lines = part.trim().lines();
    let mut content = Vec::new();
    for line in lines.by_ref() {
        if let Some((at, value)) = (FIELDS.iter().enumerate())
            .find_map(|(at, name)| Some((at, line.strip_prefix(name)?.trim())))
        {
            fields[at] = (!value.is_empty() && value != "N/A").then(|| value.to_string());
        } else if let Some(rest) =
            (line.strip_prefix("Highlights:")).or_else(|| line.strip_prefix("Text:"))
        {
            content.push(rest.trim_start());
            break;
        }
    }
    content.extend(lines);
    let [title, url, published, author] = fields;
    found(
        title.unwrap_or_default(),
        url?,
        content.join("\n").trim().to_string(),
        published,
        author,
    )
}

/// A result, its fields within their sizes; `None` when its URL is not an
/// http(s) one of a sensible length.
fn found(
    title: String,
    url: String,
    content: String,
    published_date: Option<String>,
    author: Option<String>,
) -> Option<SearchResult> {
    let url = public_url(url)?;
    let field = |value: Option<String>| value.map(|value| cut(&value, MAX_FIELD_CHARACTERS).0);
    Some(SearchResult {
        title: cut(&title, MAX_TITLE_CHARACTERS).0,
        url,
        content,
        published_date: field(published_date),
        author: field(author),
    })
}

/// `url`, when it is an http(s) URL of a sensible length.
fn public_url(url: String) -> Option<String> {
    if url.chars().count() > MAX_URL_CHARACTERS {
        return None;
    }
    let parsed = Url::parse(&url).ok()?;
    matches!(parsed.scheme(), "http" | "https").then_some(url)
}

/// `results` with their excerpts cut to `budget` characters in all, those
/// past it kept by title and URL; whether any was cut.
fn within(results: Vec<SearchResult>, budget: usize) -> (Vec<SearchResult>, bool) {
    let mut left = budget;
    let mut truncated = false;
    let results = (results.into_iter())
        .map(|mut result| {
            let (content, was_cut) = cut(&result.content, left);
            truncated |= was_cut;
            left -= content.chars().count();
            result.content = content;
            result
        })
        .collect();
    (results, truncated)
}

/// Searches for `input` with `service`.
pub(crate) async fn search(service: &dyn Search, input: &Input) -> Response {
    match (service.search(&input.query, input.count())).await {
        Ok(results) => {
            let (results, truncated) = within(results, MAX_TOTAL_CONTENT_CHARACTERS);
            Response::succeeded(WebSearch {
                query: input.query.clone(),
                results,
                truncated,
            })
        }
        Err(why) => error(why),
    }
}

#[cfg(test)]
mod tests;
