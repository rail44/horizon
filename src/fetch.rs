//! What a URL names, fetched for an extension (`horizon:ui/network`):
//! an https GET whose redirects are not followed here, so the plugin host
//! asks for each host a redirect goes to (`crate::permits`), and whose
//! body is handed over as it comes.

use std::io::Read;
use std::sync::Arc;

use crate::agent_program::Output;

/// What a request was answered with.
pub enum Fetched {
    /// The body, as it comes: it ends where the body does, or where the
    /// connection does before it.
    Body(Output),
    /// Elsewhere: the URL the answer names.
    Moved(String),
}

/// Makes one request for what a URL names; blocks until it is answered.
pub type Fetcher = Arc<dyn Fn(&str) -> Result<Fetched, String> + Send + Sync>;

/// How many redirects one fetch follows.
pub const MOST_REDIRECTS: usize = 10;

/// Requests over the network.
pub fn fetcher() -> Fetcher {
    let agent: ureq::Agent = (ureq::Agent::config_builder())
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("horizon")
        .build()
        .into();
    Arc::new(move |url| {
        let response = agent
            .get(url)
            .call()
            .map_err(|error| format!("{url}: {error}"))?;
        let status = response.status();
        if status.is_redirection() {
            let location = (response.headers().get("location"))
                .and_then(|location| location.to_str().ok())
                .ok_or_else(|| format!("{url}: {status} names nowhere"))?;
            return Ok(Fetched::Moved(location.to_string()));
        }
        if !status.is_success() {
            return Err(format!("{url}: {status}"));
        }
        let mut reader = response.into_body().into_reader();
        let (sent, body) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let mut buffer = vec![0; 64 * 1024];
            // (A read that fails ends the body, as its end does.)
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                if sent.send(buffer[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(Fetched::Body(body))
    })
}

/// Where a redirect from `from` to `location` goes: `location` itself
/// where it is a whole URL, else the path it names on `from`'s host.
pub fn moved_to(from: &str, location: &str) -> Result<String, String> {
    let base = url::Url::parse(from).map_err(|error| format!("{from}: {error}"))?;
    let to = base
        .join(location)
        .map_err(|error| format!("{location}: {error}"))?;
    Ok(to.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_goes_where_its_location_says() {
        let from = "https://a.example/one/two?x=1";
        assert_eq!(
            moved_to(from, "https://b.example/x").unwrap(),
            "https://b.example/x"
        );
        assert_eq!(moved_to(from, "/three").unwrap(), "https://a.example/three");
        assert_eq!(
            moved_to(from, "three").unwrap(),
            "https://a.example/one/three"
        );
    }
}
