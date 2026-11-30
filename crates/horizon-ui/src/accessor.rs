//! What a component reads of a prop ([`Accessor`]).

use reactive_graph::computed::Memo;
use reactive_graph::graph::untrack;
use reactive_graph::owner::{LocalStorage, StoredValue};
use reactive_graph::signal::ReadSignal;
use reactive_graph::traits::{Get, WithValue};

/// What a component reads of a prop: a function that gives the value as
/// it is now -- one that reads a signal, a memo or other signals, and so
/// gives what they give as they change, or one that gives a value that
/// does not change. It is made from any of them with `.into()`, and read
/// with `get` and `with` (tracked: whatever reads it runs again as what
/// it reads changes) and the same untracked. Nothing is kept of a value
/// read: each read calls the function again. The name is Solid's, whose
/// accessor is such a function.
pub struct Accessor<T: 'static>(StoredValue<Box<dyn Fn() -> T>, LocalStorage>);

impl<T: 'static> Clone for Accessor<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Accessor<T> {}

impl<T: 'static> Accessor<T> {
    /// A value that does not change.
    pub fn value(value: T) -> Self
    where
        T: Clone,
    {
        Self::from(move || value.clone())
    }

    /// The value, tracked.
    pub fn get(&self) -> T {
        self.0.with_value(|read| read())
    }

    /// The value, not tracked.
    pub fn get_untracked(&self) -> T {
        untrack(|| self.get())
    }

    /// What `read` makes of the value, tracked.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.get())
    }

    /// What `read` makes of the value, not tracked.
    pub fn with_untracked<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.get_untracked())
    }
}

impl<T: 'static, F: Fn() -> T + 'static> From<F> for Accessor<T> {
    fn from(read: F) -> Self {
        Self(StoredValue::new_local(Box::new(read)))
    }
}

impl<T: Clone + Send + Sync + 'static> From<ReadSignal<T>> for Accessor<T> {
    fn from(signal: ReadSignal<T>) -> Self {
        Self::from(move || signal.get())
    }
}

impl<T: Clone + 'static> From<ReadSignal<T, LocalStorage>> for Accessor<T> {
    fn from(signal: ReadSignal<T, LocalStorage>) -> Self {
        Self::from(move || signal.get())
    }
}

impl<T: Clone + Send + Sync + 'static> From<Memo<T>> for Accessor<T> {
    fn from(memo: Memo<T>) -> Self {
        Self::from(move || memo.get())
    }
}

impl From<String> for Accessor<String> {
    fn from(value: String) -> Self {
        Self::value(value)
    }
}

impl From<&str> for Accessor<String> {
    fn from(value: &str) -> Self {
        Self::value(value.to_string())
    }
}

impl From<bool> for Accessor<bool> {
    fn from(value: bool) -> Self {
        Self::value(value)
    }
}

#[cfg(test)]
mod tests {
    use reactive_graph::computed::Memo;
    use reactive_graph::owner::Owner;
    use reactive_graph::signal::signal;
    use reactive_graph::traits::{Get, Set};

    use super::Accessor;

    #[test]
    fn an_accessor_reads_a_value_a_signal_a_memo_or_a_closure() {
        let owner = Owner::new();
        owner.set();
        let (count, set_count) = signal(1);
        let fixed: Accessor<String> = "fixed".into();
        let read: Accessor<i32> = count.into();
        let doubled: Accessor<i32> = Memo::new(move |_| count.get() * 2).into();
        let tripled: Accessor<i32> = (move || count.get() * 3).into();
        assert_eq!(fixed.get(), "fixed");
        assert_eq!((read.get(), doubled.get(), tripled.get()), (1, 2, 3));
        set_count.set(2);
        assert_eq!((read.get(), doubled.get(), tripled.get()), (2, 4, 6));
        assert_eq!(fixed.with(String::len), 5);
    }
}
