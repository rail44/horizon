//! A touchpad scroll that carries on after the fingers lift, slowing to a
//! stop, as a browser's does: where the desktop does not continue the
//! scroll itself (Wayland ends it at the lift), the window does.
//!
//! [`Momentum`] is told of the fingers' scroll as it arrives and of the
//! lift, and is asked at each frame how far the scroll goes on
//! ([`Momentum::advance`]). A frame is shown at a refresh of the display,
//! so the scroll goes on by whole refreshes: each frame by the same
//! distance as the speed falls, whenever in the refresh it was drawn. What it answers is sent on by
//! `crate::application` as the wheel events a system that continues the
//! scroll would send (`BlitzWheelSource::Momentum`), so everything that
//! scrolls by the wheel carries on by them.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use blitz_traits::events::BlitzWheelPhase;

/// How far back the fingers' movement counts for the speed they lift at:
/// a few refreshes, so fingers that slow before they lift carry on at the
/// speed they slowed to.
const RECENT: Duration = Duration::from_millis(25);

/// Fingers that have not moved for this long before they lift were at
/// rest: nothing carries on.
const REST: Duration = Duration::from_millis(40);

/// The least time the recent movement is taken to have been made in.
/// Events that waited on a slow frame arrive together, and would read as
/// a great speed.
const LEAST_SPAN: Duration = Duration::from_millis(16);

/// The speed, in pixels a second, the fingers lift at for the scroll to
/// carry on.
const START: f64 = 100.;

/// The speed below which a scroll carrying on is over.
const STOP: f64 = 15.;

/// The greatest speed a scroll carries on at.
const FASTEST: f64 = 8000.;

/// The time, in seconds, in which the speed falls to 1/e of itself. A
/// scroll that carries on at a speed goes on this many seconds' worth of
/// it in all.
const TIME_CONSTANT: f64 = 0.325;

/// One window's scroll by the fingers, and what carries on of it.
#[derive(Default)]
pub struct Momentum {
    /// The fingers' recent movement: when, and how far on each axis.
    moved: VecDeque<(Instant, (f64, f64))>,
    glide: Option<Glide>,
}

/// A scroll carrying on.
struct Glide {
    /// Pixels a second on each axis.
    velocity: (f64, f64),
    /// When the last part of it was told ([`Momentum::advance`]), if any
    /// was.
    told: Option<Instant>,
}

/// A part of a scroll carrying on: how far it goes, and where in the
/// scroll it falls. The first is `Started`; the last is `Ended`, and goes
/// nowhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub delta: (f64, f64),
    pub phase: BlitzWheelPhase,
}

impl Step {
    const LAST: Step = Step {
        delta: (0., 0.),
        phase: BlitzWheelPhase::Ended,
    };
}

impl Momentum {
    /// The fingers touched down to scroll: what they moved before is
    /// another scroll's.
    pub fn touched(&mut self) {
        self.moved.clear();
    }

    /// The fingers moved the scroll by `delta` pixels at `at`.
    pub fn moved(&mut self, at: Instant, delta: (f64, f64)) {
        // Fingers that rested begin again: the speed is of what they
        // moved since.
        if (self.moved.back()).is_some_and(|(made, _)| at.duration_since(*made) > REST) {
            self.moved.clear();
        }
        self.moved.push_back((at, delta));
        // One movement from before the recent ones is kept: when it was
        // made is when the first recent one began.
        while (self.moved.get(1)).is_some_and(|(made, _)| at.duration_since(*made) > RECENT) {
            self.moved.pop_front();
        }
    }

    /// The fingers lifted at `at`: the scroll carries on from the speed
    /// they were moving it at, if that was fast enough. True if it does.
    pub fn lifted(&mut self, at: Instant) -> bool {
        let velocity = self.velocity(at);
        self.moved.clear();
        self.glide = velocity.map(|velocity| Glide {
            velocity,
            told: None,
        });
        self.glide.is_some()
    }

    /// The speed of the fingers' recent movement at `at`, on each axis, if
    /// it is one to carry on from.
    fn velocity(&self, at: Instant) -> Option<(f64, f64)> {
        let (first, _) = *self.moved.front()?;
        let (last, _) = *self.moved.back()?;
        if at.duration_since(last) > REST {
            return None;
        }
        // Each movement was made in the time since the one before it: the
        // first is when the others began.
        let (x, y) = (self.moved.iter().skip(1))
            .fold((0., 0.), |(x, y), (_, moved)| (x + moved.0, y + moved.1));
        let span = last.duration_since(first).max(LEAST_SPAN).as_secs_f64();
        let (x, y) = (x / span, y / span);
        let speed = x.hypot(y);
        if speed < START {
            return None;
        }
        let held = FASTEST.min(speed) / speed;
        Some((x * held, y * held))
    }

    /// Whether a scroll is carrying on.
    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// How far the scroll carrying on goes in the frame drawn at `now`, on
    /// a display that refreshes every `refresh`. None where none is.
    ///
    /// The first frame goes a refresh's way; each after it the refreshes
    /// since the one before, counted from when the two were drawn: one
    /// for a frame drawn early or late in its refresh, more for a refresh
    /// that was missed.
    pub fn advance(&mut self, now: Instant, refresh: Duration) -> Option<Step> {
        let glide = self.glide.as_mut()?;
        let phase = match glide.told {
            Some(_) if glide.velocity.0.hypot(glide.velocity.1) < STOP => {
                self.glide = None;
                return Some(Step::LAST);
            }
            Some(_) => BlitzWheelPhase::Moved,
            None => BlitzWheelPhase::Started,
        };
        let refresh = refresh.as_secs_f64();
        let refreshes = match glide.told {
            Some(told) => (now.duration_since(told).as_secs_f64() / refresh).round(),
            None => 1.,
        };
        // The speed falls off exponentially, so what is gone in a time is
        // the same however many frames the time is cut into.
        let elapsed = refreshes.max(1.) * refresh;
        let kept = (-elapsed / TIME_CONSTANT).exp();
        let gone = TIME_CONSTANT * (1. - kept);
        let delta = (glide.velocity.0 * gone, glide.velocity.1 * gone);
        glide.velocity = (glide.velocity.0 * kept, glide.velocity.1 * kept);
        glide.told = Some(now);
        Some(Step { delta, phase })
    }

    /// Stops the scroll carrying on. The step that ends it, if any of it
    /// was told.
    pub fn stop(&mut self) -> Option<Step> {
        (self.glide.take()?.told).map(|_| Step::LAST)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use blitz_traits::events::BlitzWheelPhase;

    use super::{FASTEST, Momentum, Step, TIME_CONSTANT};

    const MS: Duration = Duration::from_millis(1);

    /// A scroll of `pixels` down every 10 ms, for 200 ms from `start`.
    /// When its last movement was made.
    fn scrolled(momentum: &mut Momentum, start: Instant, pixels: f64) -> Instant {
        momentum.touched();
        for moved in 0..=20 {
            momentum.moved(start + 10 * moved * MS, (0., pixels));
        }
        start + 200 * MS
    }

    /// Every step of the scroll carrying on, drawn at each refresh of a
    /// display refreshing every `frame`, from `from`.
    fn steps(momentum: &mut Momentum, from: Instant, frame: Duration) -> Vec<Step> {
        let mut now = from;
        std::iter::from_fn(|| {
            now += frame;
            momentum.advance(now, frame)
        })
        .collect()
    }

    #[test]
    fn a_scroll_carries_on_from_the_speed_the_fingers_lift_at_and_slows_to_a_stop() {
        let mut momentum = Momentum::default();
        // 10 pixels every 10 ms: 1000 pixels a second.
        let last = scrolled(&mut momentum, Instant::now(), 10.);
        assert!(momentum.lifted(last + 5 * MS));

        let steps = steps(&mut momentum, last + 5 * MS, 16 * MS);
        assert!(!momentum.gliding());
        assert_eq!(steps[0].phase, BlitzWheelPhase::Started);
        assert_eq!(steps.last(), Some(&Step::LAST));
        let between = &steps[1..steps.len() - 1];
        assert!((between.iter()).all(|step| step.phase == BlitzWheelPhase::Moved));
        // It goes the way the fingers went, each step shorter than the
        // one before, the time constant's worth of the speed in all.
        let moving = &steps[..steps.len() - 1];
        assert!(moving.iter().all(|step| step.delta.0 == 0.));
        assert!((moving.windows(2)).all(|pair| pair[1].delta.1 < pair[0].delta.1));
        let gone: f64 = moving.iter().map(|step| step.delta.1).sum();
        assert!((gone - 1000. * TIME_CONSTANT).abs() < 10., "{gone}");
    }

    #[test]
    fn what_is_gone_in_a_time_does_not_depend_on_the_frames_it_is_cut_into() {
        let gone_in = |frame: Duration, frames: usize| {
            let mut momentum = Momentum::default();
            let last = scrolled(&mut momentum, Instant::now(), -10.);
            momentum.lifted(last);
            let steps = steps(&mut momentum, last, frame);
            steps[..frames].iter().map(|step| step.delta.1).sum::<f64>()
        };
        // 240 ms at 60 Hz, and at 120 Hz.
        let (slow, fast) = (gone_in(16 * MS, 15), gone_in(8 * MS, 30));
        assert!(slow < 0.);
        assert!((slow - fast).abs() < 1e-6, "{slow} {fast}");
    }

    #[test]
    fn fingers_at_rest_or_slow_when_they_lift_carry_nothing_on() {
        let mut momentum = Momentum::default();
        // Lifted a while after the last movement.
        let last = scrolled(&mut momentum, Instant::now(), 10.);
        assert!(!momentum.lifted(last + 60 * MS));
        assert_eq!(momentum.advance(last + 80 * MS, 16 * MS), None);
        // 0.5 pixels every 10 ms: 50 pixels a second.
        let last = scrolled(&mut momentum, last + 500 * MS, 0.5);
        assert!(!momentum.lifted(last));
        // One movement alone tells no speed.
        momentum.touched();
        momentum.moved(last + 500 * MS, (0., 40.));
        assert!(!momentum.lifted(last + 500 * MS));
        // Nor does the first after a rest, with those before it.
        let last = scrolled(&mut momentum, last + 1000 * MS, 10.);
        momentum.moved(last + 300 * MS, (0., 40.));
        assert!(!momentum.lifted(last + 300 * MS));
        // Nor do the movements of a scroll before this one.
        let last = scrolled(&mut momentum, last + 1000 * MS, 10.);
        momentum.touched();
        assert!(!momentum.lifted(last));
    }

    #[test]
    fn movements_that_arrive_together_do_not_read_as_a_great_speed() {
        let mut momentum = Momentum::default();
        let now = Instant::now();
        momentum.touched();
        for _ in 0..5 {
            momentum.moved(now, (30., 40.));
        }
        // 200 pixels in no time: taken as made in a frame, and held to
        // the fastest, in the direction they went.
        assert!(momentum.lifted(now));
        let step = momentum.advance(now, MS).expect("a step");
        let speed = step.delta.0.hypot(step.delta.1) / 0.001;
        assert!(speed < FASTEST && speed > FASTEST * 0.99, "{speed}");
        assert!((step.delta.0 / step.delta.1 - 0.75).abs() < 1e-9);
    }

    #[test]
    fn a_scroll_stopped_ends_once_if_any_of_it_was_told() {
        let mut momentum = Momentum::default();
        let last = scrolled(&mut momentum, Instant::now(), 10.);
        // Stopped before a frame told any of it: there is nothing to end.
        momentum.lifted(last);
        assert_eq!(momentum.stop(), None);
        assert!(!momentum.gliding());

        let last = scrolled(&mut momentum, last + 500 * MS, 10.);
        momentum.lifted(last);
        momentum.advance(last + 16 * MS, 16 * MS);
        assert_eq!(momentum.stop(), Some(Step::LAST));
        assert_eq!(momentum.stop(), None);
        assert_eq!(momentum.advance(last + 32 * MS, 16 * MS), None);
    }

    #[test]
    fn fingers_that_slow_before_they_lift_carry_on_at_the_speed_they_slowed_to() {
        let mut momentum = Momentum::default();
        let start = Instant::now();
        // 12 pixels every 8 ms (1500 pixels a second), then slowing.
        momentum.touched();
        let moved = [[12.; 12].as_slice(), &[6., 4., 3., 2.]].concat();
        for (at, pixels) in moved.iter().enumerate() {
            momentum.moved(start + 8 * at as u32 * MS, (0., *pixels));
        }
        let last = start + 8 * (moved.len() as u32 - 1) * MS;
        assert!(momentum.lifted(last + 8 * MS));
        let step = momentum.advance(last + 8 * MS, MS).expect("a step");
        let speed = step.delta.1 / 0.001;
        assert!(speed > 400. && speed < 600., "{speed}");
    }

    /// A frame is shown at a refresh, whenever in it it was drawn: the
    /// scroll goes as far in each, and twice as far in one shown after a
    /// refresh that was missed.
    #[test]
    fn a_scroll_goes_on_by_the_refreshes_its_frames_are_shown_at() {
        let refresh = Duration::from_micros(8333);
        let glide = || {
            let mut momentum = Momentum::default();
            let last = scrolled(&mut momentum, Instant::now(), 10.);
            momentum.lifted(last);
            (momentum, last)
        };
        let (mut even, lifted) = glide();
        let even: Vec<f64> = (0..8)
            .map(|frame| {
                let now = lifted + refresh * frame;
                even.advance(now, refresh).expect("a step").delta.1
            })
            .collect();

        // The first frame drawn just after the lift, the others early and
        // late in their refreshes, and the fifth refresh missed.
        let (mut uneven, lifted) = glide();
        let early_and_late: [i64; 8] = [0, 2500, -1500, 1500, 0, -1000, 2000, 0];
        let mut steps = Vec::new();
        for (frame, off) in early_and_late.iter().enumerate() {
            if frame == 4 {
                continue;
            }
            let at = refresh * frame as u32;
            let now = match *off < 0 {
                true => lifted + at - Duration::from_micros(off.unsigned_abs()),
                false => lifted + at + Duration::from_micros(*off as u64),
            };
            let now = now.max(lifted + Duration::from_micros(50));
            steps.push(uneven.advance(now, refresh).expect("a step").delta.1);
        }
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(close(steps[0], even[0]), "{steps:?} {even:?}");
        assert!((0..4).all(|frame| close(steps[frame], even[frame])));
        assert!(close(steps[4], even[4] + even[5]), "{steps:?} {even:?}");
        assert!((5..7).all(|frame| close(steps[frame], even[frame + 1])));
    }
}
