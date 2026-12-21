//! Which items of a windowed list ([`crate::windowed`]) are built: worked
//! out from the items' keys, the heights of those built, and where the box
//! is scrolled to. Apart from the elements, so that it is tested off the
//! guest.

use std::collections::HashMap;
use std::hash::Hash;

/// How far past the box's edges items are kept built, so a scroll does not
/// wait on them.
pub(crate) const OVERDRAW: f64 = 600.;
/// The height guessed for an item before any has been built.
pub(crate) const FIRST_GUESS: f64 = 120.;
/// How many items are built before a layout has given the box's height.
pub(crate) const FIRST_RANGE: usize = 8;

pub(crate) struct Range<K> {
    order: Vec<K>,
    range: (usize, usize),
    heights: HashMap<K, f64>,
    guess: (f64, (usize, usize)),
    /// Whether the list grew since the box was last seen laid out with
    /// it.
    grew: bool,
    /// Whether the box follows the list's end.
    pub following: bool,
}

impl<K: Eq + Hash + Clone> Range<K> {
    pub fn new(following: bool) -> Self {
        Self {
            order: Vec::new(),
            range: (0, 0),
            heights: HashMap::new(),
            guess: (FIRST_GUESS, (0, 0)),
            grew: false,
            following,
        }
    }

    /// The range of items built.
    pub fn range(&self) -> (usize, usize) {
        self.range
    }

    pub fn set_range(&mut self, range: (usize, usize)) {
        self.range = range;
    }

    /// The keys of the items built.
    pub fn built(&self) -> &[K] {
        &self.order[self.range.0..self.range.1]
    }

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

    /// Takes the list's keys, and gives the range of them to build, in a
    /// box `view_height` tall (none before a layout has given it). The
    /// first few items or, following the end, the last few; following the
    /// end as the list grows, those at the end that fill the box, not all
    /// those added (a session read back arrives in parts, and all of it
    /// would be built before a layout).
    pub fn listed(&mut self, keys: Vec<K>, view_height: Option<f64>) -> (usize, usize) {
        let count = keys.len();
        let grown = count > self.order.len();
        // (Listed again before a layout, as it is for each reader of the
        // list, it is still grown: where the box was seen is of the list
        // before.)
        self.grew |= grown;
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
            (start, end) = self.at_end(view_height);
        }
        (start, end) = (start.min(count), end.min(count));
        self.range = (start, end);
        (start, end)
    }

    /// The range to build as the list changed, in a box `view_height` tall
    /// last seen scrolled to `seen`: at the end, for one following it that
    /// grew. (One that did not, as the range built changed, is where it
    /// was seen: the end worked out from guessed heights is not where the
    /// box is, and the two would take the range from each other.)
    pub fn relisted(&mut self, seen: f64, view_height: f64) -> (usize, usize) {
        match self.following && self.grew {
            true => self.at_end(Some(view_height)),
            false => self.wanted(seen, view_height),
        }
    }

    /// The box was seen laid out with the list as it is.
    pub fn seen(&mut self) {
        self.grew = false;
    }

    /// The range at the list's end that fills a box `view_height` tall,
    /// and the last few before its height is known.
    fn at_end(&mut self, view_height: Option<f64>) -> (usize, usize) {
        let count = self.order.len();
        let Some(view_height) = view_height else {
            return (count.saturating_sub(FIRST_RANGE), count);
        };
        let guess = self.guess();
        let total: f64 = (0..count)
            .map(|position| self.height(position, guess))
            .sum();
        self.wanted((total - view_height).max(0.), view_height)
    }

    /// Keeps the heights `measured` gave the items built, and forgets those
    /// of items no longer in the list once there are far more of them than
    /// items.
    pub fn record(&mut self, measured: &[Option<f64>]) {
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
    pub fn placed(&mut self, from: f64) -> Vec<(K, f64, f64)> {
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
    /// stand for, in whole pixels. (A layout rounds a blank's height: one
    /// given a fraction would be laid out short of it or past it, and as
    /// the guess changed, what is in view would move by the difference.)
    pub fn blanks(&mut self) -> (f64, f64) {
        let guess = self.guess();
        let (start, end) = self.range;
        let sum = |from: usize, to: usize| -> f64 {
            (from..to)
                .map(|position| self.height(position, guess))
                .sum()
        };
        (sum(0, start).round(), sum(end, self.order.len()).round())
    }

    /// The range to build with the box scrolled to `at`, `view_height`
    /// tall.
    pub fn wanted(&mut self, at: f64, view_height: f64) -> (usize, usize) {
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

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: f64 = 600.;

    /// The items of a box laid out once: those built measured `height`
    /// tall.
    fn laid_out(range: &mut Range<usize>, height: f64) {
        let built = range.built().len();
        range.record(&vec![Some(height); built]);
    }

    fn keys(count: usize) -> Vec<usize> {
        (0..count).collect()
    }

    #[test]
    fn a_list_following_its_end_builds_its_last_few_however_it_arrives_before_a_layout() {
        let mut at_once = Range::new(true);
        at_once.listed(keys(0), None);
        assert_eq!(at_once.listed(keys(291), None), (283, 291));

        let mut in_parts = Range::new(true);
        in_parts.listed(keys(1), None);
        in_parts.listed(keys(40), None);
        assert_eq!(in_parts.listed(keys(291), None), (283, 291));
    }

    #[test]
    fn a_list_following_its_end_builds_what_fills_the_box_at_its_end_as_it_grows() {
        let mut range = Range::new(true);
        range.listed(keys(1), None);
        laid_out(&mut range, 100.);
        let (start, end) = range.listed(keys(291), Some(VIEW));
        assert_eq!(end, 291);
        // The box and the overdraw above it: 1,200, of 100 a piece.
        assert_eq!(start, 291 - 12);
    }

    #[test]
    fn a_list_following_its_end_is_relisted_at_its_end_not_where_it_was_seen() {
        let mut range = Range::new(true);
        range.listed(keys(1), None);
        laid_out(&mut range, 100.);
        range.listed(keys(291), Some(VIEW));
        assert_eq!(range.relisted(0., VIEW), (291 - 12, 291));
    }

    #[test]
    fn a_list_following_its_end_listed_twice_as_it_grows_is_relisted_at_its_end() {
        // A pane opened on a session read back: laid out empty, at the
        // top, then given all of it, listed once for each reader.
        let mut range = Range::new(true);
        range.listed(keys(0), None);
        range.seen();
        range.listed(keys(287), Some(VIEW));
        range.listed(keys(287), Some(VIEW));
        let (start, end) = range.relisted(0., VIEW);
        assert_eq!(end, 287);
        // The box and the overdraw above it, of the first guess.
        assert_eq!(start, 287 - 10);
    }

    #[test]
    fn a_list_following_its_end_that_did_not_grow_is_relisted_where_it_was_seen() {
        let mut range = Range::new(true);
        range.listed(keys(60), None);
        laid_out(&mut range, 100.);
        range.seen();
        range.listed(keys(60), Some(VIEW));
        // Seen short of the end worked out from the heights, as a box
        // with padding is: the range is of where it was seen.
        assert_eq!(range.relisted(5000., VIEW), range.wanted(5000., VIEW));
    }

    #[test]
    fn the_blanks_are_whole_pixels() {
        let mut range = Range::new(false);
        range.listed(keys(60), None);
        range.record(&[Some(45.33), Some(66.), Some(44.5)]);
        range.set_range((20, 30));
        let (above, below) = range.blanks();
        assert_eq!((above, below), (above.round(), below.round()));
        assert!(above > 0. && below > 0.);
    }

    #[test]
    fn a_list_not_following_its_end_builds_its_first_few_and_keeps_them_as_it_grows() {
        let mut range = Range::new(false);
        assert_eq!(range.listed(keys(291), None), (0, 8));
        assert_eq!(range.listed(keys(400), None), (0, 8));
        laid_out(&mut range, 100.);
        assert_eq!(range.relisted(0., VIEW), (0, 12));
    }
}
