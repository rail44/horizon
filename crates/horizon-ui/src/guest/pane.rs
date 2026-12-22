//! The panes a plugin's views are shown in: a pane's state as WAVE text
//! (the form the host keeps it in), the mount that makes a view on that
//! state, and showing a view of the plugin's beside or in place of
//! another.

use reactive_graph::effect::Effect;

use super::bindings;
use super::{El, id, mount};
use crate::reactive::{Accessor, Setter};

/// A value as WAVE text, the form the host keeps a pane's state in: the
/// plugin macro writes it for a pane's `State`.
pub trait Wave {
    fn wave(&self, into: &mut String);
}

/// The state of one of the plugin's views of a pane, which says which:
/// the plugin macro writes it for each view's `State`.
pub trait Shown: Wave {
    /// The view's name among the plugin's: its module's, kebab-case.
    const VIEW: &'static str;
}

/// `text` as a WAVE string.
pub fn wave_string(text: &str) -> String {
    let mut written = String::with_capacity(text.len() + 2);
    written.push('"');
    for character in text.chars() {
        match character {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            character if character.is_control() => {
                written.push_str(&format!("\\u{{{:x}}}", character as u32));
            }
            character => written.push(character),
        }
    }
    written.push('"');
    written
}

impl Wave for String {
    fn wave(&self, into: &mut String) {
        into.push_str(&wave_string(self));
    }
}

impl Wave for bool {
    fn wave(&self, into: &mut String) {
        into.push_str(if *self { "true" } else { "false" });
    }
}

macro_rules! wave_as_written {
    ($($number:ty),*) => {
        $(
            impl Wave for $number {
                fn wave(&self, into: &mut String) {
                    into.push_str(&self.to_string());
                }
            }
        )*
    };
}

wave_as_written!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);

impl<T: Wave> Wave for Option<T> {
    fn wave(&self, into: &mut String) {
        match self {
            Some(value) => {
                into.push_str("some(");
                value.wave(into);
                into.push(')');
            }
            None => into.push_str("none"),
        }
    }
}

impl<T: Wave> Wave for Vec<T> {
    fn wave(&self, into: &mut String) {
        into.push('[');
        for (index, value) in self.iter().enumerate() {
            if index > 0 {
                into.push_str(", ");
            }
            value.wave(into);
        }
        into.push(']');
    }
}

/// Mounts the view a pane's `mount` makes on the state the pane kept (the
/// plugin macro's): the state as a signal, which goes back to the host as
/// it is written.
#[doc(hidden)]
pub fn mount_pane<S>(
    kept: Option<S>,
    make: impl FnOnce(Accessor<Option<S>>, Setter<Option<S>>) -> El,
) -> u64
where
    S: Wave + 'static,
{
    mount(move || {
        let root = ViewRoot::provided();
        let (state, set_state) = crate::reactive::signal(kept);
        let mounted = make(state, set_state);
        let view = id(mounted);
        root.0.store(view, std::sync::atomic::Ordering::Relaxed);
        // (Not as it starts: the host mounted it on that.)
        Effect::new(move |was: Option<Option<String>>| {
            let now = state.with(|state| {
                state.as_ref().map(|state| {
                    let mut written = String::new();
                    state.wave(&mut written);
                    written
                })
            });
            if let (Some(was), Some(written)) = (&was, &now)
                && was.as_ref() != Some(written)
            {
                bindings::horizon::ui::pane::set_state(view, written);
            }
            now
        });
        Some(mounted)
    })
    .unwrap_or_default()
}

/// [`mount_pane`] for a pane that keeps no state.
#[doc(hidden)]
pub fn mount_stateless(make: impl FnOnce() -> El) -> u64 {
    mount(move || {
        let root = ViewRoot::provided();
        let mounted = make();
        root.0
            .store(id(mounted), std::sync::atomic::Ordering::Relaxed);
        Some(mounted)
    })
    .unwrap_or_default()
}

/// The root of the view of a pane being made, for what is made under it:
/// which view asks, when it asks the host something of itself.
#[derive(Clone)]
struct ViewRoot(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl ViewRoot {
    /// One for the view about to be made, under the owner it is made
    /// under; its root is said once it is made.
    fn provided() -> Self {
        let root = Self(Default::default());
        reactive_graph::owner::provide_context(root.clone());
        root
    }

    /// The root of the view whose work this is, if it is one's.
    fn asking() -> Option<u64> {
        let root = reactive_graph::owner::use_context::<Self>()?;
        Some(root.0.load(std::sync::atomic::Ordering::Relaxed)).filter(|root| *root != 0)
    }
}

/// Where [`show`] shows a view.
pub use bindings::horizon::ui::pane::Place;

/// Shows the plugin's view `state` is the state of, on it, where `place`
/// says: beside the view this is the work of (`Place::Beside`) -- in the
/// pane its tab has of that view, made again on `state`, else in a split
/// of its pane -- in its place (`Place::Here`), or in a new tab. It takes
/// the keys, but with `Place::Aside`: beside, too, where the view this is
/// the work of is shown now, and nowhere else. Work of no view's (a handler, a job) is the work of the pane the keys are in.
pub fn show<S: Shown>(state: &S, place: Place) {
    let mut written = String::new();
    state.wave(&mut written);
    bindings::horizon::ui::pane::show(ViewRoot::asking(), S::VIEW, &written, place);
}

/// [`show`], of the plugin's view named `view` (its module's name,
/// kebab-case), one whose panes keep nothing.
pub fn show_stateless(view: &str, place: Place) {
    bindings::horizon::ui::pane::show(ViewRoot::asking(), view, "", place);
}
