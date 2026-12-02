//! The web tools (docs/agent-oikit-runtime-design.md, "web の検索と取得"):
//! `web_search` through a search service (Exa, its key `EXA_API_KEY` from
//! the environment), and `web_fetch`, which reads one public page itself:
//! HTML made readable Markdown, text and JSON as they are. A page is reached
//! only on a host the session may reach, never a private address; what it
//! says is told to the model as data, not instructions.

mod fetch;
pub(crate) mod search;
mod ssrf;

use reqwest::Url;

pub(crate) use fetch::fetch;
pub(crate) use search::{Search, search};

/// The host `url` is on, once it is a URL `web_fetch` takes: http(s), no
/// credentials, a standard port, no local or private name.
pub(crate) fn host_of(url: &str) -> Result<String, String> {
    let url = Url::parse(url).map_err(|error| format!("invalid web_fetch URL: {error}"))?;
    ssrf::validate_url(&url)
}

/// At most `limit` characters of `text`, and whether it was cut.
fn cut(text: &str, limit: usize) -> (String, bool) {
    match text.char_indices().nth(limit) {
        Some((at, _)) => (text[..at].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// A response's body, refused past `limit` bytes.
async fn read_capped(
    response: &mut reqwest::Response,
    limit: usize,
    source: &str,
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = (response.chunk().await)
        .map_err(|error| format!("{source} response body failed: {error}"))?
    {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(format!("{source} response exceeded the {limit} byte limit"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
