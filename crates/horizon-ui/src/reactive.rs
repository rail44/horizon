//! What a view holds and reads, and what it does as that changes: a value
//! held as a pair ([`signal`]: an [`Accessor`] that reads it and a
//! [`Setter`] that writes it), a value derived from others ([`memo`]),
//! work done as what it reads changes ([`effect`]), what happens once
//! ([`Callback`]), and the owner things are made under and let go of with
//! ([`Owner`], [`on_cleanup`]). After Solid's: an accessor is what every
//! changing value is read through.
//!
//! The reactive graph under them -- what reads what, when work runs, what
//! is let go of -- is `reactive_graph`'s, which no view names.

use reactive_graph::callback::{Callable, UnsyncCallback};
use reactive_graph::computed::Memo;
use reactive_graph::effect::Effect;
use reactive_graph::owner::{LocalStorage, StoredValue};
use reactive_graph::signal::{WriteSignal, signal_local};
use reactive_graph::traits::{Set, Update, UpdateValue, With, WithValue};

pub use reactive_graph::owner::Owner;

/// Reads a value: one held ([`signal`]), derived ([`memo`]), made by a
/// function from others, or one that does not change. Made from a value
/// or a function with `.into()` ([`Accessor::value`] for any value), and
/// read with `get` and `with`: tracked, so that whatever reads it runs
/// again as it changes; and the same untracked. One that does not change
/// is read as it is kept, with nothing tracked; one held or derived is
/// read where it is kept; one a function makes is made again at each
/// read. The name is Solid's.
pub struct Accessor<T: 'static>(Form<T>);

/// What an accessor is: a value that does not change, or how a value that
/// can is given.
enum Form<T: 'static> {
    Fixed(StoredValue<T, LocalStorage>),
    Read(StoredValue<Box<Visit<T>>, LocalStorage>),
}

/// How an accessor gives its value: to what reads it, by reference.
type Visit<T> = dyn Fn(&mut dyn FnMut(&T));

impl<T: 'static> Clone for Accessor<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Accessor<T> {}

impl<T: 'static> Clone for Form<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Form<T> {}

impl<T: 'static> Accessor<T> {
    pub(crate) fn visiting(visit: impl Fn(&mut dyn FnMut(&T)) + 'static) -> Self {
        Self(Form::Read(StoredValue::new_local(Box::new(visit))))
    }

    /// A value that does not change.
    pub fn value(value: T) -> Self {
        Self(Form::Fixed(StoredValue::new_local(value)))
    }

    /// Whether the value does not change: what reads it need not follow
    /// it.
    pub fn is_fixed(&self) -> bool {
        matches!(self.0, Form::Fixed(_))
    }

    /// What `read` makes of the value, if it is still there (what made it
    /// may have been let go of).
    pub fn try_with<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        match self.0 {
            Form::Fixed(value) => value.try_with_value(read),
            Form::Read(visit) => {
                let mut read = Some(read);
                let mut made = None;
                visit.try_with_value(|visit| {
                    visit(&mut |value| {
                        if let Some(read) = read.take() {
                            made = Some(read(value));
                        }
                    })
                })?;
                made
            }
        }
    }

    /// What `read` makes of the value, tracked.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.try_with(read).expect("an accessor gives its value")
    }

    /// What `read` makes of the value, not tracked.
    pub fn with_untracked<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        untrack(|| self.with(read))
    }

    /// What `read` makes of the value, not tracked, if it is still there
    /// (what made it may have been let go of).
    pub fn try_with_untracked<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        untrack(|| self.try_with(read))
    }

    /// Tracked, as a read is, with nothing read: whatever does this runs
    /// again as the value changes.
    pub fn track(&self) {
        self.with(|_| ());
    }

    /// The value, tracked.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }

    /// The value, not tracked.
    pub fn get_untracked(&self) -> T
    where
        T: Clone,
    {
        self.with_untracked(T::clone)
    }

    /// The value, not tracked, if it is still there.
    pub fn try_get_untracked(&self) -> Option<T>
    where
        T: Clone,
    {
        self.try_with_untracked(T::clone)
    }
}

impl<T: 'static, F: Fn() -> T + 'static> From<F> for Accessor<T> {
    fn from(make: F) -> Self {
        Self::visiting(move |read| read(&make()))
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

impl<T: 'static> From<Vec<T>> for Accessor<Vec<T>> {
    fn from(value: Vec<T>) -> Self {
        Self::value(value)
    }
}

impl From<bool> for Accessor<bool> {
    fn from(value: bool) -> Self {
        Self::value(value)
    }
}

/// Writes a value held ([`signal`]): whatever reads it runs again.
pub struct Setter<T: 'static>(WriteSignal<T, LocalStorage>);

impl<T: 'static> Clone for Setter<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Setter<T> {}

impl<T: 'static> Setter<T> {
    pub fn set(&self, value: T) {
        self.0.set(value);
    }

    /// Changes the value in place.
    pub fn update(&self, change: impl FnOnce(&mut T)) {
        self.0.update(change);
    }

    /// Changes the value in place if it is still held, and what `change`
    /// gave if it was.
    pub fn try_update<R>(&self, change: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.0.try_update(change)
    }

    /// Sets the value if it is still held: whether it was (what made it
    /// may have been let go of, a pane closed).
    pub fn try_set(&self, value: T) -> bool {
        self.0.try_set(value).is_none()
    }
}

/// A value held, as the accessor that reads it and the setter that writes
/// it: the one handed to whatever reads it, the other kept.
pub fn signal<T: 'static>(value: T) -> (Accessor<T>, Setter<T>) {
    let (read, write) = signal_local(value);
    (
        Accessor::visiting(move |visit| read.with(|value| visit(value))),
        Setter(write),
    )
}

/// A value derived from others: `derive` runs again as what it reads
/// changes, given the value it made before, and whatever reads the memo
/// runs again only where the value is not the same. (Kept where values
/// that cross threads are, as the graph under it keeps them: the value
/// and `derive` cross threads.)
pub fn memo<T>(derive: impl Fn(Option<&T>) -> T + Send + Sync + 'static) -> Accessor<T>
where
    T: PartialEq + Send + Sync + 'static,
{
    let memo = Memo::new(derive);
    Accessor::visiting(move |visit| memo.with(|value| visit(value)))
}

/// Work done once now and again as what it reads changes, given what it
/// gave before: what reaches outside the views -- an element told
/// something, the host asked, a file watched. A value derived from others
/// is a [`memo`], not a signal an effect writes.
pub fn effect<R: 'static>(work: impl FnMut(Option<R>) -> R + 'static) {
    Effect::new(work);
}

/// Has `cleanup` run as the owner things are made under now lets go of
/// them: what was made beside them that is not the graph's (a handle,
/// an entry in a table) goes with them. Of this thread: it may hold what
/// does not cross threads.
pub fn on_cleanup(cleanup: impl FnOnce() + 'static) {
    let held: StoredValue<Option<Box<dyn FnOnce()>>, LocalStorage> =
        StoredValue::new_local(Some(Box::new(cleanup)));
    reactive_graph::owner::on_cleanup(move || {
        if let Some(Some(cleanup)) = held.try_update_value(Option::take) {
            cleanup();
        }
    });
}

/// What `read` makes, with what it reads not tracked.
pub fn untrack<R>(read: impl FnOnce() -> R) -> R {
    reactive_graph::graph::untrack(read)
}

/// What happens once (a press, a value chosen), as a prop: told with
/// `run`.
pub struct Callback<In: 'static, Out: 'static = ()>(UnsyncCallback<In, Out>);

impl<In: 'static, Out: 'static> Clone for Callback<In, Out> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<In: 'static, Out: 'static> Copy for Callback<In, Out> {}

impl<In: 'static, Out: 'static> std::fmt::Debug for Callback<In, Out> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Callback")
    }
}

impl<In: 'static, Out: 'static> Callback<In, Out> {
    pub fn new(told: impl Fn(In) -> Out + 'static) -> Self {
        Self(UnsyncCallback::new(told))
    }

    pub fn run(&self, input: In) -> Out {
        self.0.run(input)
    }
}

/// A value kept beside what a view makes, that nothing reads as it
/// changes: let go of with the owner it was made under.
pub struct Stored<T: 'static>(StoredValue<T, LocalStorage>);

impl<T: 'static> Clone for Stored<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for Stored<T> {}

impl<T: 'static> Stored<T> {
    pub fn new(value: T) -> Self {
        Self(StoredValue::new_local(value))
    }

    /// What `read` makes of the value.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.0.with_value(read)
    }

    /// What `read` makes of the value, if it is still kept.
    pub fn try_with<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        self.0.try_with_value(read)
    }
}

#[cfg(test)]
mod tests {
    use super::{Accessor, Owner, memo, signal};

    #[test]
    fn what_is_let_go_of_with_an_owner_need_not_cross_threads() {
        let owner = Owner::new();
        let gone = std::rc::Rc::new(std::cell::Cell::new(false));
        let noted = gone.clone();
        owner.with(|| super::on_cleanup(move || noted.set(true)));
        assert!(!gone.get());
        owner.cleanup();
        assert!(gone.get());
    }

    #[test]
    fn an_accessor_reads_a_value_a_signal_a_memo_or_a_function() {
        let owner = Owner::new();
        owner.set();
        let (count, set_count) = signal(1);
        let fixed: Accessor<String> = "fixed".into();
        let doubled = memo(move |_| count.get() * 2);
        let tripled: Accessor<i32> = (move || count.get() * 3).into();
        assert_eq!(fixed.get(), "fixed");
        assert_eq!((count.get(), doubled.get(), tripled.get()), (1, 2, 3));
        set_count.set(2);
        assert_eq!((count.get(), doubled.get(), tripled.get()), (2, 4, 6));
        assert_eq!(fixed.with(String::len), 5);
    }
}
