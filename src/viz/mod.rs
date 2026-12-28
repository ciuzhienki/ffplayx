//! Audio visualizers that render into an RGBA frame buffer.
//!
//! This crate has no browser or UI dependency, so the standalone player and a future content script can share it.

mod background;
mod bars;
mod catch_up;
mod chroma;
#[cfg(test)]
mod clipped;
mod envelope;
mod frame;
mod history;
mod low_band;
mod pacing;
mod persistence;
mod phosphor;
mod rdft;
mod reach;
mod reassigned;
mod spectrum;
mod stage;
mod stereo;
mod vectorscope;
mod waves;
mod windowed;

pub(crate) use background::draw_until_ms;
pub use bars::Bars;
pub use catch_up::CatchUp;
pub use chroma::Chroma;
pub use envelope::Envelope;
pub use frame::{Blend, Frame, Rect, brightness_to_alpha};
pub use pacing::{Cadence, FrameClock, frames_per_column, wait_ms_until};
pub use persistence::Persistence;
pub use rdft::Rdft;
pub use reassigned::Reassigned;
pub use stage::{Layer, Stage, Update};
pub use stereo::Stereo;
pub use vectorscope::Vectorscope;
pub use waves::Waves;

/// FFplay draws from 16-bit samples, so float samples are scaled to that range first.
const SAMPLE_SCALE: f32 = 32768.0;

/// Compact vertical bar geometry for lightweight vector rendering on desktop canvases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarSlice {
    pub x: u16,
    pub width: u16,
    pub left_height: u16,
    pub right_height: u16,
    /// Bottom-up row of the 2-pixel peak marker, or `0` when absent.
    pub cap_row: u16,
    pub cap_rgb: [u8; 3],
}

/// Most recent audio samples of each channel, oldest first, before the volume. Full scale is 1, which decoded peaks can pass.
#[derive(Clone, Copy, Debug)]
pub struct Samples<'a> {
    pub left: &'a [f32],
    pub right: &'a [f32],
    pub sample_rate: f32,
}

impl<'a> Samples<'a> {
    /// Returns up to the newest `count` samples of each channel, as many of each.
    fn newest(self, count: usize) -> (&'a [f32], &'a [f32]) {
        let count = count.min(self.left.len()).min(self.right.len());
        let tail = |channel: &'a [f32]| channel.split_at(channel.len() - count).1;
        (tail(self.left), tail(self.right))
    }

    /// Only exact digital silence can skip an analysis without changing faint details.
    fn is_silent(self) -> bool {
        self.left
            .iter()
            .chain(self.right)
            .all(|&sample| sample == 0.0)
    }
}

/// What the visuals draw, as the statistics panel shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawStats {
    pub sample_rate: f32,
    /// Each layer, bottom first.
    pub layers: Vec<LayerStats>,
    pub draw_ms: f64,
    /// The seconds of a column, and how many display frames it spans once locked to them.
    pub column: (f64, Option<u32>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerStats {
    pub key: String,
    pub width: u32,
    pub height: u32,
    /// How many of the newest samples each picture reads, as the analysis window.
    pub window: usize,
}

pub trait Visualizer {
    /// Returns how many recent samples per channel `draw` wants for a frame of `width` by `height` pixels at `sample_rate`.
    fn window_len(&self, width: u32, height: u32, sample_rate: f32) -> usize;

    /// Returns the size of the frame to draw for a canvas of `width` by `height` pixels, which the canvas stretches to its size; a visual that redraws its whole picture each period draws fewer pixels.
    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        (width, height)
    }

    /// Draws the latest audio into `frame`, `elapsed` seconds after the previous call.
    ///
    /// The caller passes zero `elapsed` while playback is paused, and marks every changed region with [`Frame::mark`].
    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame);

    /// Advances a pixel layer while catching up. Another step follows before the target sees the frame.
    /// A visual that replaces the picture may defer painting while still updating its history.
    fn draw_intermediate(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        self.draw(samples, elapsed, frame);
    }

    /// Updates the screen reference height used to size the spectrum analysis, if supported.
    fn set_reference_height(&mut self, _height: Option<u32>) {}

    /// Updates the sample rate the spectrum is drawn for, if supported; `None` uses the rate of the samples.
    fn set_reference_rate(&mut self, _rate: Option<f32>) {}

    /// Tells the volume, from 0 to 1. The samples come from before it; a lower one brings peaks past the edge into the picture, where a visual has such.
    fn set_volume(&mut self, _volume: f32) {}

    /// Sets the seconds of a column, or of a step of bars, as [`Cadence`] gives it once it knows the display; until then, 20 ms.
    fn set_period(&mut self, _period: f64) {}

    /// Returns whether [`Visualizer::draw_bars`] draws this visual, which a target then paints as rectangles of gradients, rather than uploading the pixels of [`Visualizer::draw`].
    fn draws_bars(&self) -> bool {
        false
    }

    /// Advances a bar visualizer without writing an RGBA [`Frame`] and fills `out` with the current lit bars. Returns `Some(true)` if the bars changed, `Some(false)` if unchanged, or `None` for pixel-based visualizers.
    fn draw_bars(
        &mut self,
        _width: u32,
        _height: u32,
        _samples: Samples<'_>,
        _elapsed: f64,
        _out: &mut Vec<BarSlice>,
    ) -> Option<bool> {
        None
    }

    /// Drops state tied to the previous frame content, for example after a resize.
    fn reset(&mut self);
}
