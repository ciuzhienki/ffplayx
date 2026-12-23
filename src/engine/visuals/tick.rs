//! What the page asks for when it asks for a draw, and when it asks, by which the visuals step.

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

/// What the page asks for on an animation frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameQuery {
    pub width: u32,
    pub height: u32,
    pub screen_height: u32,
    /// The page shows the picture, rather than the visuals.
    pub show_video: bool,
    /// The picture can come in planes, which the page converts with WebGL.
    pub prefer_yuv: bool,
    /// A hidden window may still receive animation frames on some desktops.
    pub hidden: bool,
    /// The canvas may have missed an incremental update, so send the whole picture.
    pub repaint: bool,
    /// The time of the animation frame that asks, in milliseconds of the page's clock, or `None` where the page does not say.
    pub page_ms: Option<f64>,
    /// The frame of the display in milliseconds, as the page estimates it, which columns lock to, or `None` while it has no steady one.
    pub frame_ms: Option<f64>,
}
