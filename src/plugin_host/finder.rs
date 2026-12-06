//! The files of a listing the shell walks, given to a plugin as the stream
//! `finder.list-files` answers with (`crate::plugin_host::asks::FinderAsks`).
//! The walk hands batches to a channel of two, and waits there while the
//! plugin has not read them: a slow guest slows the walk instead of
//! growing a queue. Letting go of the stream stops the walk.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use wasmtime::StoreContextMut;
use wasmtime::component::{Destination, StreamProducer, StreamResult};

use super::asks::{FinderEnd, FinderItem};
use super::finder_imports::horizon::ui::finder::{ListingEnd, ListingItem};

/// A listing's items, as the walk hands them over.
pub(super) struct Batches {
    items: tokio::sync::mpsc::Receiver<FinderItem>,
    /// One read off the channel, not yet given.
    next: Option<ListingItem>,
    /// Whether the walk is to stop: told when the stream goes.
    stopped: Arc<AtomicBool>,
}

impl Batches {
    pub(super) fn of(
        items: tokio::sync::mpsc::Receiver<FinderItem>,
        stopped: Arc<AtomicBool>,
    ) -> Self {
        Self {
            items,
            next: None,
            stopped,
        }
    }
}

impl Drop for Batches {
    fn drop(&mut self) {
        // (The walk stops between entries; what it sends finds no one.)
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// An item of the walk's, as the boundary carries it.
fn carried(item: FinderItem) -> ListingItem {
    match item {
        FinderItem::Paths(paths) => ListingItem::Paths(paths),
        FinderItem::Finished(end) => ListingItem::Finished(match end {
            FinderEnd::Complete => ListingEnd::Complete,
            FinderEnd::Limited => ListingEnd::Limited,
            FinderEnd::Incomplete => ListingEnd::Incomplete,
        }),
    }
}

impl<D> StreamProducer<D> for Batches {
    type Item = ListingItem;
    type Buffer = Option<ListingItem>;

    fn poll_produce<'a>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<'a, D>,
        mut destination: Destination<'a, ListingItem, Option<ListingItem>>,
        finish: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let this = self.get_mut();
        if this.next.is_none() {
            match this.items.poll_recv(cx) {
                Poll::Ready(Some(item)) => this.next = Some(carried(item)),
                // (The walk is over: an item that says how would have been
                // the last.)
                Poll::Ready(None) => return Poll::Ready(Ok(StreamResult::Dropped)),
                Poll::Pending if finish => return Poll::Ready(Ok(StreamResult::Cancelled)),
                Poll::Pending => return Poll::Pending,
            }
        }
        // (A read of no items asks only whether one is there.)
        if destination.remaining(store)? == Some(0) {
            return Poll::Ready(Ok(StreamResult::Completed));
        }
        destination.set_buffer(this.next.take());
        Poll::Ready(Ok(StreamResult::Completed))
    }
}
