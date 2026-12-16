//! `wasi:http/client` for a plugin: each request's host permitted as a
//! fetch is (`crate::permits`), then made by the shell's fetcher
//! (`crate::fetch`). A redirect is answered as it came: the plugin sends a
//! request where it goes, and that host is asked for in turn.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use bytes::Bytes;
use http_body_util::BodyExt;
use wasmtime_wasi_http::{Error, RequestOptions, WasiBody, WasiHttpCtxView, WasiHttpHooks};

use super::{Asked, Left, Reaching, State};

/// What a plugin's requests are permitted by and made with.
pub(super) struct Requests {
    /// None where whoever shows it has nobody to ask: it is refused all.
    reaching: Option<Reaching>,
    /// Where a question for its person is left.
    left: Arc<Mutex<Left>>,
    /// Wakes the thread a second instance runs on, to ask what is left.
    background: Option<Waker>,
}

impl Requests {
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

impl wasmtime_wasi_http::WasiHttpView for State {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView {
            ctx: &mut self.http,
            table: &mut self.table,
            hooks: &mut self.requests,
        }
    }
}

type Sent = wasmtime_wasi_http::Result<(
    http::Response<WasiBody>,
    Box<dyn Future<Output = wasmtime_wasi_http::Result<()>> + Send>,
)>;

impl WasiHttpHooks for Requests {
    fn send_request(
        &mut self,
        request: http::Request<WasiBody>,
        _options: Option<RequestOptions>,
        _fut: Box<dyn Future<Output = wasmtime_wasi_http::Result<()>> + Send>,
    ) -> Box<dyn Future<Output = Sent> + Send> {
        let permitted = self.permitted(&request.uri().to_string());
        let fetcher = (self.reaching.as_ref()).map(|reaching| reaching.fetcher.clone());
        Box::new(async move {
            permitted.await?;
            let fetcher = fetcher.ok_or(Error::HttpRequestDenied)?;
            let (parts, body) = request.into_parts();
            let body = sent(body).await?;
            let request = http::Request::from_parts(parts, body);
            let (answer, answered) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || _ = answer.send(fetcher(request)));
            let answer = (answered.await)
                .unwrap_or_else(|_| Err("no answer".to_string()))
                .map_err(|why| Error::InternalError(Some(why)))?;
            let (parts, output) = answer.into_parts();
            let frames = futures::stream::unfold(output, |mut output| async move {
                let piece = output.recv().await?;
                Some((Ok(http_body::Frame::data(Bytes::from(piece))), output))
            });
            let body = http_body_util::StreamBody::new(frames).boxed_unsync();
            let done = Box::new(async { Ok(()) });
            Ok((http::Response::from_parts(parts, body), done as _))
        })
    }
}

/// The most bytes of a request's body the shell holds to send.
const MOST_SENT: usize = 16 << 20;

/// What a request's body holds, read whole before it is sent: refused
/// where it goes on past [`MOST_SENT`].
async fn sent(mut body: WasiBody) -> wasmtime_wasi_http::Result<Vec<u8>> {
    let mut sent = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame?.into_data() {
            sent.extend_from_slice(&data);
            if sent.len() > MOST_SENT {
                return Err(Error::HttpRequestBodySize(Some(sent.len() as u64)));
            }
        }
    }
    Ok(sent)
}

impl Requests {
    /// Whether a request to `url` may be made: at once where the plugin's
    /// manifest does not name its host or its person has permitted it,
    /// else once they have answered.
    fn permitted(
        &self,
        url: &str,
    ) -> impl Future<Output = wasmtime_wasi_http::Result<()>> + Send + use<> {
        use crate::permits::{Reach, Standing};
        let asked = (|| {
            let reaching = self.reaching.as_ref().ok_or(Error::HttpRequestDenied)?;
            // (The plugin is told only that it is refused; why is said
            // here.)
            let refused = |why: String| {
                eprintln!("horizon: {}: {why}", reaching.extension);
                Error::HttpRequestDenied
            };
            let reach = Reach::fetch(url).map_err(refused)?;
            let standing =
                (reaching.permits).standing(&reaching.extension, &reaching.declared, &reach);
            match standing {
                Standing::Permitted => Ok(None),
                Standing::Unsaid(why) => Err(refused(why)),
                Standing::Unasked => {
                    let (answer, answered) = tokio::sync::oneshot::channel();
                    (self.left.lock().unwrap().asked).push(Asked::Permit(reach, answer));
                    // (No poll on the thread that does it is under way to
                    // end.)
                    if let Some(wake) = &self.background {
                        wake.wake_by_ref();
                    }
                    Ok(Some(answered))
                }
            }
        })();
        async move {
            match asked? {
                None => Ok(()),
                // (Whoever shows the plugin asks its person once the poll
                // this was asked in is over.)
                Some(answered) => match answered.await {
                    Ok(Ok(())) => Ok(()),
                    _ => Err(Error::HttpRequestDenied),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use http_body_util::{BodyExt, Full};

    use super::*;

    fn body(size: usize) -> WasiBody {
        (Full::new(Bytes::from(vec![b'x'; size])))
            .map_err(|never| match never {})
            .boxed_unsync()
    }

    /// A request's body is held to be sent up to its limit, and refused
    /// past it.
    #[test]
    fn a_body_past_the_limit_is_refused() {
        let held = futures::executor::block_on(sent(body(MOST_SENT))).unwrap();
        assert_eq!(held.len(), MOST_SENT);
        let refused = futures::executor::block_on(sent(body(MOST_SENT + 1)));
        assert!(matches!(
            refused,
            Err(Error::HttpRequestBodySize(Some(size))) if size == (MOST_SENT + 1) as u64
        ));
    }
}
