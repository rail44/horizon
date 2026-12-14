//! A stream the host gives from a channel of its own: what one read of it
//! does, whether the channel is a walk's batches (`plugin_host::finder`) or
//! a provider's lines (`crate::provided`).

use std::task::Poll;

use wasmtime::StoreContextMut;
use wasmtime::component::{Destination, StreamResult};

/// One read of a stream the host gives from a channel of its own: an item
/// is read off the channel by `receive` when none is held yet, `Dropped`
/// once the channel has gone, `Cancelled` for a read given up while it
/// waits, `Completed` for a read of no items, and otherwise the item is
/// handed over.
pub(crate) fn hand_over<'a, D, T>(
    next: &mut Option<T>,
    receive: impl FnOnce() -> Poll<Option<T>>,
    store: StoreContextMut<'a, D>,
    mut destination: Destination<'a, T, Option<T>>,
    finish: bool,
) -> Poll<wasmtime::Result<StreamResult>> {
    if next.is_none() {
        match receive() {
            Poll::Ready(Some(item)) => *next = Some(item),
            // (Whoever sent is gone: nothing more comes.)
            Poll::Ready(None) => return Poll::Ready(Ok(StreamResult::Dropped)),
            Poll::Pending if finish => return Poll::Ready(Ok(StreamResult::Cancelled)),
            Poll::Pending => return Poll::Pending,
        }
    }
    // (A read of no items asks only whether one is there.)
    if destination.remaining(store)? == Some(0) {
        return Poll::Ready(Ok(StreamResult::Completed));
    }
    destination.set_buffer(next.take());
    Poll::Ready(Ok(StreamResult::Completed))
}
