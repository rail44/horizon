//! A state of the host's as a plugin is given it: the value as it is now,
//! and a stream that gives the latest each time it changes
//! (`tuple<T, stream<T>>`, `docs/host-state-streams-design.md`). Every
//! state's stream is this one writer over the feed of that state.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::sync::watch;
use wasmtime::component::{Destination, Lift, Lower, StreamProducer, StreamReader, StreamResult};
use wasmtime::{AsContextMut, StoreContextMut};

/// A state's feed: whoever has the state says what it is whenever it
/// changes, and each plugin that holds a stream of it is given it.
pub struct Feed<T>(watch::Sender<T>);

impl<T: Clone + PartialEq + Lower + Lift + Send + Sync + 'static> Feed<T> {
    /// A feed of a state that is `now` until it is said otherwise.
    pub fn new(now: T) -> Self {
        Self(watch::Sender::new(now))
    }

    /// Says what the state is: the streams are told where that is not
    /// what it was. Whether it was not.
    pub fn set(&self, now: T) -> bool {
        self.0.send_if_modified(|was| {
            let changed = *was != now;
            if changed {
                *was = now;
            }
            changed
        })
    }

    /// How many streams of the state are held.
    pub fn followers(&self) -> usize {
        self.0.receiver_count()
    }

    /// The state as it is now and a stream of it, made in `store`: the
    /// stream starts on the value given with it, so its first item is the
    /// first change.
    pub fn given<S: AsContextMut>(&self, store: S) -> wasmtime::Result<(T, StreamReader<T>)> {
        self.given_holding(store, ())
    }

    /// The same, the stream holding `held` -- what keeps the state told,
    /// a watch -- for as long as it is held itself.
    pub fn given_holding<S: AsContextMut>(
        &self,
        store: S,
        held: impl Send + 'static,
    ) -> wasmtime::Result<(T, StreamReader<T>)> {
        let mut changes = self.0.subscribe();
        let now = changes.borrow_and_update().clone();
        let stream = StreamReader::new(store, Latest::new(changes, Box::new(held)))?;
        Ok((now, stream))
    }
}

/// What a waiting stream waits on: the next change, with the receiver
/// given back with it; none once the feed has gone.
type Waiting<T> = Pin<Box<dyn Future<Output = Option<watch::Receiver<T>>> + Send>>;

/// The writer of a state's stream: at each read, the value if it has
/// changed since it was last given, else a wait for it to change. A value
/// that changes again before it is read is given as it is by then.
struct Latest<T> {
    next: Next<T>,
    _held: Box<dyn Send>,
}

enum Next<T> {
    /// Waiting for a change.
    Waiting(Waiting<T>),
    /// Changed since the last value given.
    Changed(watch::Receiver<T>),
    /// The feed has gone: nothing more comes.
    Gone,
}

fn wait<T: Send + Sync + 'static>(mut changes: watch::Receiver<T>) -> Waiting<T> {
    Box::pin(async move { changes.changed().await.ok().map(|()| changes) })
}

impl<T: Send + Sync + 'static> Latest<T> {
    fn new(changes: watch::Receiver<T>, held: Box<dyn Send>) -> Self {
        Self {
            next: Next::Waiting(wait(changes)),
            _held: held,
        }
    }
}

impl<D, T> StreamProducer<D> for Latest<T>
where
    T: Clone + Lower + Send + Sync + 'static,
{
    type Item = T;
    type Buffer = Option<T>;

    fn poll_produce<'a>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<'a, D>,
        mut destination: Destination<'a, T, Option<T>>,
        finish: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let this = self.get_mut();
        if let Next::Waiting(waiting) = &mut this.next {
            match waiting.as_mut().poll(cx) {
                Poll::Ready(Some(changes)) => this.next = Next::Changed(changes),
                Poll::Ready(None) => this.next = Next::Gone,
                // (A read given up while it waits is given up at once.)
                Poll::Pending if finish => return Poll::Ready(Ok(StreamResult::Cancelled)),
                Poll::Pending => return Poll::Pending,
            }
        }
        match std::mem::replace(&mut this.next, Next::Gone) {
            Next::Changed(mut changes) => {
                // (A read of no items asks only whether one is there: it
                // is, and stays to be read.)
                if destination.remaining(store)? == Some(0) {
                    this.next = Next::Changed(changes);
                    return Poll::Ready(Ok(StreamResult::Completed));
                }
                destination.set_buffer(Some(changes.borrow_and_update().clone()));
                this.next = Next::Waiting(wait(changes));
                Poll::Ready(Ok(StreamResult::Completed))
            }
            Next::Gone => Poll::Ready(Ok(StreamResult::Dropped)),
            Next::Waiting(_) => unreachable!("a wait that has ended is changed or gone"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_tells_its_streams_only_of_what_changed() {
        let feed = Feed::new(vec!["notes".to_string()]);
        let mut changes = feed.0.subscribe();
        assert_eq!(feed.followers(), 1);

        // The same said again is no change.
        feed.set(vec!["notes".to_string()]);
        assert!(!changes.has_changed().unwrap());
        feed.set(vec!["letters".to_string()]);
        assert!(changes.has_changed().unwrap());
        assert_eq!(*changes.borrow_and_update(), ["letters"]);

        drop(changes);
        assert_eq!(feed.followers(), 0);
    }
}
