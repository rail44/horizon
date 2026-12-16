//! Requests over `wasi:http`: one sent, and what a URL names fetched with
//! a GET, its redirects followed here. Each request's host is permitted by
//! the extension's person as the shell makes it.

use wit_bindgen::rt::async_support::{StreamReader, StreamResult};

use super::standard_bindings::wasi::http::client;
use super::standard_bindings::wasi::http::types::{Fields, Method, Request, Response, Scheme};
use super::standard_bindings::{wit_future, wit_stream};
use crate::url_parts::Parts;

/// How many redirects one fetch follows.
const MOST_REDIRECTS: usize = 10;

/// An answer to a request.
pub struct Answer {
    pub status: u16,
    /// Its headers, in the order they came.
    pub headers: Vec<(String, Vec<u8>)>,
    /// Its body, as it comes: it ends where the body does, or where the
    /// connection does before it.
    pub body: StreamReader<u8>,
}

/// The body of what `url` names, as it comes, or why there is none: a
/// host refused, or an answer that is not a success. The stream ends
/// where the body does, or where the connection does before it.
pub async fn get(url: &str) -> Result<StreamReader<u8>, String> {
    let mut url = url.to_string();
    for _ in 0..=MOST_REDIRECTS {
        let parts = Parts::of(&url)?;
        let answer = sent(&url, &parts, Method::Get, &[], Vec::new()).await?;
        let status = answer.status;
        if (300..400).contains(&status) {
            let location = (answer.headers.iter())
                .find(|(name, _)| name.eq_ignore_ascii_case("location"))
                .map(|(_, value)| String::from_utf8_lossy(value));
            let Some(location) = location else {
                return Err(format!("{url}: {status} names nowhere"));
            };
            url = parts.joined(&location)?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("{url}: {status}"));
        }
        return Ok(answer.body);
    }
    Err(format!("{url}: too many redirects"))
}

/// A request of `method` to `url`, with `headers` and `body`, sent: the
/// answer, whatever its status. A redirect is answered, not followed.
pub async fn send(
    method: &str,
    url: &str,
    headers: &[(String, Vec<u8>)],
    body: Vec<u8>,
) -> Result<Answer, String> {
    sent(url, &Parts::of(url)?, method_of(method), headers, body).await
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

async fn sent(
    url: &str,
    parts: &Parts,
    method: Method,
    headers: &[(String, Vec<u8>)],
    body: Vec<u8>,
) -> Result<Answer, String> {
    let headers = Fields::from_list(headers).map_err(|error| format!("{url}: {error:?}"))?;
    let contents = (!body.is_empty()).then(|| {
        let (mut writer, reader) = wit_stream::new::<u8>();
        super::spawn_unowned(async move {
            writer.write_all(body).await;
        });
        reader
    });
    let (trailers, no_trailers) = wit_future::new(|| Ok(None));
    drop(trailers);
    let (request, _sent) = Request::new(headers, contents, no_trailers, None);
    let scheme = match parts.scheme.as_str() {
        "https" => Scheme::Https,
        "http" => Scheme::Http,
        other => Scheme::Other(other.to_string()),
    };
    let set = [
        request.set_method(&method),
        request.set_scheme(Some(&scheme)),
        request.set_authority(Some(&parts.authority)),
        request.set_path_with_query(Some(&parts.path)),
    ];
    if set.iter().any(Result::is_err) {
        return Err(format!("{url}: not a URL a request is sent to"));
    }
    let response = (client::send(request).await).map_err(|error| format!("{url}: {error:?}"))?;
    let status = response.get_status_code();
    let headers = response.get_headers().copy_all();
    let (done, read) = wit_future::new(|| Ok(()));
    drop(done);
    let (body, _trailers) = Response::consume_body(response, read);
    Ok(Answer {
        status,
        headers,
        body,
    })
}

/// `method` as WASI names it.
fn method_of(method: &str) -> Method {
    match method.to_ascii_uppercase().as_str() {
        "GET" => Method::Get,
        "HEAD" => Method::Head,
        "POST" => Method::Post,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        "CONNECT" => Method::Connect,
        "OPTIONS" => Method::Options,
        "TRACE" => Method::Trace,
        "PATCH" => Method::Patch,
        _ => Method::Other(method.to_string()),
    }
}
