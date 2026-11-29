//! JSON-RPC over a process of the agent's program (`horizon:ui/agent-program`):
//! each message a line. A request is answered by the response of its id;
//! what the agent asks of this client, and what it tells it, are handed
//! to whoever reads.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use horizon_ui::guest::bindings::horizon::ui::agent_program::Process;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::wait::Slot;

/// Comes back the second time it is polled, the task woken in between.
async fn yield_once() {
    let mut yielded = false;
    std::future::poll_fn(|context| match std::mem::replace(&mut yielded, true) {
        true => std::task::Poll::Ready(()),
        false => {
            context.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await
}

/// What the agent sent that is not an answer.
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

/// One process's stream of messages.
pub struct Connection {
    process: Process,
    next: Cell<u64>,
    waiting: RefCell<HashMap<u64, Slot<Result<Value, String>>>>,
    ended: Cell<bool>,
}

impl Connection {
    pub fn new(process: Process) -> Rc<Self> {
        Rc::new(Self {
            process,
            next: Cell::new(1),
            waiting: RefCell::default(),
            ended: Cell::new(false),
        })
    }

    /// Whether the process has ended, or its program's file has changed.
    pub fn ended(&self) -> bool {
        self.ended.get()
    }

    pub fn superseded(&self) -> bool {
        self.process.superseded()
    }

    /// Closes the process's input: it ends, and [`Self::read`] with it.
    pub fn close(&self) {
        self.process.close();
    }

    fn send(&self, message: &Value) {
        self.process.send(&message.to_string());
    }

    /// Asks `method` with `params`, and gives its result.
    pub async fn request<R: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<R, String> {
        if self.ended.get() {
            return Err("the agent's process has ended".to_string());
        }
        let id = self.next.get();
        self.next.set(id + 1);
        let answered = Slot::new();
        self.waiting.borrow_mut().insert(id, answered.clone());
        let params = serde_json::to_value(params).map_err(|error| error.to_string())?;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let result = answered.take().await?;
        serde_json::from_value(result).map_err(|error| format!("`{method}`'s result: {error}"))
    }

    /// Tells `method` with `params`.
    pub fn notify(&self, method: &str, params: &impl Serialize) {
        if let Ok(params) = serde_json::to_value(params) {
            self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
        }
    }

    /// Answers the agent's request `id`.
    pub fn respond(&self, id: Value, result: &impl Serialize) {
        if let Ok(result) = serde_json::to_value(result) {
            self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        }
    }

    /// Refuses the agent's request `id`.
    pub fn refuse(&self, id: Value, message: &str) {
        self.send(&json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": -32601, "message": message },
        }));
    }

    /// Reads the process's messages until it ends: an answer goes to its
    /// request, the rest to `heard`. What waited for an answer is told
    /// there is none once it has ended.
    pub async fn read(self: Rc<Self>, heard: impl Fn(Incoming)) {
        while let Some(line) = self.process.receive().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let method = message
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_string);
            let id = message.get("id").cloned().filter(|id| !id.is_null());
            match (method, id) {
                (Some(method), Some(id)) => heard(Incoming::Request {
                    id,
                    method,
                    params: message.get("params").cloned().unwrap_or(Value::Null),
                }),
                (Some(method), None) => heard(Incoming::Notification {
                    method,
                    params: message.get("params").cloned().unwrap_or(Value::Null),
                }),
                (None, Some(id)) => {
                    let answered = id
                        .as_u64()
                        .and_then(|id| self.waiting.borrow_mut().remove(&id));
                    if let Some(answered) = answered {
                        answered.fill(match message.get("error") {
                            Some(error) => Err((error.get("message").and_then(Value::as_str))
                                .unwrap_or("the agent refused")
                                .to_string()),
                            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                        });
                        // Whoever waited goes first: a new session is held
                        // before what the agent tells of it next is read.
                        yield_once().await;
                    }
                }
                (None, None) => {}
            }
        }
        self.ended.set(true);
        for (_, answered) in self.waiting.take() {
            answered.fill(Err("the agent's process has ended".to_string()));
        }
    }
}
