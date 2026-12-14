//! Requests to the network, over WASI's `wasi:http` (0.3): the shell sends
//! each one, once its person has permitted the host it goes to
//! (`docs/extension-boundary-design.md`). Only https is sent, and a
//! redirect is not followed by the shell: [`get`] follows one itself, so
//! the host it goes to is asked for too.

use wit_bindgen::{StreamReader, StreamResult};

use super::http_bindings::wit_future;

pub use super::http_bindings::wasi::http::{client, types};

use types::{ErrorCode, Fields, Request, Response, Scheme, Trailers};

/// How many redirects one [`get`] follows.
pub const MOST_REDIRECTS: usize = 10;

/// What `url` names, fetched with a GET: its body, as it comes. Each
/// redirect is followed, at most [`MOST_REDIRECTS`]; an answer that is
/// not a success is an error. The stream ends where the body does, or
/// where the connection does before it.
pub async fn get(url: &str) -> Result<StreamReader<u8>, String> {
    let mut url = url::Url::parse(url).map_err(|error| format!("{url}: {error}"))?;
    for _ in 0..=MOST_REDIRECTS {
        let response = send(&url).await?;
        let status = response.get_status_code();
        if (300..400).contains(&status) {
            let location = (response.get_headers().get("location"))
                .into_iter()
                .next()
                .and_then(|location| String::from_utf8(location).ok())
                .ok_or_else(|| format!("{url}: {status} names nowhere"))?;
            url = url
                .join(&location)
                .map_err(|error| format!("{location}: {error}"))?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("{url}: {status}"));
        }
        let (_, done) = wit_future::new::<Result<(), ErrorCode>>(|| Ok(()));
        let (body, _trailers) = Response::consume_body(response, done);
        return Ok(body);
    }
    Err(format!("{url}: too many redirects"))
}

/// Reads all of `body`.
pub async fn read_all(mut body: StreamReader<u8>) -> Vec<u8> {
    let mut read = Vec::new();
    loop {
        let (result, piece) = body.read(Vec::with_capacity(64 * 1024)).await;
        read.extend(piece);
        if !matches!(result, StreamResult::Complete(_)) {
            return read;
        }
    }
}

/// A GET of `url`, sent: the answer, whatever its status.
async fn send(url: &url::Url) -> Result<Response, String> {
    let said = |what: &str| format!("{url}: {what}");
    if url.scheme() != "https" {
        return Err(said("only https is fetched"));
    }
    let authority = match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        (None, _) => return Err(said("no host")),
    };
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_string(),
    };
    let (_, trailers) = wit_future::new::<Result<Option<Trailers>, ErrorCode>>(|| Ok(None));
    let (request, _sent) = Request::new(Fields::new(), None, trailers, None);
    (request.set_scheme(Some(&Scheme::Https))).map_err(|()| said("not a scheme"))?;
    (request.set_authority(Some(&authority))).map_err(|()| said("not an authority"))?;
    (request.set_path_with_query(Some(&path))).map_err(|()| said("not a path"))?;
    client::send(request)
        .await
        .map_err(|error| said(&format!("{error:?}")))
}
