//! The requests an extension sends (`wasi:http/client`), made for it.
//! Redirects are not followed here: the extension is answered with one,
//! and sends a request where it goes, whose host the plugin host asks for
//! in turn (`crate::permits`). The body is handed over as it comes.

use std::io::Read;
use std::sync::Arc;

/// A request as the extension sent it: its whole body read.
pub type Request = http::Request<Vec<u8>>;

/// An answer's body, as it comes: bytes, then none where the body ends.
pub type Body = tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>;

/// What a request was answered with: the body as it comes, which ends
/// where the body does, or where the connection does before it.
pub type Answer = http::Response<Body>;

/// Makes one request; blocks until it is answered.
pub type Fetcher = Arc<dyn Fn(Request) -> Result<Answer, String> + Send + Sync>;

/// Requests over the network.
pub fn fetcher() -> Fetcher {
    let agent: ureq::Agent = (ureq::Agent::config_builder())
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("horizon")
        .build()
        .into();
    Arc::new(move |request| {
        let url = request.uri().to_string();
        let (parts, body) = request.into_parts();
        // (A request with no body sends none, which a GET must not.)
        let answered = match body.is_empty() {
            true => agent.run(http::Request::from_parts(parts, ())),
            false => agent.run(http::Request::from_parts(parts, body)),
        };
        let response = answered.map_err(|error| format!("{url}: {error}"))?;
        let (parts, body) = response.into_parts();
        let mut reader = body.into_reader();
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
        Ok(http::Response::from_parts(parts, body))
    })
}
