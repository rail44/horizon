//! A component: what a view is made of, and what a view is.
//!
//! A component is a struct of what it is given (its props) that builds
//! its element once, by value: `view` takes the props and they are gone.
//! What a component shows -- a text, a list, a value, a state, a tone that
//! follows what it is of -- is an [`Accessor`](crate::Accessor) prop,
//! which the component reads and never writes: a value that does not
//! change made with `.into()` (or [`Accessor::value`](crate::Accessor::value)),
//! or a signal's reading half or a memo, which are accessors, or one made
//! with `.into()` from a closure that reads them. What a component is --
//! its kind, its size, the keys it takes, the elements it is made of and
//! whether a part of it is there -- is a plain value, as it is made. What
//! the component would change -- a value chosen, a field typed in -- it
//! tells through a [`Callback`] prop, as it does what happens once (a
//! press); whoever placed it changes what it holds, and the component
//! follows. What only the person using it changes and nothing else reads
//! -- whether a list it opens is open, what the keys are on in it -- the
//! component holds itself. What holds a value makes it as a pair (`signal()`):
//! the half that reads is what it hands down, the half that writes
//! ([`Setter`](crate::Setter)) it keeps.
//!
//! ```ignore
//! parent.child(Button { label: "Save".into(), kind: ButtonKind::Primary, ..Default::default() })
//! ```
//!
//! What whoever places a component can do to its element is give it a
//! class of their own, for where it sits ([`Component::class`]). The rest
//! is the component's to offer, as props. `view` is the way to the
//! element itself, for what a component does not offer.
//!
//! An element is the component that is itself.

use crate::El;
use crate::value::{ClassList, Value};

/// See the module's documentation.
pub trait Component {
    /// Builds the component's element from its props.
    fn view(self) -> El;

    /// Builds the component with classes of whoever places it on its
    /// element: where it sits among what is beside it.
    fn class(self, classes: impl Value<ClassList>) -> El
    where
        Self: Sized,
    {
        self.view().class(classes)
    }
}

impl Component for El {
    fn view(self) -> El {
        self
    }
}
