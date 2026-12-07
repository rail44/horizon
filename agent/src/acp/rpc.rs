//! What the agent says to the client over ACP's connection, and the errors
//! it answers requests with.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use agent_client_protocol::v2::{ConnectionTo, Responder, SentRequest, schema as v2};
use agent_client_protocol::{Client, Error, JsonRpcRequest, JsonRpcResponse};

/// A JSON-RPC error, with the message the client is told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RpcError {
    pub(crate) code: i32,
    pub(crate) message: String,
    /// What the code has the error carry beside its message.
    pub(crate) data: Option<serde_json::Value>,
}

impl RpcError {
    pub(crate) fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: message.into(),
            data: None,
        }
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self {
            code: -32603,
            message: message.into(),
            data: None,
        }
    }

    /// The request was dropped before what it asks for was done.
    pub(crate) fn cancelled() -> Self {
        Self {
            code: -32800,
            message: "Request cancelled".to_string(),
            data: None,
        }
    }

    /// A request names session `id`, which is not one the client has
    /// started or resumed here, or is not recorded.
    pub(crate) fn no_session(id: &str) -> Self {
        Self {
            code: -32002,
            message: "Resource not found".to_string(),
            data: Some(serde_json::json!({ "sessionId": id })),
        }
    }
}

impl From<RpcError> for Error {
    fn from(error: RpcError) -> Self {
        let sent = Error::new(error.code, error.message);
        match error.data {
            Some(data) => sent.data(data),
            None => sent,
        }
    }
}

/// What answers a request of the client's.
pub(crate) trait Answers<Request: JsonRpcRequest> {
    fn answer(&self, request: Request) -> Result<Request::Response, RpcError>;
}

/// What takes a request of the client's and answers it later, through
/// `responder`.
pub(crate) trait AnswersLater<Request: JsonRpcRequest> {
    fn answer_later(&self, request: Request, responder: Responder<Request::Response>);
}

/// Answers the request `responder` stands for with `result`.
pub(crate) fn answer<T: JsonRpcResponse>(
    responder: Responder<T>,
    result: Result<T, RpcError>,
) -> Result<(), Error> {
    match result {
        Ok(response) => responder.respond(response),
        Err(error) => responder.respond_with_error(error.into()),
    }
}

/// Whether `error` ended a request to the client because the client went,
/// and not because it answered so.
pub(crate) fn client_gone(error: &Error) -> bool {
    agent_client_protocol::is_incoming_transport_closed(error)
        || agent_client_protocol::is_connection_terminated(error)
}

/// Where messages to the client go: the connection, from the first message
/// the client sends on it.
#[derive(Clone, Default)]
pub(crate) struct Out {
    connection: Arc<OnceLock<ConnectionTo<Client>>>,
    /// The updates kept back for the sessions whose history is being told
    /// again, by session: told once it is.
    kept: Arc<Mutex<HashMap<String, Vec<v2::SessionUpdate>>>>,
}

impl Out {
    /// Takes `connection` as the one the client is on.
    pub(crate) fn bind(&self, connection: &ConnectionTo<Client>) {
        let _ = self.connection.set(connection.clone());
    }

    /// Tells session `id`'s client `update`: after its history, while that
    /// is being told again.
    pub(crate) fn update(&self, id: &str, update: v2::SessionUpdate) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.get_mut(id) {
            Some(kept) => kept.push(update),
            None => self.send(id, update),
        }
    }

    /// Tells session `id`'s client its history again, `replay` and then
    /// that it is whole, with nothing else told of the session between.
    pub(crate) fn replay(&self, id: &str, replay: impl IntoIterator<Item = v2::SessionUpdate>) {
        (self.kept.lock().unwrap_or_else(PoisonError::into_inner))
            .insert(id.to_string(), Vec::new());
        for update in replay {
            self.send(id, update);
        }
        // (Held while what was kept is told, so that an update told
        // meanwhile comes after it.)
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        for update in kept.remove(id).unwrap_or_default() {
            self.send(id, update);
        }
    }

    fn send(&self, id: &str, update: v2::SessionUpdate) {
        if let Some(connection) = self.connection.get() {
            let _ = connection.send_notification(v2::UpdateSessionNotification::new(
                v2::SessionId::new(id),
                update,
            ));
        }
    }

    /// Sends a request to the client; `None` before a client is there.
    /// Dropped before its answer came, the request is withdrawn from the
    /// client (`$/cancel_request`).
    pub(crate) fn request<Req: JsonRpcRequest>(
        &self,
        request: Req,
    ) -> Option<SentRequest<Req::Response>> {
        Some(self.connection.get()?.send_request(request))
    }
}
