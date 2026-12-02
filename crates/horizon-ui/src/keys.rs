//! The keys a view takes, each with what it does: what an element hears
//! (`keydown`) and what the bar at the bottom of the window says while
//! the focus is in the element (board #84), written once -- or followed,
//! where they are given as a function, as what the element's state says
//! they do changes. The element
//! keeps them in an attribute ([`ATTRIBUTE`]), so the shell reads a
//! plugin's view's keys out of the document as it reads its own.
//!
//! A key that is a character with no modifier but Shift is typed, not
//! pressed, where the focus is in a text field: it is not heard there,
//! and the bar leaves out a group of keys that has one. An element that
//! takes every key ([`El::keys_alone`], a dialog) is the last the bar
//! reads, and the first of the keys spelled the same is the one it says.

use std::cell::RefCell;
use std::rc::Rc;

use blitz_traits::events::{DomEvent, DomEventData};
use reactive_graph::effect::Effect;

use crate::value::{Given, Value};
use crate::{Chord, El, prevent_default, stop_propagation};

/// The attribute an element keeps its keys in: a line a key, its spelling,
/// what it does, and whether it is typed (`1`) or not (`0`), a tab
/// between them.
pub const ATTRIBUTE: &str = "data-keys";

/// The attribute an element that takes every key has.
pub const ALONE: &str = "data-keys-alone";

type Run = Rc<dyn Fn() -> bool>;

/// A key a view takes, or keys that do one thing between them (`hjkl`,
/// `↑/↓`), and what it does in a few words.
pub struct Key {
    spelled: String,
    label: String,
    bound: Vec<(Chord, Run)>,
    /// Whether the bar says it.
    said: bool,
}

impl Key {
    /// The key `chord` (`j`, `enter`, `ctrl+shift+c`), spelled as it is
    /// written, doing `label` by `run`.
    pub fn new(chord: &str, label: &str, run: impl Fn() + 'static) -> Self {
        Self::when(chord, label, move || {
            run();
            true
        })
    }

    /// [`Key::new`], with `run` saying whether it took the key: one it
    /// did not take goes on to what is around the element.
    pub fn when(chord: &str, label: &str, run: impl Fn() -> bool + 'static) -> Self {
        Self::group(chord, label).bind_when(chord, run)
    }

    /// Keys spelled `spelled` that do `label` between them, each bound
    /// after ([`Key::bind`]).
    pub fn group(spelled: &str, label: &str) -> Self {
        Self {
            spelled: spelled.to_string(),
            label: label.to_string(),
            bound: Vec::new(),
            said: true,
        }
    }

    /// The key, taken as it is, but not said in the bar: one that goes
    /// without saying where it is taken (Enter on a button).
    pub fn hidden(mut self) -> Self {
        self.said = false;
        self
    }

    /// One of the group's keys, `chord`, and what it does.
    pub fn bind(self, chord: &str, run: impl Fn() + 'static) -> Self {
        self.bind_when(chord, move || {
            run();
            true
        })
    }

    /// [`Key::bind`], with `run` saying whether it took the key.
    pub fn bind_when(mut self, chord: &str, run: impl Fn() -> bool + 'static) -> Self {
        let chord = Chord::parse(chord).unwrap_or_else(|| panic!("{chord:?} is not a chord"));
        self.bound.push((chord, Rc::new(run)));
        self
    }

    /// Whether one of its keys is typed in a text field.
    fn typed(&self) -> bool {
        self.bound.iter().any(|(chord, _)| chord.typed())
    }
}

/// Keys as they are: written once.
impl Value<Vec<Key>> for Vec<Key> {
    fn value(self) -> Given<Vec<Key>> {
        Given::Fixed(self)
    }
}

/// Keys as a function gives them: followed, the bar and what is heard
/// changing with what it reads.
impl<F> Value<Vec<Key>> for F
where
    F: Fn() -> Vec<Key> + 'static,
{
    fn value(self) -> Given<Vec<Key>> {
        Given::Read(Box::new(self))
    }
}

/// A key an element keeps, as the bar reads it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Kept {
    pub spelled: String,
    pub label: String,
    /// Typed, not pressed, in a text field.
    pub typed: bool,
}

/// A key kept is what it is: another is another hint.
impl crate::Keyed for Kept {
    type Key = Self;

    fn key(&self) -> Self {
        self.clone()
    }
}

/// What a bar says of the keys of the elements the focus is in, kept as
/// they keep them (`focused`, from the one with the focus outwards: each
/// one's [`ATTRIBUTE`], and whether it takes every key), where the focus
/// is in a text field or not: each element's in its order, up to one
/// that takes every key; in a text field, none of a group that is typed
/// there; of keys spelled the same, the first.
pub fn said(focused: &[(String, bool)], typing: bool) -> Vec<Kept> {
    let mut keys: Vec<Kept> = Vec::new();
    for (attribute, alone) in focused {
        for key in kept(attribute) {
            let spelled = keys.iter().any(|was| was.spelled == key.spelled);
            if !(typing && key.typed) && !spelled {
                keys.push(key);
            }
        }
        if *alone {
            break;
        }
    }
    keys
}

/// Keys as an element keeps them in [`ATTRIBUTE`]: for one that hears
/// them some other way and says them all the same.
pub fn written(keys: &[Kept]) -> String {
    (keys.iter())
        .map(|key| {
            let typed = if key.typed { "1" } else { "0" };
            format!("{}\t{}\t{typed}", key.spelled, key.label)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The keys an element keeps in [`ATTRIBUTE`], in their order.
pub fn kept(attribute: &str) -> Vec<Kept> {
    (attribute.lines())
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Kept {
                spelled: fields.next()?.to_string(),
                label: fields.next()?.to_string(),
                typed: fields.next()? == "1",
            })
        })
        .collect()
}

impl El {
    /// The keys this element takes while the focus is in it, the most
    /// wanted first: the bar leaves out the last where they do not fit.
    /// Given as a function, they follow what it reads (what a key does
    /// changing with the view's state). Once an element.
    pub fn keys(self, keys: impl Value<Vec<Key>>) -> Self {
        self.keys_with(keys, false)
    }

    /// [`El::keys`] for an element that takes every key while the focus is
    /// in it, as a dialog does, or a field whose keys are its own: what is
    /// behind it hears none, and the bar says none of what is behind it
    /// takes. A key it does not take does what it would (a character
    /// typed into a field).
    pub fn keys_alone(self, keys: impl Value<Vec<Key>>) -> Self {
        self.attr(ALONE, "").keys_with(keys, true)
    }

    fn keys_with(self, keys: impl Value<Vec<Key>>, alone: bool) -> Self {
        // What the element hears now, and what the bar says of it.
        let bound: Rc<RefCell<Vec<(Chord, Run)>>> = Rc::default();
        let held = bound.clone();
        let take = move |keys: Vec<Key>| {
            let said: Vec<Kept> = (keys.iter())
                .filter(|key| key.said)
                .map(|key| Kept {
                    spelled: key.spelled.clone(),
                    label: key.label.clone(),
                    typed: key.typed(),
                })
                .collect();
            *held.borrow_mut() = (keys.into_iter()).flat_map(|key| key.bound).collect();
            self.attr(ATTRIBUTE, written(&said));
        };
        match keys.value() {
            Given::Fixed(keys) => take(keys),
            Given::Read(read) => {
                Effect::new(move |_| take(read()));
            }
        }
        self.on("keydown", move |event: &DomEvent| {
            let DomEventData::KeyDown(pressed) = &event.data else {
                return;
            };
            if pressed.is_composing {
                return;
            }
            // (Taken out before it runs: what it does may change the
            // keys.)
            let found = (bound.borrow().iter())
                .filter(|(chord, _)| chord.matches(pressed))
                .find(|(chord, _)| !(chord.typed() && crate::is_text_field(event.target)))
                .map(|(_, run)| run.clone());
            let taken = found.is_some_and(|run| run());
            if taken {
                prevent_default();
            }
            if taken || alone {
                stop_propagation();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Kept, kept};

    #[test]
    fn an_elements_keys_are_read_back_in_their_order() {
        let read = kept("j/k\tmove\t1\nenter\tgo to\t0\nnot a key");
        assert_eq!(
            read,
            [
                Kept {
                    spelled: "j/k".into(),
                    label: "move".into(),
                    typed: true,
                },
                Kept {
                    spelled: "enter".into(),
                    label: "go to".into(),
                    typed: false,
                },
            ]
        );
    }
}
