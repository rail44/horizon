//! A long list in a scrolling box, with only the items near what is in
//! view built as elements: the guest's, which follows what the host lays
//! out as states (`windowed.rs` beside this, the host's, whose doc says
//! how it works).
//!
//! What differs is where the reads and the writes are. The box's size and
//! scroll, each built item's size and the blanks' are followed
//! ([`El::size`], [`El::scrolled`]), and the work is an effect, run as
//! what one layout gave arrives (all of it together). An item's top is
//! the blank above's height and those of the items built before it, from
//! the top of the blank above: what the box has above that (its padding)
//! is not counted, which moves which items are built by as much, well
//! within [`OVERDRAW`]. A scroll asked for, and the blanks' heights, are
//! the page's at its next layout.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use reactive_graph::effect::Effect;
use reactive_graph::signal::signal;
use reactive_graph::traits::{Get, GetUntracked, Set, Update};

use crate::guest::{El, el};
use crate::list::Keyed;
use crate::{Accessor, Callback};

/// How far past the box's edges items are kept built, so a scroll does not
/// wait on them.
const OVERDRAW: f64 = 600.;
/// The height guessed for an item before any has been built.
const FIRST_GUESS: f64 = 120.;
/// How many items the list is first built with.
const FIRST_RANGE: usize = 8;

/// What a layout gave the work, as it last ran on it: the box's height,
/// where it is scrolled and can be, the blanks' heights and the range
/// built with its items' heights.
type Laid = (f64, f64, f64, (f64, f64), (usize, usize), Vec<Option<f64>>);

struct State<K> {
    order: Vec<K>,
    range: (usize, usize),
    /// Each built item's size as laid out.
    nodes: HashMap<K, Accessor<Option<(f64, f64)>>>,
    heights: HashMap<K, f64>,
    guess: (f64, (usize, usize)),
    blanks: (f64, f64),
    following: bool,
    seen: (f64, f64),
    anchor: Option<(K, f64)>,
    laid: Option<Laid>,
    /// Where the box was last told it is scrolled to, and how far it can
    /// be.
    told: Option<(f64, f64)>,
}

impl<K: Eq + Hash + Clone> State<K> {
    fn guess(&mut self) -> f64 {
        if self.guess.1 != self.range && !self.heights.is_empty() {
            let average = self.heights.values().sum::<f64>() / self.heights.len() as f64;
            self.guess = (average, self.range);
        }
        self.guess.0
    }

    fn height(&self, position: usize, guess: f64) -> f64 {
        (self.heights.get(&self.order[position]).copied()).unwrap_or(guess)
    }

    /// The blanks' heights for the range built: those of the items they
    /// stand for.
    fn blanks(&mut self) -> (f64, f64) {
        let guess = self.guess();
        let (start, end) = self.range;
        let sum = |from: usize, to: usize| -> f64 {
            (from..to)
                .map(|position| self.height(position, guess))
                .sum()
        };
        (sum(0, start), sum(end, self.order.len()))
    }

    /// The range to build with the box scrolled to `at`, `view_height`
    /// tall.
    fn wanted(&mut self, at: f64, view_height: f64) -> (usize, usize) {
        let count = self.order.len();
        let guess = self.guess();
        let (upper, lower) = (at - OVERDRAW, at + view_height + OVERDRAW);
        let (mut top, mut wanted) = (0., (count, count));
        for position in 0..count {
            let bottom = top + self.height(position, guess);
            if wanted.0 == count && bottom > upper {
                wanted.0 = position;
            }
            if top < lower {
                wanted.1 = position + 1;
            }
            top = bottom;
        }
        if self.following {
            wanted.1 = count;
        }
        wanted.0 = wanted.0.min(wanted.1);
        wanted
    }
}

/// Fills `scroller` with the list `items`, told apart by `key` and built by
/// `view`. With `follow_tail`, the box starts at its end and stays there
/// as the list grows, until a scroll away from the end; a scroll back down
/// to the end takes it up again.
///
/// `on_built` is told the range of items built whenever that changes.
pub fn windowed<T>(
    scroller: El,
    items: impl Fn() -> Vec<T> + 'static,
    view: impl Fn(Accessor<T>) -> El + 'static,
    follow_tail: bool,
    on_built: Option<Callback<(usize, usize)>>,
) where
    T: Keyed + PartialEq + Clone + 'static,
{
    // The range of items built: the list is built again as it changes.
    let (built, set_built) = signal((0usize, 0usize));
    let tell = move |range: (usize, usize)| {
        set_built.set(range);
        if let Some(on_built) = on_built {
            on_built.run(range);
        }
    };
    let state = Rc::new(RefCell::new(State::<T::Key> {
        order: Vec::new(),
        range: (0, 0),
        nodes: HashMap::new(),
        heights: HashMap::new(),
        guess: (FIRST_GUESS, (0, 0)),
        blanks: (0., 0.),
        following: follow_tail,
        seen: (0., 0.),
        anchor: None,
        laid: None,
        told: None,
    }));
    let (blanks, set_blanks) = signal((0f64, 0f64));
    let above = el("div").style("height", move || format!("{}px", blanks.get().0));
    let below = el("div").style("height", move || format!("{}px", blanks.get().1));
    let (box_size, scrolled) = (scroller.size(), scroller.scrolled());
    let (above_size, below_size) = (above.size(), below.size());
    // Told as a built item is measured, which the work does not follow
    // until it runs after the item is built.
    let (measured, set_measured) = signal(0u64);
    scroller.child(above);
    let shared = state.clone();
    let recorded = state.clone();
    let listed = state.clone();
    let items = Accessor::from(move || {
        built.get();
        let all = items();
        let mut state = shared.borrow_mut();
        let count = all.len();
        let grown = count > state.order.len();
        let first = state.order.is_empty();
        state.order = all.iter().map(Keyed::key).collect();
        let (mut start, mut end) = state.range;
        if first {
            (start, end) = match state.following {
                true => (count.saturating_sub(FIRST_RANGE), count),
                false => (0, count.min(FIRST_RANGE)),
            };
        }
        if state.following && grown {
            end = count;
        }
        (start, end) = (start.min(count), end.min(count));
        state.range = (start, end);
        let kept: Vec<T::Key> = state.order[start..end].to_vec();
        state.nodes.retain(|key, _| kept.contains(key));
        all[start..end].to_vec()
    });
    scroller.children(items.map_keyed(move |item: Accessor<T>| {
        let key = item.with_untracked(Keyed::key);
        let element = view(item);
        let size = element.size();
        Effect::new(move |_| {
            size.get();
            set_measured.update(|measured| *measured = measured.wrapping_add(1));
        });
        (recorded.borrow_mut().nodes).insert(key, size);
        element
    }));
    scroller.child(below);

    Effect::new(move |_| {
        measured.get();
        let (Some((_, view_height)), Some((mut at, end_of_scroll))) =
            (box_size.get(), scrolled.get())
        else {
            return;
        };
        let height = |size: Option<(f64, f64)>| size.map(|(_, height)| height);
        let (above_height, below_height) = (height(above_size.get()), height(below_size.get()));
        let mut state = state.borrow_mut();
        let state = &mut *state;
        let count = state.order.len();
        let (start, end) = state.range;
        let measured_now: Vec<Option<f64>> = (state.order[start..end].iter())
            .map(|key| height(state.nodes.get(key)?.get_untracked()))
            .collect();
        // (Told of several changes of one layout, it works on them once.)
        let laid: Laid = (
            view_height,
            at,
            end_of_scroll,
            (above_height.unwrap_or(-1.), below_height.unwrap_or(-1.)),
            (start, end),
            measured_now.clone(),
        );
        if state.laid.as_ref() == Some(&laid) {
            return;
        }
        state.laid = Some(laid);

        for (key, height) in state.order[start..end].iter().zip(&measured_now) {
            if let Some(height) = height {
                state.heights.insert(key.clone(), *height);
            }
        }
        if state.heights.len() > 2 * count + 64 {
            let order = &state.order;
            state.heights.retain(|key, _| order.contains(key));
        }
        // What was built or changed since (by the work below, or as the
        // list changed) is not laid out yet: the tops would be of a guess.
        // The work runs again on the layout of it.
        let laid_out = above_height.is_some_and(|above| (above - state.blanks.0).abs() <= 1.)
            && measured_now.iter().all(Option::is_some);
        if !laid_out {
            return;
        }

        // Told nothing new of the scroll -- run again for an item built,
        // before the scroll it asked for is laid out -- the box is where
        // the work had it go.
        let told = state.told.replace((at, end_of_scroll)) != Some((at, end_of_scroll));
        if !told {
            at = state.seen.0;
        }
        // Moved since, not by the work: by hand, or held back to an end
        // that came nearer. A box at its end follows it; one moved up short
        // of it was scrolled away by hand.
        let moved = at != state.seen.0;
        let at_end = at >= end_of_scroll;
        if follow_tail {
            if at_end {
                state.following = true;
            } else if at < state.seen.0 {
                state.following = false;
            }
        }
        if moved {
            // (What was in view is where the scroll took it: taken again.)
            state.anchor = None;
        }
        state.seen = (at, end_of_scroll);

        let wanted_blanks = state.blanks();
        if wanted_blanks != state.blanks {
            // (Run again once they are laid out: their sizes change.)
            state.blanks = wanted_blanks;
            set_blanks.set(wanted_blanks);
            return;
        }

        // Each built item's top, from the top of the blank above.
        let guess = state.guess();
        let mut top = above_height.unwrap_or(state.blanks.0);
        let tops: Vec<(T::Key, f64, f64)> = (start..end)
            .map(|position| {
                let height = state.height(position, guess);
                let placed = (state.order[position].clone(), top, height);
                top += height;
                placed
            })
            .collect();
        let mut going = None;
        if state.following {
            if !at_end {
                scroller.scroll_to(0., end_of_scroll);
                going = Some(end_of_scroll);
            }
        } else {
            let moved = state.anchor.as_ref().and_then(|(key, was)| {
                let (_, top, _) = tops.iter().find(|(placed, _, _)| placed == key)?;
                Some(top - at - was)
            });
            if let Some(moved) = moved.filter(|moved| *moved != 0.) {
                scroller.scroll_by(0., moved);
                going = Some(at + moved);
            }
        }
        at = going.unwrap_or(at);
        state.seen = (at, end_of_scroll);
        state.anchor = (tops.iter())
            .find(|(_, top, height)| top + height > at)
            .map(|(key, top, _)| (key.clone(), top - at));

        let wanted = state.wanted(at, view_height);
        if wanted != (start, end) {
            state.range = wanted;
            tell(wanted);
        } else if built.get_untracked() != wanted {
            tell(wanted);
        }
    });

    // As the list changes: the blanks and the range for it, where the box
    // is going. (Nothing is scrolled here: a scroll waits on the layout of
    // what this changes, which the work above runs on.)
    Effect::new(move |_| {
        // (Brings what is kept of the list up to date.)
        items.with(|_| ());
        let mut state = listed.borrow_mut();
        let Some((view_height, ..)) = state.laid else {
            return;
        };
        let wanted_blanks = state.blanks();
        if wanted_blanks != state.blanks {
            state.blanks = wanted_blanks;
            set_blanks.set(wanted_blanks);
        }
        let at = state.seen.0;
        let wanted = state.wanted(at, view_height);
        if wanted != state.range {
            state.range = wanted;
            tell(wanted);
        }
    });
}

/// Keeps a scrolling element at its end as its content grows, until a
/// scroll away from the end; a scroll back down to the end takes it up
/// again. ([`windowed`] does this itself when asked to.)
pub fn follow_tail(scroller: El) {
    let scrolled = scroller.scrolled();
    let mut following = true;
    // Where the box was, or was sent, at the last layout.
    let mut seen = 0.0f64;
    Effect::new(move |_| {
        let Some((at, end)) = scrolled.get() else {
            return;
        };
        // At its end it follows it; moved up short of it, it was scrolled
        // away by hand.
        if at >= end {
            following = true;
        } else if at < seen {
            following = false;
        }
        if following && at < end {
            // (Where it is then is given at the next layout.)
            scroller.scroll_to(0., end);
            seen = end;
        } else {
            seen = at;
        }
    });
}
