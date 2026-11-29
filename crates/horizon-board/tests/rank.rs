//! `rank_between`'s contract, checked over generated bounds: the same
//! contract and the same shape of bounds, once with proptest and once
//! with ephyra.

use horizon_board::rank_between;

/// What `rank_between(lo, hi)` must return: `None` for a bound that is
/// empty or not lowercase ASCII, for `lo >= hi`, and where no rank lies
/// strictly between the bounds; otherwise a valid rank strictly between
/// them.
fn holds(lo: Option<&str>, hi: Option<&str>) -> Result<(), String> {
    let valid = |rank: &str| !rank.is_empty() && rank.bytes().all(|c| c.is_ascii_lowercase());
    let got = rank_between(lo, hi);
    let accepted = lo.into_iter().chain(hi).all(valid)
        && !matches!((lo, hi), (Some(lo), Some(hi)) if lo >= hi);
    if !accepted {
        return match got {
            None => Ok(()),
            Some(rank) => Err(format!("{lo:?}..{hi:?} gave {rank:?} for rejected bounds")),
        };
    }
    // Strings over a-z have nothing strictly between `lo` and `lo` + "a",
    // nor below "a"; any other pair has something between it.
    let room = match (lo, hi) {
        (Some(lo), Some(hi)) => hi != format!("{lo}a"),
        (None, Some(hi)) => hi != "a",
        _ => true,
    };
    match got {
        Some(rank) if !room => Err(format!("{lo:?}..{hi:?} has no room, gave {rank:?}")),
        Some(rank) if !valid(&rank) => Err(format!("{lo:?}..{hi:?} gave invalid {rank:?}")),
        Some(rank)
            if lo.is_some_and(|lo| lo >= rank.as_str())
                || hi.is_some_and(|hi| rank.as_str() >= hi) =>
        {
            Err(format!("{lo:?}..{hi:?} gave {rank:?}, not between"))
        }
        Some(_) => Ok(()),
        None if room => Err(format!("{lo:?}..{hi:?} has room, gave None")),
        None => Ok(()),
    }
}

/// The letters a rank is drawn from: the alphabet's edges more often
/// than the rest, and now and then a letter outside it.
const EDGES: [char; 4] = ['a', 'b', 'y', 'z'];

mod with_proptest {
    use super::{EDGES, holds};
    use proptest::prelude::*;

    fn letter() -> impl Strategy<Value = char> {
        prop_oneof![
            4 => proptest::sample::select(EDGES.to_vec()),
            4 => proptest::char::range('a', 'z'),
            1 => Just('A'),
        ]
    }

    fn rank() -> impl Strategy<Value = String> {
        proptest::collection::vec(letter(), 0..=5).prop_map(|letters| letters.into_iter().collect())
    }

    /// Two independent bounds, or `hi` as `lo` with more after it.
    fn bounds() -> impl Strategy<Value = (Option<String>, Option<String>)> {
        prop_oneof![
            (proptest::option::of(rank()), proptest::option::of(rank())),
            (rank(), rank()).prop_map(|(lo, more)| (Some(lo.clone()), Some(lo + &more))),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10_000))]
        #[test]
        fn a_rank_is_between_its_bounds_or_there_is_no_room((lo, hi) in bounds()) {
            if let Err(why) = holds(lo.as_deref(), hi.as_deref()) {
                prop_assert!(false, "{}", why);
            }
        }
    }
}

mod with_ephyra {
    use super::{EDGES, holds};
    use ephyra::Source;

    fn letter(g: &mut Source) -> char {
        match g.int(0..9u32) {
            0..4 => *g.pick(&EDGES),
            4..8 => char::from(g.int(b'a'..=b'z')),
            _ => 'A',
        }
    }

    fn rank(g: &mut Source) -> String {
        let len = g.int(0..=5usize);
        (0..len).map(|_| letter(g)).collect()
    }

    /// Two independent bounds, or `hi` as `lo` with more after it.
    fn bounds(g: &mut Source) -> (Option<String>, Option<String>) {
        if g.bool() {
            let lo = g.bool().then(|| rank(g));
            let hi = g.bool().then(|| rank(g));
            (lo, hi)
        } else {
            let lo = rank(g);
            let hi = format!("{lo}{}", rank(g));
            (Some(lo), Some(hi))
        }
    }

    #[ephyra::test(gen = bounds, tests = 10_000)]
    fn a_rank_is_between_its_bounds_or_there_is_no_room(
        bounds: (Option<String>, Option<String>),
    ) -> Result<(), String> {
        holds(bounds.0.as_deref(), bounds.1.as_deref())
    }
}
