//! An element's children: those built once (any components), and those
//! that follow a list ([`Accessor::el_each`]), one for each item, told apart by what
//! the item says it is ([`Keyed`]).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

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
    /// Children that follow this list: one for each item, built by `row`
    /// once, when an item with its key first comes. The row reads its item
    /// through the accessor it is given, which gives the item with that
    /// key as the list has it now: a row whose item changes is told so,
    /// and one whose item is the same as before is not.
    pub fn el_each<C: Component + 'static>(
        self,
        row: impl Fn(Accessor<T>) -> C + 'static,
    ) -> Each<T, C> {
        Each {
            items: self,
            row: Box::new(row),
        }
    }
}

/// Children that follow a list ([`Accessor::el_each`]).
pub struct Each<T: 'static, C: 'static> {
    items: Accessor<Vec<T>>,
    row: Box<dyn Fn(Accessor<T>) -> C>,
}

/// A row of a list, as it is kept between its runs.
struct Row<K, T: 'static> {
    key: K,
    element: El,
    owner: Owner,
    item: Accessor<T>,
    set: Setter<T>,
}

/// What a run of a list did: its rows' elements in order, those built,
/// and whether any kept moved.
pub(crate) struct Ran {
    pub order: Vec<El>,
    pub built: Vec<El>,
    pub gone: Vec<El>,
    pub moved: bool,
}

impl<T, C> Each<T, C>
where
    T: Keyed + PartialEq + Clone + 'static,
    C: Component + 'static,
{
    /// Builds and keeps the rows as the list changes, and has `put` put
    /// them in place after each run.
    pub(crate) fn follow(self, mut put: impl FnMut(Ran) + 'static) {
        let Each { items, row } = self;
        let outer = Owner::current().expect("an owner");
        Effect::new(move |before: Option<Vec<Row<T::Key, T>>>| {
            let before = before.unwrap_or_default();
            let kept_before: Vec<El> = before.iter().map(|row| row.element).collect();
            let mut old: HashMap<T::Key, Row<T::Key, T>> = (before.into_iter())
                .map(|row| (row.key.clone(), row))
                .collect();
            let mut next = Vec::new();
            let mut built = Vec::new();
            items.with(|items| {
                for item in items {
                    let key = item.key();
                    let kept = old.remove(&key).inspect(|kept| {
                        // (Told only where it is not the same.)
                        if kept.item.with_untracked(|was| was != item) {
                            kept.set.set(item.clone());
                        }
                    });
                    next.push(kept.unwrap_or_else(|| {
                        // The row's own effects belong to the row, and
                        // what it reads as it is built is not what the
                        // list depends on.
                        let owner = outer.child();
                        let (element, (read, set)) = owner.with(|| {
                            let (read, set) = signal(item.clone());
                            (untrack(|| row(read).view()), (read, set))
                        });
                        built.push(element);
                        Row {
                            key,
                            element,
                            owner,
                            item: read,
                            set,
                        }
                    }));
                }
            });
            let order: Vec<El> = next.iter().map(|row| row.element).collect();
            // The elements that stay, in the order they were in and are in
            // now.
            let stayed = |elements: &[El], other: &[El]| -> Vec<El> {
                let other: HashSet<El> = other.iter().copied().collect();
                (elements.iter().copied())
                    .filter(|element| other.contains(element))
                    .collect()
            };
            let moved = stayed(&kept_before, &order) != stayed(&order, &kept_before);
            let gone = (old.into_values())
                .map(|row| {
                    row.owner.cleanup();
                    row.element
                })
                .collect();
            put(Ran {
                order,
                built,
                gone,
                moved,
            });
            next
        });
    }
}
