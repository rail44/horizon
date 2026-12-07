//! Decide the event and reply from the board as it was read just before.

use std::collections::HashMap;

use crate::StoreError;
use crate::write::{Reply, Request};
use crate::{BoardEvent, Comment, Item, ReadReport, fold};

use super::relationships::{compute_rank, set_parent, validate_dependencies};
use super::{invalid, messages, unix_ms};

/// What a write makes of the board: the event to append, if any, and its
/// answer.
pub struct Prepared {
    pub event: Option<BoardEvent>,
    pub reply: Reply,
}

impl Prepared {
    pub(super) fn event(event: BoardEvent) -> Self {
        Self {
            event: Some(event),
            reply: Reply::Done,
        }
    }

    fn store(item: Item, reply: Reply) -> Self {
        Self {
            event: Some(BoardEvent::ItemStored { id: item.id, item }),
            reply,
        }
    }

    pub(super) fn unchanged(reply: Reply) -> Self {
        Self { event: None, reply }
    }
}

fn take_item(items: &mut HashMap<u64, Item>, id: u64) -> Result<Item, StoreError> {
    // Rank and relationship checks must see the other items only.
    items.remove(&id).ok_or(StoreError::ItemNotFound(id))
}

/// Takes `id` from the board, lets `change` make of it what the write
/// makes, and stores it, answering [`Reply::Done`].
fn change_item(
    items: &mut HashMap<u64, Item>,
    id: u64,
    change: impl FnOnce(&HashMap<u64, Item>, &mut Item) -> Result<(), StoreError>,
) -> Result<Prepared, StoreError> {
    let mut item = take_item(items, id)?;
    change(items, &mut item)?;
    Ok(Prepared::store(item, Reply::Done))
}

/// The number the next task is given: one past the highest the board has
/// seen, whatever became of the task that had it.
fn next_id(report: &ReadReport) -> Result<u64, StoreError> {
    report
        .max_id
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| invalid("Task IDs exhausted"))
}

/// What `request` makes of the board `report` was read from.
pub fn prepare(report: &ReadReport, request: Request) -> Result<Prepared, StoreError> {
    let mut items = fold(&report.envelopes);
    match request {
        Request::Add {
            title,
            body,
            parent,
            position,
        } => {
            if let Some(parent) = parent
                && !items.contains_key(&parent)
            {
                return Err(StoreError::ItemNotFound(parent));
            }
            let item = Item {
                id: next_id(report)?,
                title,
                body,
                parent,
                rank: compute_rank(&items, parent, &position)?,
                ..Item::default()
            };
            Ok(Prepared::store(item.clone(), Reply::Item(item)))
        }
        Request::Comment { id, author, text } => {
            take_item(&mut items, id)?;
            Ok(Prepared::event(BoardEvent::MessageAdded {
                id,
                message: Comment {
                    id: format!("message:{}", report.line_count + 1),
                    author,
                    text,
                    at: Some(unix_ms()),
                    source: None,
                },
            }))
        }
        Request::PostMessage { id, message } => {
            messages::post(&take_item(&mut items, id)?, message)
        }
        Request::MarkRead {
            id,
            reader,
            message_id,
        } => messages::mark_read(
            &take_item(&mut items, id)?,
            &report.envelopes,
            reader,
            message_id,
        ),
        Request::SetParent {
            id,
            parent,
            position,
        } => change_item(&mut items, id, |items, item| {
            set_parent(items, item, parent, &position)
        }),
        Request::SetStatus { id, status } => change_item(&mut items, id, |_, item| {
            item.status = status;
            Ok(())
        }),
        Request::SetClosed {
            id,
            is_closed,
            status,
        } => change_item(&mut items, id, |_, item| {
            item.is_closed = is_closed;
            if let Some(status) = status {
                item.status = status;
            }
            Ok(())
        }),
        Request::SetDependencies { id, depends_on } => {
            change_item(&mut items, id, |items, item| {
                validate_dependencies(items, id, &depends_on)?;
                item.depends_on = depends_on;
                Ok(())
            })
        }
        Request::MoveItem { id, position } => {
            let mut item = take_item(&mut items, id)?;
            item.rank = compute_rank(&items, item.parent, &position)?;
            let reply = Reply::Rank(item.rank.clone());
            Ok(Prepared::store(item, reply))
        }
        Request::Edit { id, title, body } => change_item(&mut items, id, |_, item| {
            if let Some(title) = title {
                item.title = title;
            }
            if let Some(body) = body {
                item.body = body;
            }
            Ok(())
        }),
        Request::BindSession {
            id,
            session_id,
            review,
        } => bind_session(take_item(&mut items, id)?, session_id, review),
    }
}

fn bind_session(mut item: Item, session_id: String, review: bool) -> Result<Prepared, StoreError> {
    if session_id.trim().is_empty() {
        return Err(invalid("Session ID must not be empty"));
    }
    let slot = if review {
        &mut item.review_session_id
    } else {
        &mut item.session_id
    };
    if slot.as_deref() == Some(session_id.as_str()) || (!review && slot.is_some()) {
        return Ok(Prepared::unchanged(Reply::Item(item)));
    }
    *slot = Some(session_id);
    Ok(Prepared::store(item.clone(), Reply::Item(item)))
}
