//! The persistence spectrum: where the spectrum has been lately, glowing like the phosphor of an analog screen.

use std::cell::Cell;

use super::low_band::LogSpectrum;
use super::phosphor::{self, Phosphor};
use super::reach::Reach;
use super::{Cadence, Frame, Samples, Visualizer};

/// The decibels from the top of the picture to its bottom; FFplay shows 96 dB, from level 255 down to level 1.
const RANGE_DB: f32 = 96.0;

/// The decibels the top of the picture lies above level 255, where FFplay turns white, so that loud music keeps its peaks.
const HEADROOM_DB: f32 = 18.0;

/// What one pass of the trace leaves in a pixel.
const DEPOSIT: f32 = 3.0;

/// The spectrum as a trace from left to right, low to high pitch, as high as it is loud, which leaves a glow that fades.
///
/// Where the spectrum often goes, the glow builds up bright; where it passed once, it fades soon. Each channel leaves a glow of its own, colored as FFplay colors the spectrogram: red is the left channel, green the right, and blue their average, so where both go the glow is gray to white. As in [`Bars`](crate::viz::Bars), brightness scales linearly with height from the bottom, so lower traces fade toward black alone and toward transparent when overlaid on a spectrogram. Steady tones and hum stand out as bright peaks over the moving trace of the music, and quiet sounds that a loud one covers in the spectrogram show as their own glow below it.
///
/// Frequencies spread on a log scale from 20 Hz, and levels on a 96 dB decibel scale with 18 dB of headroom above FFplay's white. Mid and high frequencies use the analysis of [`Rdft`](crate::viz::Rdft) (with its reference height and rate), while bass frequencies below 500 Hz blend smoothly into a longer decimated, zero-padded Welch window so the logarithmic low end stays sharp and free of long polygonal segments.
pub struct Persistence {
    cadence: Cadence,
    spectrum: LogSpectrum,
    screen: Phosphor,
    reach: Reach,
}

impl Persistence {
    pub const DEFAULT_PERIOD: f64 = super::Rdft::DEFAULT_PERIOD;

    pub fn new() -> Self {
        Self {
            cadence: Cadence::default(),
            spectrum: LogSpectrum::new(),
            screen: Phosphor::default(),
            reach: Reach::default(),
        }
    }

    /// Analyzes as FFplay would for a window `height` pixels tall; see [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_height(mut self, height: Option<u32>) -> Self {
        self.spectrum.high.set_reference_height(height);
        self
    }

    /// Returns the row from the bottom, between pixels, of a level on the scale of FFplay, or `None` for silence. It may lie past either edge, where the trace leaves the picture.
    fn row(level: f32, height: u32) -> Option<f32> {
        let top = (height - 1) as f32;
        let db = 40.0 * (level / 255.0).log10() - HEADROOM_DB;
        db.is_finite().then_some((1.0 + db / RANGE_DB) * top)
    }

    /// Lays the trace of channel `ch` into the glow of `screen`: each step to the next column draws the line between their rows, and a steep line, which the beam crosses fast, glows less.
    fn trace(
        screen: &mut Phosphor,
        ch: usize,
        (width, height): (u32, u32),
        level_at: impl Fn(usize) -> f32,
    ) {
        let mut last: Option<i32> = None;
        let end = height as i32 - 1;
        for x in 0..width {
            let row = Self::row(level_at(x as usize), height).map(|r| r.floor() as i32);
            let Some(row) = row else {
                last = None;
                continue;
            };
            let (lo, hi) = match last {
                Some(prev) => (prev.min(row), prev.max(row)),
                None => (row, row),
            };
            last = Some(row);
            let each = DEPOSIT / (hi - lo + 1) as f32;
            let (lo, hi) = (lo.max(0), hi.min(end));
            if lo <= hi {
                screen.deposit(ch, x, (end - hi) as u32, (end - lo) as u32, each);
            }
        }
    }

    fn accumulate(&mut self, samples: Samples<'_>, elapsed: f64, frame: &Frame) -> bool {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return false;
        }
        let Some(step) = self.cadence.step(elapsed) else {
            return false;
        };

        self.screen.fit(width, height);
        self.screen.fade(step);
        let levels = self.spectrum.analyze(samples, height, width);
        // Levels are the square roots of magnitudes.
        let gain = self.reach.gain().sqrt();
        let peak = Cell::new(0.0f32);
        for (ch, level_at) in levels.into_iter().enumerate() {
            Self::trace(&mut self.screen, ch, (width, height), |x| {
                let level = level_at(x);
                peak.set(level.max(peak.get()));
                level * gain
            });
        }
        let top = 255.0 * 10f32.powf(HEADROOM_DB / 40.0);
        self.reach.note((peak.get() / top).powi(2));
        true
    }
}

impl Default for Persistence {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Persistence {
    fn window_len(&self, _width: u32, height: u32, sample_rate: f32) -> usize {
        self.spectrum.window_len(height, sample_rate)
    }

    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        phosphor::frame_size(width, height)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        if self.accumulate(samples, elapsed, frame) {
            self.screen.paint(frame);
        }
    }

    fn draw_intermediate(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        self.accumulate(samples, elapsed, frame);
    }

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.spectrum.high.set_reference_height(height);
    }

    fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.spectrum.high.set_reference_rate(rate);
    }

    fn set_volume(&mut self, volume: f32) {
        self.reach.set_volume(volume);
    }

    fn set_period(&mut self, period: f64) {
        self.cadence.set_period(period);
    }

    fn reset(&mut self) {
        self.cadence.reset();
        self.screen.clear();
        self.reach.reset();
    }
}

#[cfg(test)]
mod tests;
