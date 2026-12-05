//! JSON-RPC 2.0 over the process's standard input and output, one message a
//! line: what ACP is carried on.

use std::collections::HashMap;
use std::future::IntoFuture;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// A message the client sent.
#[derive(Debug, PartialEq)]
pub(crate) enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    /// The answer to a request this agent sent.
    Response {
        id: Value,
        result: Result<Value, RpcError>,
    },
}

/// `line` as a request, a notification or a response; `None` for what
/// does not read.
pub(crate) fn parse(line: &str) -> Option<Incoming> {
    let mut message: Value = serde_json::from_str(line).ok()?;
    let Some(method) = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        let id = message.get_mut("id").map(Value::take)?;
        let result = match message.get_mut("error").map(Value::take) {
            Some(error) => Err(RpcError {
                code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603),
                message: (error.get("message").and_then(Value::as_str))
                    .unwrap_or_default()
                    .to_string(),
            }),
            None => Ok(message
                .get_mut("result")
                .map(Value::take)
                .unwrap_or(Value::Null)),
        };
        return Some(Incoming::Response { id, result });
    };
    let params = message
        .get_mut("params")
        .map(Value::take)
        .unwrap_or(Value::Null);
    Some(match message.get_mut("id").map(Value::take) {
        Some(id) => Incoming::Request { id, method, params },
        None => Incoming::Notification { method, params },
    })
}

/// A JSON-RPC error.
#[derive(Debug, PartialEq)]
pub(crate) struct RpcError {
    pub(crate) code: i64,
    pub(crate) message: String,
}

impl RpcError {
    pub(crate) fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: message.into(),
        }
    }

    pub(crate) fn method_not_found(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("this agent has no method `{method}`"),
        }
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self {
            code: -32603,
            message: message.into(),
        }
    }
}

/// Where the answer to one request the agent sent goes.
type Answer = oneshot::Sender<Result<Value, RpcError>>;

/// A request the agent sent, waiting for its answer: awaiting it gives the
/// answer, and `id` is the id the client knows the request by.
pub(crate) struct Asked {
    /// The id the request was sent with, as the client knows it.
    pub(crate) id: u64,
    answer: oneshot::Receiver<Result<Value, RpcError>>,
}

impl IntoFuture for Asked {
    type Output = Result<Result<Value, RpcError>, oneshot::error::RecvError>;
    type IntoFuture = oneshot::Receiver<Result<Value, RpcError>>;

    fn into_future(self) -> Self::IntoFuture {
        self.answer
    }
}

/// Where messages to the client go: one writer puts them out in the order
/// they are sent.
#[derive(Clone)]
pub(crate) struct Out {
    sender: mpsc::UnboundedSender<Value>,
    /// The requests this agent sent that wait for their answer.
    waiting: Arc<Mutex<HashMap<u64, Answer>>>,
    next_id: Arc<AtomicU64>,
}

impl Out {
    pub(crate) fn new() -> (Self, mpsc::UnboundedReceiver<Value>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let out = Self {
            sender,
            waiting: Arc::default(),
            next_id: Arc::default(),
        };
        (out, receiver)
    }

    /// Sends a request to the client; its answer, when it comes.
    pub(crate) fn request(&self, method: &str, params: impl Serialize) -> Asked {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        (self.waiting.lock().unwrap_or_else(PoisonError::into_inner)).insert(id, answer);
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        let _ = (self.sender)
            .send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        Asked {
            id,
            answer: answered,
        }
    }

    /// Stops waiting for request `id`'s answer, so that one arriving later is
    /// not delivered; whether the request was still waiting.
    pub(crate) fn withdraw(&self, id: u64) -> bool {
        (self.waiting.lock().unwrap_or_else(PoisonError::into_inner))
            .remove(&id)
            .is_some()
    }

    /// Hands the client's answer to the request it answers.
    pub(crate) fn answered(&self, id: &Value, result: Result<Value, RpcError>) {
        let waiting = (id.as_u64()).and_then(|id| {
            (self.waiting.lock().unwrap_or_else(PoisonError::into_inner)).remove(&id)
        });
        if let Some(waiting) = waiting {
            let _ = waiting.send(result);
        }
    }

    pub(crate) fn respond(&self, id: Value, result: Result<Value, RpcError>) {
        let _ = self.sender.send(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": error.code, "message": error.message },
            }),
        });
    }

    pub(crate) fn notify(&self, method: &str, params: impl Serialize) {
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        let _ = (self.sender).send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_reads_as_a_request_or_a_notification() {
        assert_eq!(
            parse(r#"{"jsonrpc":"2.0","id":3,"method":"session/list","params":{}}"#),
            Some(Incoming::Request {
                id: json!(3),
                method: "session/list".into(),
                params: json!({}),
            })
        );
        assert_eq!(
            parse(r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s"}}"#),
            Some(Incoming::Notification {
                method: "session/cancel".into(),
                params: json!({ "sessionId": "s" }),
            })
        );
        assert_eq!(
            parse(r#"{"jsonrpc":"2.0","id":3,"result":{"a":1}}"#),
            Some(Incoming::Response {
                id: json!(3),
                result: Ok(json!({ "a": 1 })),
            })
        );
        assert_eq!(parse("not json"), None);
    }

    #[test]
    fn an_answer_is_a_result_or_an_error() {
        let (out, mut sent) = Out::new();
        out.respond(json!(1), Ok(json!({ "a": 1 })));
        out.respond(json!(2), Err(RpcError::method_not_found("x")));
        assert_eq!(
            sent.try_recv().unwrap(),
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "a": 1 } })
        );
        assert_eq!(sent.try_recv().unwrap()["error"]["code"], json!(-32601));
    }

    #[tokio::test]
    async fn a_request_is_answered_by_the_response_with_its_id() {
        let (out, mut sent) = Out::new();
        let answer = out.request("session/request_permission", json!({ "x": 1 }));
        let request = sent.recv().await.unwrap();
        assert_eq!(request["method"], json!("session/request_permission"));
        out.answered(&request["id"], Ok(json!({ "outcome": "ok" })));
        assert_eq!(answer.await.unwrap(), Ok(json!({ "outcome": "ok" })));
    }

    #[tokio::test]
    async fn a_withdrawn_request_is_no_longer_waited_for_and_one_answered_is_not() {
        let (out, mut sent) = Out::new();
        let answered = out.request("session/request_permission", json!({ "x": 1 }));
        let answered_id = sent.recv().await.unwrap()["id"].clone();
        out.answered(&answered_id, Ok(json!({ "outcome": "ok" })));
        assert!(!out.withdraw(answered.id));

        let withdrawn = out.request("session/request_permission", json!({ "x": 2 }));
        let withdrawn_id = withdrawn.id;
        let request = sent.recv().await.unwrap();
        assert_eq!(json!(withdrawn_id), request["id"]);
        assert!(out.withdraw(withdrawn_id));
        // Nothing waits for it any more, so a later answer reaches nobody.
        out.answered(&request["id"], Ok(json!({ "outcome": "ok" })));
        assert!(withdrawn.await.is_err());
        assert!(!out.withdraw(withdrawn_id));
    }
}
