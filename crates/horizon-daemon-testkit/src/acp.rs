//! An ACP v2 client for a `rad-agent` child's stdio.

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::ConnectionTo as V2ConnectionTo;
use agent_client_protocol::v2::schema as v2;
use agent_client_protocol::{Agent, ByteStreams, Client, Error, JsonRpcRequest};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

/// A live connection. Dropping it closes the socket, so a daemon's
/// one-at-a-time accept loop can serve the next connection.
pub struct AcpClient {
    pub cx: V2ConnectionTo<Agent>,
    task: JoinHandle<()>,
}

impl Drop for AcpClient {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The `initialize` request a Horizon shell sends.
pub fn initialize_request(client_name: &str) -> v2::InitializeRequest {
    v2::InitializeRequest::new(
        ProtocolVersion::V2,
        v2::Implementation::new(client_name, "0.0.0"),
    )
}

/// An ACP client reading `read` and writing `write`: a child agent's
/// standard output and input.
pub async fn connect_acp<R, W>(read: R, write: W) -> AcpClient
where
    R: AsyncRead + Send + 'static,
    W: AsyncWrite + Send + 'static,
{
    let (cx_tx, cx_rx) = oneshot::channel();

    let builder = Client.v2().name("horizon-daemon-testkit");
    let transport = ByteStreams::new(write.compat_write(), read.compat());
    let task = tokio::spawn(async move {
        let _ = builder
            .connect_with(transport, async move |cx: V2ConnectionTo<Agent>| {
                let _ = cx_tx.send(cx.clone());
                cx.incoming_closed().await;
                Ok(())
            })
            .await;
    });
    let cx = cx_rx
        .await
        .expect("the ACP connection should start its foreground task");
    AcpClient { cx, task }
}

impl AcpClient {
    pub async fn request<R: JsonRpcRequest>(&self, request: R) -> Result<R::Response, Error> {
        self.cx.send_request(request).block_task().await
    }

    pub async fn initialize(&self, client_name: &str) -> Result<v2::InitializeResponse, Error> {
        self.request(initialize_request(client_name)).await
    }
}

/// Connects, initializes at this build's extension version, and panics if
/// the daemon refuses.
/// [`connect_acp`], then `initialize` at this build's extension version.
pub async fn connect_initialized<R, W>(read: R, write: W, client_name: &str) -> AcpClient
where
    R: AsyncRead + Send + 'static,
    W: AsyncWrite + Send + 'static,
{
    let client = connect_acp(read, write).await;
    client
        .initialize(client_name)
        .await
        .expect("initialize should succeed");
    client
}
