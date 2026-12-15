//! Repaint coalescing for streams that deliver updates as they arrive.
//! Terminal frames already arrive coalesced by the daemon's session loop.

use std::time::Duration;

/// What [`NotifyCoalescer::on_event`] wants done for the event just folded.
/// The fold itself always happens before this is consulted -- only the
/// `cx.notify()` (re-layout + repaint request) is coalesced, never the state
/// application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyDecision {
    /// Leading edge: notify immediately (a lone event renders with no added
    /// latency).
    Notify,
    /// The event landed inside the window with no flush armed yet: arm a
    /// one-shot trailing flush after this delay, which guarantees the burst's
    /// last event reaches the screen within the window.
    Arm(Duration),
    /// A trailing flush is already armed and will cover this event too.
    Pending,
}
