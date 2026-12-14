//! What sends an extension's requests (`wasi:http`), once the plugin host
//! has had the host each goes to permitted (`crate::plugin_host`'s
//! `outbound`): the network, or a test's answers in its place.
//!
//! The network's requests are sent on a tokio runtime of their own: the
//! shell polls a plugin without one, and `wasmtime-wasi-http`'s sending
//! needs one for its connections and its timeouts. A redirect is not
//! followed: the extension sends the next request itself, which is
//! permitted as the first was.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};

use http_body_util::BodyExt;
use wasmtime_wasi_http::{Error, RequestOptions, WasiBody};

/// A request being sent: its answer, its body to come as it does.
pub type Sending = Pin<Box<dyn Future<Output = Result<http::Response<WasiBody>, Error>> + Send>>;

/// Sends a request.
pub type Sender =
    Arc<dyn Fn(http::Request<WasiBody>, Option<RequestOptions>) -> Sending + Send + Sync>;

/// The runtime the network's requests are sent on.
static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("horizon-outbound")
        .enable_all()
        .build()
        .expect("a runtime for extensions' requests")
});

/// Requests over the network.
pub fn network() -> Sender {
    Arc::new(|mut request, options| {
        if !request.headers().contains_key(http::header::USER_AGENT) {
            (request.headers_mut()).insert(
                http::header::USER_AGENT,
                http::HeaderValue::from_static("horizon"),
            );
        }
        let sent = RUNTIME.spawn(async move {
            let (response, connection) =
                wasmtime_wasi_http::default_send_request(request, options).await?;
            // (The connection is driven here until it ends; how it ended
            // reaches the extension as its body does.)
            tokio::spawn(connection);
            Ok(response.map(BodyExt::boxed_unsync))
        });
        Box::pin(async move {
            (sent.await).unwrap_or_else(|error| Err(Error::InternalError(Some(error.to_string()))))
        })
    })
}

/// An answer of `status` with `headers` and `body`, as a test's sender
/// gives it.
pub fn answer(status: u16, headers: &[(&str, &str)], body: Vec<u8>) -> http::Response<WasiBody> {
    let mut answer = http::Response::builder().status(status);
    for (name, value) in headers {
        answer = answer.header(*name, *value);
    }
    let body = http_body_util::Full::new(bytes::Bytes::from(body))
        .map_err(|never| match never {})
        .boxed_unsync();
    answer.body(body).expect("a test's answer")
}
