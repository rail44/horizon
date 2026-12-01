//! What is read without the page waiting for it ([`Accessor::load`]): a
//! value read again as what it is read from changes, or as it is asked
//! to be, of which the latest read is kept.

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use reactive_graph::effect::Effect;
use reactive_graph::graph::untrack;

use crate::reactive::{Accessor, Setter, signal};

impl<S: Clone + 'static> Accessor<S> {
    /// What `read` reads from this accessor's value, without the page
    /// waiting: read at once, and again as the value changes or as
    /// [`Resource::refetch`] asks. Of reads that overlap, the latest one
    /// asked for is kept; what was read before stays until it comes. A
    /// read that can fail says so in `T` (a `Result`). After Solid's
    /// `createResource`.
    pub fn load<T, F>(self, read: impl Fn(S) -> F + 'static) -> Resource<T>
    where
        T: 'static,
        F: Future<Output = T> + 'static,
    {
        let (value, set_value) = signal(None::<T>);
        let (loading, set_loading) = signal(false);
        let (asked, ask) = signal(0u64);
        // The read asked for last: one that comes after it is not kept.
        let latest = Rc::new(Cell::new(0u64));
        Effect::new(move |_| {
            asked.track();
            let source = self.get();
            let this = latest.get() + 1;
            latest.set(this);
            let reading = untrack(|| read(source));
            set_loading.set(true);
            let latest = latest.clone();
            crate::spawn(async move {
                let read = reading.await;
                if latest.get() == this {
                    // (Gone with what made it, it is let go of.)
                    set_value.try_update(|value| *value = Some(read));
                    set_loading.try_set(false);
                }
            });
        });
        Resource {
            value,
            loading,
            ask,
        }
    }
}

/// Runs `task` on this thread, alongside the page: it goes on after what
/// spawned it, taking its turns as it is woken (a write to a store, an
/// answer waited on).
pub fn spawn(task: impl Future<Output = ()> + 'static) {
    #[cfg(not(target_family = "wasm"))]
    any_spawner::Executor::spawn_local(task);
    #[cfg(target_family = "wasm")]
    crate::guest::spawn(task);
}

/// What is read without the page waiting ([`Accessor::load`]).
pub struct Resource<T: 'static> {
    value: Accessor<Option<T>>,
    loading: Accessor<bool>,
    ask: Setter<u64>,
}

impl<T: 'static> Clone for Resource<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Resource<T> {}

impl<T: 'static> Resource<T> {
    /// What was read last, tracked: nothing before the first read comes.
    pub fn get(&self) -> Option<T>
    where
        T: Clone,
    {
        self.value.get()
    }

    /// What `read` makes of what was read last, tracked.
    pub fn with<R>(&self, read: impl FnOnce(Option<&T>) -> R) -> R {
        self.value.with(|value| read(value.as_ref()))
    }

    /// What `read` makes of what was read last, not tracked.
    pub fn with_untracked<R>(&self, read: impl FnOnce(Option<&T>) -> R) -> R {
        self.value.with_untracked(|value| read(value.as_ref()))
    }

    /// Whether a read has been asked for and has not come yet, tracked.
    pub fn loading(&self) -> bool {
        self.loading.get()
    }

    /// Reads again, from the value read from as it is now.
    pub fn refetch(&self) {
        self.ask.update(|asked| *asked += 1);
    }

    /// What was read last, as an accessor (`Option<T>`).
    pub fn value(&self) -> Accessor<Option<T>> {
        self.value
    }
}
