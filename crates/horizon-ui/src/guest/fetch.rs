//! What a URL names, fetched over `wasi:http`: a GET, its redirects
//! followed here, each request's host permitted by the extension's person
//! as the shell makes it.

use wit_bindgen::rt::async_support::StreamReader;

use super::standard_bindings::wasi::http::client;
use super::standard_bindings::wasi::http::types::{Fields, Request, Response, Scheme};
use super::standard_bindings::wit_future;
use crate::url_parts::Parts;

/// How many redirects one fetch follows.
const MOST_REDIRECTS: usize = 10;

/// The body of what `url` names, as it comes, or why there is none: a
/// host refused, or an answer that is not a success. The stream ends
/// where the body does, or where the connection does before it.
pub async fn get(url: &str) -> Result<StreamReader<u8>, String> {
    let mut url = url.to_string();
    for _ in 0..=MOST_REDIRECTS {
        let parts = Parts::of(&url)?;
        let (trailers, no_trailers) = wit_future::new(|| Ok(None));
        drop(trailers);
        let (request, _sent) = Request::new(Fields::new(), None, no_trailers, None);
        let scheme = match parts.scheme.as_str() {
            "https" => Scheme::Https,
            "http" => Scheme::Http,
            other => Scheme::Other(other.to_string()),
        };
        let set = [
            request.set_scheme(Some(&scheme)),
            request.set_authority(Some(&parts.authority)),
            request.set_path_with_query(Some(&parts.path)),
        ];
        if set.iter().any(Result::is_err) {
            return Err(format!("{url}: not a URL a request is sent to"));
        }
        let response =
            (client::send(request).await).map_err(|error| format!("{url}: {error:?}"))?;
        let status = response.get_status_code();
        if (300..400).contains(&status) {
            let location = response.get_headers().get("location");
            let Some(location) = location.first() else {
                return Err(format!("{url}: {status} names nowhere"));
            };
            let location = String::from_utf8_lossy(location);
            url = parts.joined(&location)?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("{url}: {status}"));
        }
        let (done, read) = wit_future::new(|| Ok(()));
        drop(done);
        let (body, _trailers) = Response::consume_body(response, read);
        return Ok(body);
    }
    Err(format!("{url}: too many redirects"))
}
