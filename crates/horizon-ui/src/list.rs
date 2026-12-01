//! An element's children: those built once (any components), and those
//! that follow a list of elements (an `Accessor<Vec<El>>`). What is made
//! once for each item of a list, and kept while the item is there, is
//! [`Accessor::map_keyed`]'s, the items told apart by what they say they
//! are ([`Keyed`]): an element for each, as children, or any other value.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use reactive_graph::effect::Effect;
use reactive_graph::graph::untrack;
use reactive_graph::owner::Owner;

use crate::El;
use crate::component::Component;
use crate::reactive::{Accessor, Setter, signal};

/// What an item of a list is, whatever it holds: an item with the same
/// key as one before is that one, changed or not, and keeps its element.
pub trait Keyed {
    type Key: Eq + Hash + Clone + 'static;

    fn key(&self) -> Self::Key;
}

/// A value that is what it is: its key is itself.
macro_rules! keyed_by_itself {
    ($($kind:ty),*) => {
        $(
            impl Keyed for $kind {
                type Key = $kind;

                fn key(&self) -> $kind {
                    self.clone()
                }
            }
        )*
    };
}

keyed_by_itself!(
    (),
    bool,
    char,
    u8,
    u16,
    u32,
    u64,
    usize,
    i8,
    i16,
    i32,
    i64,
    isize,
    String,
    &'static str
);

impl<T: Keyed> Keyed for Option<T> {
    type Key = Option<T::Key>;

    fn key(&self) -> Self::Key {
        self.as_ref().map(Keyed::key)
    }
}

impl<A: Keyed, B: Keyed> Keyed for (A, B) {
    type Key = (A::Key, B::Key);

    fn key(&self) -> Self::Key {
        (self.0.key(), self.1.key())
    }
}

impl<A: Keyed, B: Keyed, C: Keyed> Keyed for (A, B, C) {
    type Key = (A::Key, B::Key, C::Key);

    fn key(&self) -> Self::Key {
        (self.0.key(), self.1.key(), self.2.key())
    }
}

impl<T: Keyed> Keyed for Vec<T> {
    type Key = Vec<T::Key>;

    fn key(&self) -> Self::Key {
        self.iter().map(Keyed::key).collect()
    }
}

/// A module's class is its name (a name is one sheet's alone).
impl Keyed for crate::Class {
    type Key = &'static str;

    fn key(&self) -> &'static str {
        self.name()
    }
}

/// An element's children, as it is given them ([`El::children`]).
pub trait Children {
    fn put(self, parent: El);
}

/// Components, each built once, in order.
impl<I> Children for I
where
    I: IntoIterator,
    I::Item: Component,
{
    fn put(self, parent: El) {
        for child in self {
            parent.child(child);
        }
    }
}

impl<T> Accessor<Vec<T>>
where
    T: Keyed + PartialEq + Clone + 'static,
{
    /// What `make` makes of each item, in the list's order: made once,
    /// when an item with its key first comes, and let go of, with all it
    /// made and holds, when no item has that key. `make` reads its item
    /// through the accessor it is given, which gives the item with that
    /// key as the list has it now: one whose item changes is told so, and
    /// one whose item is the same as before is not. After Solid's
    /// `mapArray`.
    ///
    /// An element for each item, as children:
    ///
    /// ```ignore
    /// list.children(items.map_keyed(|item| row(item)))
    /// ```
    pub fn map_keyed<C: Clone + 'static>(
        self,
        make: impl Fn(Accessor<T>) -> C + 'static,
    ) -> Accessor<Vec<C>> {
        let outer = Owner::current().expect("an owner");
        let kept: Kept<T, C> = Rc::default();
        // What was read last, for a read made while the list is being
        // gone through (by what `make` does).
        let last: Rc<RefCell<Vec<C>>> = Rc::default();
        let going_through = Rc::new(Cell::new(false));
        Accessor::visiting(move |visit| {
            if going_through.get() {
                self.track();
                visit(&*last.borrow());
                return;
            }
            going_through.set(true);
            let before = std::mem::take(&mut *kept.borrow_mut());
            let mut old: HashMap<T::Key, Made<T::Key, T, C>> = (before.into_iter())
                .map(|made| (made.key.clone(), made))
                .collect();
            let mut next = Vec::new();
            self.with(|items| {
                for item in items {
                    let key = item.key();
                    let kept = old.remove(&key).inspect(|kept| {
                        // (Told only where it is not the same.)
                        if kept.item.with_untracked(|was| was != item) {
                            kept.set.set(item.clone());
                        }
                    });
                    next.push(kept.unwrap_or_else(|| {
                        // What is made belongs to the item, and what it
                        // reads as it is made is not what the list's
                        // readers depend on.
                        let owner = outer.child();
                        let (value, (read, set)) = owner.with(|| {
                            let (read, set) = signal(item.clone());
                            (untrack(|| make(read)), (read, set))
                        });
                        Made {
                            key,
                            value,
                            owner,
                            item: read,
                            set,
                        }
                    }));
                }
            });
            for gone in old.into_values() {
                gone.owner.cleanup();
            }
            let values: Vec<C> = next.iter().map(|made| made.value.clone()).collect();
            *kept.borrow_mut() = next;
            *last.borrow_mut() = values.clone();
            going_through.set(false);
            visit(&values);
        })
    }
}

/// What a list's items made, kept between reads.
type Kept<T, C> = Rc<RefCell<Vec<Made<<T as Keyed>::Key, T, C>>>>;

/// What was made of an item of a list, as it is kept between reads.
struct Made<K, T: 'static, C> {
    key: K,
    value: C,
    owner: Owner,
    item: Accessor<T>,
    set: Setter<T>,
}

/// What a run of a list of children did: its elements in order, those
/// that came, those gone, and whether any that stayed moved.
pub(crate) struct Ran {
    pub order: Vec<El>,
    pub built: Vec<El>,
    pub gone: Vec<El>,
    pub moved: bool,
}

impl Accessor<Vec<El>> {
    /// Follows the elements as they change, and has `put` put them in
    /// place after each run.
    pub(crate) fn follow(self, mut put: impl FnMut(Ran) + 'static) {
        Effect::new(move |before: Option<Vec<El>>| {
            let before = before.unwrap_or_default();
            let order = self.get();
            let (was, now): (HashSet<El>, HashSet<El>) = (
                before.iter().copied().collect(),
                order.iter().copied().collect(),
            );
            let built = (order.iter().copied())
                .filter(|element| !was.contains(element))
                .collect();
            let gone = (before.iter().copied())
                .filter(|element| !now.contains(element))
                .collect();
            // The elements that stay, in the order they were in and are in
            // now.
            let stayed = |elements: &[El], other: &HashSet<El>| -> Vec<El> {
                (elements.iter().copied())
                    .filter(|element| other.contains(element))
                    .collect()
            };
            let moved = stayed(&before, &now) != stayed(&order, &was);
            put(Ran {
                order: order.clone(),
                built,
                gone,
                moved,
            });
            order
        });
    }
}
