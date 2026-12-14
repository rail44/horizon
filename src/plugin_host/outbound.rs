//! A plugin's requests to the network (`wasi:http`), as the store's hooks
//! into `wasmtime-wasi-http` see each before it is sent
//! (`docs/extension-boundary-design.md`): only https, and only to a host
//! the plugin's manifest names and its person permits, asked as
//! `process.start`'s program is. What sends it is `crate::outbound`'s.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use wasmtime_wasi_http::{Error, RequestOptions, WasiBody, WasiHttpHooks};

use super::hosts::{answered, asking};
use super::{Left, Reaching, leave};

/// What permits and sends a plugin's requests.
pub(super) struct Outbound {
    /// What the plugin may reach; none where nobody is there to ask.
    reaching: Option<Reaching>,
    /// Where what is to be asked of its person is left, as the store's
    /// own asks are.
    left: Arc<Mutex<Left>>,
    /// Wakes the thread that asks, where the plugin is an extension's
    /// second instance.
    background: Option<Waker>,
}

impl Outbound {
    pub(super) fn new(
        reaching: Option<Reaching>,
        left: Arc<Mutex<Left>>,
        background: Option<Waker>,
    ) -> Self {
        Self {
            reaching,
            left,
            background,
        }
    }
}

/// What `send_request` gives: the answer, and what tells of the
/// connection's end.
type Answered = Box<
    dyn Future<
            Output = wasmtime_wasi_http::Result<(
                http::Response<WasiBody>,
                Box<dyn Future<Output = Result<(), Error>> + Send>,
            )>,
        > + Send,
>;

impl WasiHttpHooks for Outbound {
    fn is_supported_scheme(&mut self, scheme: &http::uri::Scheme) -> bool {
        *scheme == http::uri::Scheme::HTTPS
    }

    fn send_request(
        &mut self,
        request: http::Request<WasiBody>,
        options: Option<RequestOptions>,
        _answered: Box<dyn Future<Output = Result<(), Error>> + Send>,
    ) -> Answered {
        let sender = (self.reaching.as_ref()).map(|reaching| reaching.sender.clone());
        let asked = crate::permits::Reach::fetch(&request.uri().to_string()).and_then(|reach| {
            asking(self.reaching.as_ref(), reach, |asked| {
                leave(&self.left, self.background.as_ref(), asked)
            })
        });
        Box::new(async move {
            // (WASI's error for it says no why: the manifest does not
            // name the host, or its person refused it.)
            let refused = |_: String| Error::HttpRequestDenied;
            answered(asked.map_err(refused)?).await.map_err(refused)?;
            let sender = sender.ok_or(Error::HttpRequestDenied)?;
            let response = sender(request, options).await?;
            // (The sender drives the connection itself: nothing is left
            // for the plugin's store to drive.)
            let connection: Box<dyn Future<Output = Result<(), Error>> + Send> =
                Box::new(async { Ok(()) });
            Ok((response, connection))
        })
    }
}
