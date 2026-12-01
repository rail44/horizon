//! What an element is given to show -- its text, an attribute's value, a
//! style property's, its classes: a value, written once, or one that
//! follows what a function or an accessor reads, written again as that
//! changes ([`Value`]).

use crate::Accessor;
use crate::class::{Class, Classes, Sheet};

/// What an element is given to show of `T`: a value as it is, or a
/// function or an accessor whose value is followed.
pub trait Value<T> {
    #[doc(hidden)]
    fn value(self) -> Given<T>;
}

/// A value as it is, or as a function gives it now.
#[doc(hidden)]
pub enum Given<T> {
    Fixed(T),
    Read(Box<dyn Fn() -> T>),
}

impl Value<String> for &str {
    fn value(self) -> Given<String> {
        Given::Fixed(self.to_string())
    }
}

impl Value<String> for String {
    fn value(self) -> Given<String> {
        Given::Fixed(self)
    }
}

impl Value<String> for &String {
    fn value(self) -> Given<String> {
        Given::Fixed(self.clone())
    }
}

/// An accessor's value, followed where it can change.
impl Value<String> for Accessor<String> {
    fn value(self) -> Given<String> {
        match self.is_fixed() {
            true => Given::Fixed(self.get_untracked()),
            false => Given::Read(Box::new(move || self.get())),
        }
    }
}

impl<F, R> Value<String> for F
where
    F: Fn() -> R + 'static,
    R: Into<String>,
{
    fn value(self) -> Given<String> {
        Given::Read(Box::new(move || self().into()))
    }
}

/// Classes as they were given, each with its sheet if it is a module's.
#[doc(hidden)]
pub struct ClassList(Vec<(String, Option<&'static Sheet>)>);

impl ClassList {
    fn of(classes: &impl Classes) -> Self {
        let mut list = Vec::new();
        classes.each(&mut |class, sheet| list.push((class.to_string(), sheet)));
        Self(list)
    }
}

impl Classes for ClassList {
    fn each(&self, take: &mut dyn FnMut(&str, Option<&'static Sheet>)) {
        for (class, sheet) in &self.0 {
            take(class, *sheet);
        }
    }
}

/// Classes as they are.
impl Value<ClassList> for Class {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl Value<ClassList> for &str {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl Value<ClassList> for String {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl Value<ClassList> for &String {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl<T: Classes> Value<ClassList> for Option<T> {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl<T: Classes> Value<ClassList> for Vec<T> {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl<A: Classes, B: Classes> Value<ClassList> for (A, B) {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl<A: Classes, B: Classes, C: Classes> Value<ClassList> for (A, B, C) {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

impl<T: Classes, const N: usize> Value<ClassList> for [T; N] {
    fn value(self) -> Given<ClassList> {
        Given::Fixed(ClassList::of(&self))
    }
}

/// Classes as a function gives them now.
impl<F, C> Value<ClassList> for F
where
    F: Fn() -> C + 'static,
    C: Classes,
{
    fn value(self) -> Given<ClassList> {
        Given::Read(Box::new(move || ClassList::of(&self())))
    }
}
