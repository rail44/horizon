//! What the extension's tasks wait on: a value to come once, a count that
//! moves, how what another task does ends, and a turn after the others'.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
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

/// How what one task does ends, which others wait for.
pub struct Outcome<T> {
    ended: RefCell<Option<T>>,
    changes: Changes,
}

impl<T: Clone> Outcome<T> {
    fn new() -> Self {
        Self {
            ended: RefCell::new(None),
            changes: Changes::default(),
        }
    }

    fn end(&self, how: T) {
        *self.ended.borrow_mut() = Some(how);
        self.changes.moved();
    }

    /// How it ended, once it has.
    pub async fn ended(&self) -> T {
        loop {
            if let Some(how) = self.ended.borrow().clone() {
                return how;
            }
            let seen = self.changes.now();
            self.changes.past(seen).await;
        }
    }
}

/// What is being done, by what it is done for: one task does each, and
/// whoever asks for it while that task goes on is given how it ends. Once
/// it has ended, the next to ask has it done again. (A task of the
/// extension goes on between its awaits only, so what it awaits in the
/// middle of -- a download, a question to its person -- another would
/// otherwise begin beside it.)
pub struct Doing<K, T>(Rc<RefCell<HashMap<K, Rc<Outcome<T>>>>>);

impl<K, T> Clone for Doing<K, T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K, T> Default for Doing<K, T> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

impl<K: Eq + Hash + Clone + 'static, T: Clone + 'static> Doing<K, T> {
    /// Whether what is done for `key` is being done.
    pub fn going(&self, key: &K) -> bool {
        self.0.borrow().contains_key(key)
    }

    /// How what is done for `key` ends: the doing that goes on, else what
    /// `work` makes, begun now. It is done as a task of its own, so it ends
    /// even where whoever asked no longer waits.
    pub async fn once<F>(&self, key: K, work: impl FnOnce() -> F) -> T
    where
        F: Future<Output = T> + 'static,
    {
        let going = self.0.borrow().get(&key).cloned();
        let outcome = match going {
            Some(outcome) => outcome,
            None => {
                let outcome = Rc::new(Outcome::new());
                self.0.borrow_mut().insert(key.clone(), outcome.clone());
                let (doing, ending, work) = (self.0.clone(), outcome.clone(), work());
                horizon_ui::guest::spawn_unowned(async move {
                    let how = work.await;
                    doing.borrow_mut().remove(&key);
                    ending.end(how);
                });
                outcome
            }
        };
        outcome.ended().await
    }
}

/// What is done in turn, by what it is done to: each waits for the one
/// asked before it, for the same key, to end. Each is done as a task of
/// its own, so a turn ends even where whoever asked no longer waits.
pub struct Turns<K>(Rc<RefCell<HashMap<K, Rc<Outcome<()>>>>>);

impl<K> Clone for Turns<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K> Default for Turns<K> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

impl<K: Eq + Hash + Clone + 'static> Turns<K> {
    /// What `work` makes, begun once what was asked before it for `key`
    /// has ended.
    pub async fn take<F, T>(&self, key: K, work: impl FnOnce() -> F) -> T
    where
        F: Future<Output = T> + 'static,
        T: 'static,
    {
        let mine = Rc::new(Outcome::new());
        let before = self.0.borrow_mut().insert(key.clone(), mine.clone());
        let given = Slot::new();
        let (turns, giving, work) = (self.0.clone(), given.clone(), work());
        horizon_ui::guest::spawn_unowned(async move {
            if let Some(before) = before {
                before.ended().await;
            }
            let how = work.await;
            let mut turns = turns.borrow_mut();
            if turns.get(&key).is_some_and(|last| Rc::ptr_eq(last, &mine)) {
                turns.remove(&key);
            }
            drop(turns);
            mine.end(());
            giving.fill(how);
        });
        given.take().await
    }
}
