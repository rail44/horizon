//! A long list in a scrolling box, with only the items near what is in
//! view built as elements.
//!
//! The box holds a blank above, the items of a range, and a blank below.
//! The box's size and scroll, each built item's size and the blanks' are
//! followed ([`El::size`], [`El::scrolled`]), and the work is an effect,
//! run as what one layout gave arrives (all of it together). The heights
//! of the built items are kept; the blanks are as tall as the items they
//! stand for, by their kept heights or, for one never built, the average
//! of those that were. The range is then chosen again from where the box
//! is scrolled to. A range that changed, a scroll asked for, and the
//! blanks' heights are the page's at its next layout, before the paint.
//!
//! An item built for the first time is rarely as tall as was guessed. So
//! that what is in view does not jump when that happens above it, one item
//! in view is kept where it was on the screen: the box is scrolled by
//! however far that item moved. An item's top is the blank above's height
//! and those of the items built before it, from the top of the blank
//! above: what the box has above that (its padding) is not counted, which
//! moves which items are built by as much, well within [`OVERDRAW`].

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

/// What a layout gave the work, as it last ran on it.
#[derive(PartialEq)]
struct Laid {
    /// The box's height.
    view_height: f64,
    /// Where the box is scrolled to, and how far it can be.
    at: f64,
    end_of_scroll: f64,
    /// The blanks' heights, above and below.
    blanks: (f64, f64),
    /// The range of items built.
    range: (usize, usize),
    /// Each built item's height as laid out, or none where it is not.
    heights: Vec<Option<f64>>,
}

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
    /// The height guessed for an item not built: the average of those that
    /// were, as of the range built when they were last summed.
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

    /// Takes the list's keys, and gives the range of them to build: the
    /// first few or, following the tail, the last few, and the end of them
    /// as the list grows.
    fn listed(&mut self, keys: Vec<K>) -> (usize, usize) {
        let count = keys.len();
        let grown = count > self.order.len();
        let first = self.order.is_empty();
        self.order = keys;
        let (mut start, mut end) = self.range;
        if first {
            (start, end) = match self.following {
                true => (count.saturating_sub(FIRST_RANGE), count),
                false => (0, count.min(FIRST_RANGE)),
            };
        }
        if self.following && grown {
            end = count;
        }
        (start, end) = (start.min(count), end.min(count));
        self.range = (start, end);
        let kept: Vec<K> = self.order[start..end].to_vec();
        self.nodes.retain(|key, _| kept.contains(key));
        (start, end)
    }

    /// Each built item's height as laid out: none for one not measured
    /// since it was built.
    fn measured(&self) -> Vec<Option<f64>> {
        let (start, end) = self.range;
        (self.order[start..end].iter())
            .map(|key| {
                self.nodes
                    .get(key)?
                    .get_untracked()
                    .map(|(_, height)| height)
            })
            .collect()
    }

    /// Keeps the heights `measured` gave the items built, and forgets those
    /// of items no longer in the list once there are far more of them than
    /// items.
    fn record(&mut self, measured: &[Option<f64>]) {
        let (start, end) = self.range;
        for (key, height) in self.order[start..end].iter().zip(measured) {
            if let Some(height) = height {
                self.heights.insert(key.clone(), *height);
            }
        }
        if self.heights.len() > 2 * self.order.len() + 64 {
            let order = &self.order;
            self.heights.retain(|key, _| order.contains(key));
        }
    }

    /// Each built item's key, top and height, the first at `from`.
    fn placed(&mut self, from: f64) -> Vec<(K, f64, f64)> {
        let guess = self.guess();
        let (start, end) = self.range;
        let mut top = from;
        (start..end)
            .map(|position| {
                let height = self.height(position, guess);
                let placed = (self.order[position].clone(), top, height);
                top += height;
                placed
            })
            .collect()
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
        let (start, end) = shared
            .borrow_mut()
            .listed(all.iter().map(Keyed::key).collect());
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
        let (start, end) = state.range;
        let measured_now = state.measured();
        // (Told of several changes of one layout, it works on them once.)
        let laid = Laid {
            view_height,
            at,
            end_of_scroll,
            blanks: (above_height.unwrap_or(-1.), below_height.unwrap_or(-1.)),
            range: (start, end),
            heights: measured_now.clone(),
        };
        if state.laid.as_ref() == Some(&laid) {
            return;
        }
        state.laid = Some(laid);

        state.record(&measured_now);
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
        let tops = state.placed(above_height.unwrap_or(state.blanks.0));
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
        let Some(view_height) = state.laid.as_ref().map(|laid| laid.view_height) else {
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
