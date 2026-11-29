//! `rank_between`'s contract, checked over generated bounds.

use ephyra::gens;
use ephyra::{Gen, GenExt};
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

/// A rank's letters: the alphabet's edges more often than the rest, and
/// now and then a letter outside it.
fn rank() -> impl Gen<Value = String> {
    let letter = gens::frequency(vec![
        (4, gens::pick_from(vec!['a', 'b', 'y', 'z']).boxed()),
        (4, gens::pick_from(('a'..='z').collect()).boxed()),
        (1, gens::constant('A').boxed()),
    ]);
    gens::string_len(letter, 0..=5)
}

/// The bounds `rank_between` is called with.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
enum Bounds {
    /// Two independent bounds.
    Apart {
        #[ephyra(gen = gens::option(rank()))]
        lo: Option<String>,
        #[ephyra(gen = gens::option(rank()))]
        hi: Option<String>,
    },
    /// `hi` as `lo` with `more` after it.
    Extended {
        #[ephyra(gen = rank())]
        lo: String,
        #[ephyra(gen = rank())]
        more: String,
    },
}

#[ephyra::test(tests = 10_000)]
fn a_rank_is_between_its_bounds_or_there_is_no_room(bounds: Bounds) -> Result<(), String> {
    match bounds {
        Bounds::Apart { lo, hi } => holds(lo.as_deref(), hi.as_deref()),
        Bounds::Extended { lo, more } => holds(Some(&lo), Some(&format!("{lo}{more}"))),
    }
}
