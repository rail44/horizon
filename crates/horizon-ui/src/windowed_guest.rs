//! A long list in a scrolling box, with only the items near what is in
//! view built as elements: the guest's, read through the page
//! ([`Page`](crate::guest::Page)) as the host's is read off its document
//! (`windowed.rs` beside this, whose doc says how it works).
//!
//! What differs is where the reads and the writes are: an element's top is
//! where it is in the box's content (its place on the page, as laid out,
//! less the box's), a scroll asked for is the page's after the work, and
//! the blanks' heights are signals that the work after a layout writes and
//! the page's effects carry out before it is laid out again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use reactive_graph::signal::signal;
use reactive_graph::traits::{Get, GetUntracked, Set};

use crate::guest::{El, Page, each_layout, el, relayout};
use crate::{Callable, Callback};

/// How far past the box's edges items are kept built, so a scroll does not
/// wait on them.
const OVERDRAW: f64 = 600.;
/// The height guessed for an item before any has been built.
const FIRST_GUESS: f64 = 120.;
/// How many items the list is first built with.
const FIRST_RANGE: usize = 8;

struct State<K> {
    order: Vec<K>,
    range: (usize, usize),
    nodes: HashMap<K, El>,
    heights: HashMap<K, f64>,
    guess: (f64, (usize, usize)),
    blanks: (f64, f64),
    following: bool,
    seen: (f64, f64),
    anchor: Option<(K, f64)>,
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
}

/// Where `element`'s top is in `scroller`'s content. (A box's place on
/// the page is where it is laid out, however far its box is scrolled.)
fn top_in(page: &Page, scroller: El, element: El) -> Option<f64> {
    Some(page.bounds(element)?.y - page.bounds(scroller)?.y)
}

/// Fills `scroller` with the list `items`, told apart by `key` and built by
/// `view`. With `follow_tail`, the box starts at its end and stays there
/// as the list grows, until a scroll away from the end; a scroll back down
/// to the end takes it up again.
///
/// `on_built` is told the range of items built whenever that changes.
pub fn windowed<T, K>(
    scroller: El,
    items: impl Fn() -> Vec<T> + 'static,
    key: impl Fn(&T) -> K + Clone + 'static,
    view: impl Fn(&T) -> El + 'static,
    follow_tail: bool,
    on_built: Option<Callback<(usize, usize)>>,
) where
    T: Clone + 'static,
    K: Eq + Hash + Clone + 'static,
{
    // The range of items built: the list is built again as it changes.
    let (built, set_built) = signal((0usize, 0usize));
    let tell = move |range: (usize, usize)| {
        set_built.set(range);
        if let Some(on_built) = on_built {
            on_built.run(range);
        }
    };
    let state = Rc::new(RefCell::new(State::<K> {
        order: Vec::new(),
        range: (0, 0),
        nodes: HashMap::new(),
        heights: HashMap::new(),
        guess: (FIRST_GUESS, (0, 0)),
        blanks: (0., 0.),
        following: follow_tail,
        seen: (0., 0.),
        anchor: None,
    }));
    let (blanks, set_blanks) = signal((0f64, 0f64));
    let above = el("div").style_dyn("height", move || format!("{}px", blanks.get().0));
    let below = el("div").style_dyn("height", move || format!("{}px", blanks.get().1));
    scroller.child(above);
    let (shared, key_of, key_built) = (state.clone(), key.clone(), key.clone());
    let recorded = state.clone();
    scroller.each(
        move || {
            built.get();
            let all = items();
            let mut state = shared.borrow_mut();
            let count = all.len();
            let grown = count > state.order.len();
            let first = state.order.is_empty();
            state.order = all.iter().map(&key_of).collect();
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
            let kept: Vec<K> = state.order[start..end].to_vec();
            state.nodes.retain(|key, _| kept.contains(key));
            all[start..end].to_vec()
        },
        key,
        move |item| {
            let element = view(item);
            (recorded.borrow_mut().nodes).insert(key_built(item), element);
            element
        },
    );
    scroller.child(below);

    each_layout(move |page| {
        let mut state = state.borrow_mut();
        let state = &mut *state;
        let count = state.order.len();
        let (start, end) = state.range;
        let (Some((_, view_height)), Some((mut at, end_of_scroll))) =
            (page.size(scroller), page.scrolled(scroller))
        else {
            return;
        };

        for key in &state.order[start..end] {
            let height = (state.nodes.get(key))
                .and_then(|node| page.size(*node))
                .map(|(_, height)| height);
            if let Some(height) = height {
                state.heights.insert(key.clone(), height);
            }
        }
        if state.heights.len() > 2 * count + 64 {
            let order = &state.order;
            state.heights.retain(|key, _| order.contains(key));
        }

        let kept_in_range = at < state.seen.0 && (at - end_of_scroll).abs() <= 0.5;
        let scrolled_by_hand = (at - state.seen.0).abs() > 0.5 && !kept_in_range;
        if scrolled_by_hand && follow_tail {
            state.following = at >= state.seen.1 - 1.;
        }

        let guess = state.guess();
        let sum = |from: usize, to: usize| -> f64 {
            (from..to)
                .map(|position| state.height(position, guess))
                .sum()
        };
        let wanted_blanks = (sum(0, start), sum(end, count));
        if wanted_blanks != state.blanks {
            state.blanks = wanted_blanks;
            set_blanks.set(wanted_blanks);
            if kept_in_range {
                state.seen = (at, end_of_scroll);
            }
            relayout();
            return;
        }

        // (A scroll asked for here is the page's after this work: what is
        // built is chosen for where it goes.)
        let mut going = None;
        if state.following {
            if (end_of_scroll - at).abs() > 0.5 {
                scroller.scroll_to(0., end_of_scroll);
                going = Some(end_of_scroll);
            }
        } else if !scrolled_by_hand {
            let moved = state.anchor.as_ref().and_then(|(key, was)| {
                let top = top_in(page, scroller, *state.nodes.get(key)?)?;
                Some(top - at - was)
            });
            if let Some(moved) = moved.filter(|moved| moved.abs() > 0.5) {
                scroller.scroll_by(0., moved);
                going = Some(at + moved);
            }
        }
        at = going.unwrap_or(at);
        state.seen = (at, end_of_scroll);
        state.anchor = (state.order[start..end].iter()).find_map(|key| {
            let node = *state.nodes.get(key)?;
            let top = top_in(page, scroller, node)?;
            let (_, height) = page.size(node)?;
            (top + height > at).then(|| (key.clone(), top - at))
        });

        let origin = top_in(page, scroller, above).unwrap_or(0.);
        let (upper, lower) = (at - OVERDRAW - origin, at + view_height + OVERDRAW - origin);
        let (mut top, mut wanted) = (0., (count, count));
        for position in 0..count {
            let bottom = top + state.height(position, guess);
            if wanted.0 == count && bottom > upper {
                wanted.0 = position;
            }
            if top < lower {
                wanted.1 = position + 1;
            }
            top = bottom;
        }
        if state.following {
            wanted.1 = count;
        }
        wanted.0 = wanted.0.min(wanted.1);
        if wanted != (start, end) {
            state.range = wanted;
            tell(wanted);
            relayout();
        } else if built.get_untracked() != wanted {
            tell(wanted);
        }
    });
}

/// Keeps a scrolling element at its end as its content grows, until a
/// scroll away from the end; a scroll back down to the end takes it up
/// again. ([`windowed`] does this itself when asked to.)
pub fn follow_tail(scroller: El) {
    let mut following = true;
    let mut seen = (0.0f64, 0.0f64);
    each_layout(move |page| {
        let Some((at, end)) = page.scrolled(scroller) else {
            return;
        };
        if (at - seen.0).abs() > 0.5 {
            following = at >= seen.1.min(end) - 1.;
        }
        if following && (end - at).abs() > 0.5 {
            scroller.scroll_to(0., end);
        }
        let at = page.scrolled(scroller).map_or(at, |(at, _)| at);
        seen = (at, end);
    });
}
