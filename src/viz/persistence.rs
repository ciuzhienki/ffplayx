//! The persistence spectrum: where the spectrum has been lately, glowing like the phosphor of an analog screen.

use super::low_band::{LowBand, LowMap};
use super::phosphor::{self, MAX_PERIODS_PER_DRAW, Phosphor};
use super::spectrum::{Analyzer, Bands, Scale};
use super::{Frame, Samples, Visualizer};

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
    period: f64,
    pending: f64,
    analyzer: Analyzer,
    low: LowBand,
    bands: Bands,
    low_map: LowMap,
    screen: Phosphor,
}

impl Persistence {
    pub const DEFAULT_PERIOD: f64 = 0.02;

    pub fn new() -> Self {
        Self {
            period: Self::DEFAULT_PERIOD,
            pending: 0.0,
            analyzer: Analyzer::new(),
            low: LowBand::new(),
            bands: Bands::default(),
            low_map: LowMap::default(),
            screen: Phosphor::default(),
        }
    }

    /// Analyzes as FFplay would for a window `height` pixels tall; see [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_height(mut self, height: Option<u32>) -> Self {
        self.analyzer.set_reference_height(height);
        self
    }

    /// Returns the row from the bottom, between pixels, of a level on the scale of FFplay, or `None` below the bottom.
    fn row(level: f32, height: u32) -> Option<f32> {
        let top = (height - 1) as f32;
        let db = 40.0 * (level / 255.0).log10() - HEADROOM_DB;
        if db < -RANGE_DB {
            return None;
        }
        Some(((1.0 + db / RANGE_DB) * top).clamp(0.0, top))
    }

    /// Lays the trace of channel `ch` into the glow of `screen`: each step to the next column draws the line between their rows, and a steep line, which the beam crosses fast, glows less.
    fn trace(
        screen: &mut Phosphor,
        ch: usize,
        (width, height): (u32, u32),
        level_at: impl Fn(usize) -> f32,
    ) {
        let mut last: Option<u32> = None;
        for x in 0..width {
            let row = Self::row(level_at(x as usize), height).map(|r| r as u32);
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
            screen.deposit(ch, x, height - 1 - hi, height - 1 - lo, each);
        }
    }
}

impl Default for Persistence {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Persistence {
    fn window_len(&self, _width: u32, height: u32, sample_rate: f32) -> usize {
        self.analyzer
            .window_len(height, sample_rate)
            .max(LowBand::window_len(sample_rate))
    }

    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        phosphor::frame_size(width, height)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }
        self.pending += elapsed.max(0.0);
        let due = ((self.pending + 1e-9) / self.period).floor();
        if due < 1.0 {
            return;
        }
        self.pending = if due > MAX_PERIODS_PER_DRAW {
            0.0
        } else {
            (self.pending - due * self.period).max(0.0)
        };
        let step = due.min(MAX_PERIODS_PER_DRAW) * self.period;

        self.screen.fit(width, height);
        self.screen.fade(step);
        let bins = self.analyzer.bins(height);
        let bin_hz = self.analyzer.bin_hz(height, samples.sample_rate);
        self.bands.update(Scale::Log, width, bins, bin_hz);
        let hi_levels = self.analyzer.analyze_fine(samples, height);
        let low_levels = self.low.analyze(samples, bins);
        let low_bin_hz = LowBand::bin_hz(samples.sample_rate);
        let low_bins = low_levels.first().map_or(0, Vec::len);
        self.low_map
            .update(width, bins, bin_hz, low_bin_hz, low_bins);
        for (ch, (hi, low)) in hi_levels.iter().zip(low_levels).enumerate() {
            Self::trace(&mut self.screen, ch, (width, height), |x| {
                let hi_level = self.bands.value(x, hi);
                self.low_map.blend(x, low, hi_level)
            });
        }
        self.screen.paint(frame);
    }

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.analyzer.set_reference_height(height);
    }

    fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.analyzer.set_reference_rate(rate);
    }

    fn set_period(&mut self, period: f64) {
        if period > 0.0 {
            self.period = period;
            self.pending = 0.0;
        }
    }

    fn reset(&mut self) {
        self.pending = 0.0;
        self.screen.clear();
    }
}

#[cfg(test)]
mod tests;
