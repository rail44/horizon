//! JSON-RPC over a process of the agent's program (`horizon:ui/process`):
//! each message a line of its standard input or output, as ACP's stdio
//! transport has it. A request is answered by the response of its id;
//! what the agent asks of this client, and what it tells it, are handed
//! to whoever reads.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use horizon_ui::guest::bindings::horizon::ui::process::Process;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::wait::{Changes, Slot};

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
    waiting: RefCell<HashMap<u64, Slot<Result<Value, Refusal>>>>,
    ended: Cell<bool>,
    /// What is to be written to its input, in order.
    unwritten: RefCell<VecDeque<Vec<u8>>>,
    written: Changes,
}

impl Connection {
    pub fn new(process: Process) -> Rc<Self> {
        let connection = Rc::new(Self {
            process,
            next: Cell::new(1),
            waiting: RefCell::default(),
            ended: Cell::new(false),
            unwritten: RefCell::default(),
            written: Changes::default(),
        });
        let (mut writer, reader) = horizon_ui::guest::bindings::wit_stream::new::<u8>();
        connection.process.write(reader);
        // (Writes what is sent, in order, until the connection is let go
        // of.)
        let writing = Rc::downgrade(&connection);
        horizon_ui::guest::spawn(async move {
            loop {
                let Some(connection) = writing.upgrade() else {
                    return;
                };
                let next = connection.unwritten.borrow_mut().pop_front();
                let seen = connection.written.now();
                drop(connection);
                match next {
                    Some(bytes) => {
                        if !writer.write_all(bytes).await.is_empty() {
                            return;
                        }
                    }
                    None => {
                        let Some(connection) = writing.upgrade() else {
                            return;
                        };
                        let changes = &connection.written;
                        changes.past(seen).await;
                    }
                }
            }
        });
        connection
    }

    /// Whether the process has ended, or its program's file has changed.
    pub fn ended(&self) -> bool {
        self.ended.get()
    }

    pub async fn superseded(&self) -> bool {
        self.process.superseded().await
    }

    /// Closes the process's input: it ends, and [`Self::read`] with it.
    pub fn close(&self) {
        self.process.close();
    }

    fn send(&self, message: &Value) {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        self.unwritten.borrow_mut().push_back(line);
        self.written.moved();
    }

    /// Asks `method` with `params`, and gives its result, or why it was
    /// refused.
    pub async fn request<R: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<R, String> {
        self.call(method, params)
            .await
            .map_err(|refusal| refusal.message)
    }

    /// Asks `method` with `params` now, and gives the slot its answer will
    /// be put in.
    pub fn begin(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<Slot<Result<Value, Refusal>>, Refusal> {
        if self.ended.get() {
            return Err(Refusal::ended());
        }
        let id = self.next.get();
        self.next.set(id + 1);
        let answered = Slot::new();
        self.waiting.borrow_mut().insert(id, answered.clone());
        let params = serde_json::to_value(params).map_err(Refusal::said)?;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        Ok(answered)
    }

    /// Asks `method` with `params`, and gives its result, or the error
    /// the agent answered, with its code.
    pub async fn call<R: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<R, Refusal> {
        let result = self.begin(method, params)?.take().await?;
        serde_json::from_value(result)
            .map_err(|error| Refusal::said(format!("`{method}`'s result: {error}")))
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

    /// Refuses the agent's request `id` with the JSON-RPC error `code`.
    pub fn refuse(&self, id: Value, code: i64, message: &str) {
        self.send(&json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": code, "message": message },
        }));
    }

    /// Reads the process's messages until it ends: an answer goes to its
    /// request, the rest to `heard`. What waited for an answer is told
    /// there is none once it has ended.
    pub async fn read(self: Rc<Self>, heard: impl Fn(Incoming)) {
        let mut output = self.process.read();
        let mut lines = Lines::default();
        loop {
            let line = match lines.next() {
                Some(line) => line,
                None => {
                    let (_, bytes) = output.read(Vec::with_capacity(64 * 1024)).await;
                    if bytes.is_empty() {
                        break;
                    }
                    lines.extend(bytes);
                    continue;
                }
            };
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            // ACP has no batches, and a request has an id: either is
            // refused, as one invalid request with no id.
            let unnamed =
                message.get("method").is_some() && message.get("id").is_some_and(Value::is_null);
            if message.is_array() || unnamed {
                self.refuse(Value::Null, INVALID_REQUEST, "not one ACP message");
                continue;
            }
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
                            Some(error) => Err(Refusal {
                                code: error.get("code").and_then(Value::as_i64),
                                message: (error.get("message").and_then(Value::as_str))
                                    .unwrap_or("the agent refused")
                                    .to_string(),
                            }),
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
            answered.fill(Err(Refusal::ended()));
        }
    }
}

/// JSON-RPC's errors this client answers with.
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
/// ACP's: what a request names does not exist.
pub const RESOURCE_NOT_FOUND: i64 = -32002;

/// Why a request had no result: the agent's error, with its code, or no
/// answer at all.
#[derive(Debug)]
pub struct Refusal {
    pub code: Option<i64>,
    pub message: String,
}

impl Refusal {
    fn ended() -> Self {
        Self::said("the agent's process has ended")
    }

    fn said(message: impl ToString) -> Self {
        Self {
            code: None,
            message: message.to_string(),
        }
    }
}

/// What has been read of the output, cut into lines.
#[derive(Default)]
struct Lines(VecDeque<u8>);

impl Lines {
    fn extend(&mut self, bytes: Vec<u8>) {
        self.0.extend(bytes);
    }

    /// The next whole line, without its line end.
    fn next(&mut self) -> Option<Vec<u8>> {
        let end = self.0.iter().position(|byte| *byte == b'\n')?;
        let mut line: Vec<u8> = self.0.drain(..=end).collect();
        line.pop();
        Some(line)
    }
}
