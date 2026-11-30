//! What a component reads of a prop ([`Accessor`]).

use reactive_graph::computed::Memo;
use reactive_graph::owner::LocalStorage;
use reactive_graph::signal::{ReadSignal, RwSignal};
use reactive_graph::traits::{Get, GetUntracked, With, WithUntracked};
use reactive_graph::wrappers::read::Signal;

/// What a component reads of a prop: a value, or one that changes -- a
/// signal's reading half, a memo, or a closure that reads signals, which
/// is read again as they change. It is made from any of them with
/// `.into()`, and read as a signal is (`get`, `with`, and the same
/// untracked). The name is Solid's.
pub struct Accessor<T: 'static>(Signal<T, LocalStorage>);

impl<T: 'static> Clone for Accessor<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Accessor<T> {}

impl<T: 'static> Accessor<T> {
    /// A value that does not change.
    pub fn value(value: T) -> Self {
        Self(Signal::stored_local(value))
    }

    /// The value, tracked.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.0.get()
    }

    /// The value, not tracked.
    pub fn get_untracked(&self) -> T
    where
        T: Clone,
    {
        self.0.get_untracked()
    }

    /// What `read` makes of the value, tracked.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.0.with(read)
    }

    /// What `read` makes of the value, not tracked.
    pub fn with_untracked<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.0.with_untracked(read)
    }
}

impl<T: 'static, F: Fn() -> T + 'static> From<F> for Accessor<T> {
    fn from(read: F) -> Self {
        Self(Signal::derive_local(read))
    }
}

impl<T: Clone + Send + Sync + 'static> From<ReadSignal<T>> for Accessor<T> {
    fn from(signal: ReadSignal<T>) -> Self {
        Self(Signal::derive_local(move || signal.get()))
    }
}

impl<T: 'static> From<ReadSignal<T, LocalStorage>> for Accessor<T> {
    fn from(signal: ReadSignal<T, LocalStorage>) -> Self {
        Self(signal.into())
    }
}

impl<T: Clone + Send + Sync + 'static> From<RwSignal<T>> for Accessor<T> {
    fn from(signal: RwSignal<T>) -> Self {
        Self(Signal::derive_local(move || signal.get()))
    }
}

impl<T: Clone + Send + Sync + 'static> From<Memo<T>> for Accessor<T> {
    fn from(memo: Memo<T>) -> Self {
        Self(Signal::derive_local(move || memo.get()))
    }
}

impl<T: Clone + Send + Sync + 'static> From<Signal<T>> for Accessor<T> {
    fn from(signal: Signal<T>) -> Self {
        Self(Signal::derive_local(move || signal.get()))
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
