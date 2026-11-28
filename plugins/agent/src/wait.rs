//! What the extension's tasks wait on: a value to come once, and a count
//! that moves.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::task::{Poll, Waker};

/// A value to come once.
pub struct Slot<T>(Rc<RefCell<(Option<T>, Option<Waker>)>>);

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Slot<T> {
    pub fn new() -> Self {
        Self(Rc::new(RefCell::new((None, None))))
    }

    /// Gives the value; whoever waits for it is woken.
    pub fn fill(&self, value: T) {
        let mut held = self.0.borrow_mut();
        held.0 = Some(value);
        if let Some(waker) = held.1.take() {
            waker.wake();
        }
    }

    /// The value, once it has come.
    pub async fn take(&self) -> T {
        std::future::poll_fn(|context| {
            let mut held = self.0.borrow_mut();
            match held.0.take() {
                Some(value) => Poll::Ready(value),
                None => {
                    held.1 = Some(context.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }
}

/// A count that moves, and who waits for it to move.
#[derive(Default)]
pub struct Changes {
    count: Cell<u64>,
    waiting: RefCell<Vec<Waker>>,
}

impl Changes {
    /// Moves the count; whoever waits is woken.
    pub fn moved(&self) {
        self.count.set(self.count.get() + 1);
        for waker in self.waiting.take() {
            waker.wake();
        }
    }

    pub fn now(&self) -> u64 {
        self.count.get()
    }

    /// Comes back once the count is past `seen`.
    pub async fn past(&self, seen: u64) {
        std::future::poll_fn(|context| {
            if self.count.get() != seen {
                return Poll::Ready(());
            }
            self.waiting.borrow_mut().push(context.waker().clone());
            Poll::Pending
        })
        .await
    }
}
