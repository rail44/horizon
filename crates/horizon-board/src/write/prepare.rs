//! Decide the event and reply from the board as it was read just before.

use std::collections::HashMap;

use crate::StoreError;
use crate::wire::{IngestReply, IngestRequest};
use crate::{BoardEvent, Comment, Item, ReadReport, fold};

use super::relationships::{compute_rank, set_parent, validate_dependencies};
use super::{invalid, messages, unix_ms};

/// What a write makes of the board: the event to append, if any, and its
/// answer.
pub struct Prepared {
    pub event: Option<BoardEvent>,
    pub reply: IngestReply,
}

impl Prepared {
    pub(super) fn event(event: BoardEvent) -> Self {
        Self {
            event: Some(event),
            reply: IngestReply::Done,
        }
    }

    fn store(item: Item, reply: IngestReply) -> Self {
        Self {
            event: Some(BoardEvent::ItemStored { id: item.id, item }),
            reply,
        }
    }

    pub(super) fn unchanged(reply: IngestReply) -> Self {
        Self { event: None, reply }
    }
}

fn take_item(items: &mut HashMap<u64, Item>, id: u64) -> Result<Item, StoreError> {
    // Rank and relationship checks must see the other items only.
    items.remove(&id).ok_or(StoreError::ItemNotFound(id))
}

/// What `request` makes of the board `report` was read from.
pub fn prepare(report: &ReadReport, request: IngestRequest) -> Result<Prepared, StoreError> {
    let mut items = fold(&report.envelopes);
    match request {
        IngestRequest::Add {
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
            let id = report
                .max_id
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| invalid("Task IDs exhausted"))?;
            let item = Item {
                id,
                title,
                body,
                parent,
                rank: compute_rank(&items, parent, &position)?,
                ..Item::default()
            };
            Ok(Prepared::store(item.clone(), IngestReply::Item(item)))
        }
        IngestRequest::Comment { id, author, text } => {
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
        IngestRequest::PostMessage { id, message } => {
            messages::post(&take_item(&mut items, id)?, message)
        }
        IngestRequest::MarkRead {
            id,
            reader,
            message_id,
        } => messages::mark_read(
            &take_item(&mut items, id)?,
            &report.envelopes,
            reader,
            message_id,
        ),
        IngestRequest::SetParent {
            id,
            parent,
            position,
        } => {
            let mut item = take_item(&mut items, id)?;
            set_parent(&items, &mut item, parent, &position)?;
            Ok(Prepared::store(item, IngestReply::Done))
        }
        IngestRequest::SetStatus { id, status } => {
            let mut item = take_item(&mut items, id)?;
            item.status = status;
            Ok(Prepared::store(item, IngestReply::Done))
        }
        IngestRequest::SetClosed {
            id,
            is_closed,
            status,
        } => {
            let mut item = take_item(&mut items, id)?;
            item.is_closed = is_closed;
            if let Some(status) = status {
                item.status = status;
            }
            Ok(Prepared::store(item, IngestReply::Done))
        }
        IngestRequest::SetDependencies { id, depends_on } => {
            let mut item = take_item(&mut items, id)?;
            validate_dependencies(&items, id, &depends_on)?;
            item.depends_on = depends_on;
            Ok(Prepared::store(item, IngestReply::Done))
        }
        IngestRequest::MoveItem { id, position } => {
            let mut item = take_item(&mut items, id)?;
            item.rank = compute_rank(&items, item.parent, &position)?;
            let reply = IngestReply::Rank(item.rank.clone());
            Ok(Prepared::store(item, reply))
        }
        IngestRequest::Edit { id, title, body } => {
            let mut item = take_item(&mut items, id)?;
            if let Some(title) = title {
                item.title = title;
            }
            if let Some(body) = body {
                item.body = body;
            }
            Ok(Prepared::store(item, IngestReply::Done))
        }
        IngestRequest::BindSession {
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
        return Ok(Prepared::unchanged(IngestReply::Item(item)));
    }
    *slot = Some(session_id);
    Ok(Prepared::store(item.clone(), IngestReply::Item(item)))
}
