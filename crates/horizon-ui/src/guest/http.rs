//! Requests to the network, over WASI's `wasi:http` (0.3): the shell sends
//! each one, once its person has permitted the host it goes to
//! (`docs/extension-boundary-design.md`). Only https is sent, and a
//! redirect is not followed by the shell: [`get`] follows one itself, so
//! the host it goes to is asked for too.

use wit_bindgen::{StreamReader, StreamResult};

use super::http_bindings::{wit_future, wit_stream};

pub use super::http_bindings::wasi::http::{client, types};

use types::{ErrorCode, Fields, Method, Request, Response, Scheme, Trailers};

/// How many redirects one [`get`] follows.
pub const MOST_REDIRECTS: usize = 10;

/// An answer to a request.
pub struct Answer {
    pub status: u16,
    /// Its headers, in the order they came.
    pub headers: Vec<(String, Vec<u8>)>,
    /// Its body, as it comes: it ends where the body does, or where the
    /// connection does before it.
    pub body: StreamReader<u8>,
}

impl Answer {
    /// The first of its headers named `name`, as text.
    pub fn header(&self, name: &str) -> Option<String> {
        (self.headers.iter())
            .find(|(named, _)| named.eq_ignore_ascii_case(name))
            .and_then(|(_, value)| String::from_utf8(value.clone()).ok())
    }
}

/// What `url` names, fetched with a GET: its body, as it comes. Each
/// redirect is followed, at most [`MOST_REDIRECTS`]; an answer that is
/// not a success is an error.
pub async fn get(url: &str) -> Result<StreamReader<u8>, String> {
    let mut url = url::Url::parse(url).map_err(|error| format!("{url}: {error}"))?;
    for _ in 0..=MOST_REDIRECTS {
        let answer = send("GET", url.as_str(), &[], Vec::new()).await?;
        let status = answer.status;
        if (300..400).contains(&status) {
            let location = (answer.header("location"))
                .ok_or_else(|| format!("{url}: {status} names nowhere"))?;
            url = url
                .join(&location)
                .map_err(|error| format!("{location}: {error}"))?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("{url}: {status}"));
        }
        return Ok(answer.body);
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

/// A request of `method` to `url`, with `headers` and `body`, sent: the
/// answer, whatever its status. A redirect is answered, not followed.
pub async fn send(
    method: &str,
    url: &str,
    headers: &[(String, Vec<u8>)],
    body: Vec<u8>,
) -> Result<Answer, String> {
    let said = |what: &str| format!("{url}: {what}");
    let parsed = url::Url::parse(url).map_err(|error| said(&error.to_string()))?;
    if parsed.scheme() != "https" {
        return Err(said("only https is sent"));
    }
    let authority = match (parsed.host_str(), parsed.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        (None, _) => return Err(said("no host")),
    };
    let path = match parsed.query() {
        Some(query) => format!("{}?{query}", parsed.path()),
        None => parsed.path().to_string(),
    };
    let mut fields = headers.to_vec();
    if !body.is_empty() {
        fields.push(("content-length".to_string(), body.len().to_string().into()));
    }
    let fields = Fields::from_list(&fields).map_err(|error| said(&format!("{error:?}")))?;
    let contents = (!body.is_empty()).then(|| {
        let (mut writer, reader) = wit_stream::new::<u8>();
        super::spawn_unowned(async move {
            writer.write_all(body).await;
        });
        reader
    });
    let (_, trailers) = wit_future::new::<Result<Option<Trailers>, ErrorCode>>(|| Ok(None));
    let (request, _sent) = Request::new(fields, contents, trailers, None);
    (request.set_method(&method_of(method))).map_err(|()| said("not a method"))?;
    (request.set_scheme(Some(&Scheme::Https))).map_err(|()| said("not a scheme"))?;
    (request.set_authority(Some(&authority))).map_err(|()| said("not an authority"))?;
    (request.set_path_with_query(Some(&path))).map_err(|()| said("not a path"))?;
    let response = (client::send(request).await).map_err(|error| said(&format!("{error:?}")))?;
    let status = response.get_status_code();
    let headers = response.get_headers().copy_all();
    let (_, done) = wit_future::new::<Result<(), ErrorCode>>(|| Ok(()));
    let (body, _trailers) = Response::consume_body(response, done);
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
