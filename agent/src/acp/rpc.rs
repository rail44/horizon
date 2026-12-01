//! JSON-RPC 2.0 over the process's standard input and output, one message a
//! line: what ACP is carried on.

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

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
}

/// `line` as a request or a notification; `None` for anything else (a
/// response, which this agent never asks for, or what does not read).
pub(crate) fn parse(line: &str) -> Option<Incoming> {
    let mut message: Value = serde_json::from_str(line).ok()?;
    let method = message.get("method")?.as_str()?.to_string();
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

/// Where messages to the client go: one writer puts them out in the order
/// they are sent.
#[derive(Clone)]
pub(crate) struct Out(mpsc::UnboundedSender<Value>);

impl Out {
    pub(crate) fn new() -> (Self, mpsc::UnboundedReceiver<Value>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self(sender), receiver)
    }

    pub(crate) fn respond(&self, id: Value, result: Result<Value, RpcError>) {
        let _ = self.0.send(match result {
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
        let _ = self
            .0
            .send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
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
        assert_eq!(parse(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#), None);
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
}
