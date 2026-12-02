//! What a write to the board is, and what it answers: the operations a
//! store hands its writer, and those another process hands the board's
//! one writer (as JSON, `Store::through`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::store::Position;

/// One board write operation, as its writer is given it. Each variant
/// mirrors a `Store` write method; logd performs the full read-fold-compute-
/// append atomically under its exclusive flock (the same sequence the library
/// used to do in-process) and returns the result.
///
/// `BoardEvent` is reused internally (logd constructs it from these
/// parameters when appending to the JSONL) — the wire type is the operation,
/// not the event, because operations like `add` need sibling rank context.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum Request {
    SetParent {
        id: u64,
        parent: Option<u64>,
        position: Position,
    },
    SetClosed {
        id: u64,
        is_closed: bool,
        status: Option<String>,
    },
    SetDependencies {
        id: u64,
        depends_on: Vec<u64>,
    },
    BindSession {
        id: u64,
        session_id: String,
        review: bool,
    },
    PostMessage {
        id: u64,
        message: crate::Comment,
    },
    MarkRead {
        id: u64,
        reader: String,
        message_id: String,
    },
    /// `Store::add`: create a new item, optionally with a parent.
    Add {
        title: String,
        body: String,
        parent: Option<u64>,
        position: Position,
    },
    /// `Store::comment`: append a comment to an existing item.
    Comment {
        id: u64,
        author: String,
        text: String,
    },
    /// `Store::set_status`: set an item's status string.
    SetStatus {
        id: u64,
        status: String,
    },

    /// `Store::move_item`: re-rank an item to a new position.
    MoveItem {
        id: u64,
        position: Position,
    },

    /// `Store::edit`: update an item's title and/or body. Each `Option` is
    /// `None` for "leave unchanged", matching how `ItemUpdated` models partial
    /// updates.
    Edit {
        id: u64,
        title: Option<String>,
        body: Option<String>,
    },
}

/// The result of an [`Request`], carrying back exactly what the
/// corresponding `Store` method returns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum Reply {
    /// The created task or atomically bound task session.
    Item(crate::Item),
    /// Successful mutation with no returned data.
    Done,
    /// `move_item`: the new rank string.
    Rank(String),
}
