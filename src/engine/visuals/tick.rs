//! When the page asks for a draw, by which the visuals step.

use std::time::Instant;

/// When a draw was asked for: by the clock of the page, which ticks with the display, where it says, or else when the request came.
#[derive(Clone, Copy, Debug)]
pub(super) enum Tick {
    Page(f64),
    Arrival(Instant),
}

impl Tick {
    /// Seconds from `earlier` to this tick, or `None` from a tick of the other clock, or one of the page that does not move on.
    pub(super) fn since(self, earlier: Self) -> Option<f64> {
        match (self, earlier) {
            (Self::Page(now), Self::Page(then)) if now > then => Some((now - then) / 1000.0),
            (Self::Arrival(now), Self::Arrival(then)) => {
                Some(now.saturating_duration_since(then).as_secs_f64())
            }
            _ => None,
        }
    }
}
