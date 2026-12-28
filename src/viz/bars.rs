use super::low_band::LogSpectrum;
use super::reach::Reach;
use super::spectrum::color;
use super::{BarSlice, Cadence, Frame, Rect, Samples, Visualizer};

/// Bar and gap widths in pixels.
const BAR_WIDTH: u32 = 3;
const GAP: u32 = 1;

const CAP_ROWS: u32 = 2;

/// The level at the top of the picture, 12 dB above level 255, where FFplay turns white, so that loud music seldom pins the bars to the top: on loud masters, a bar reaches the top in about one period of six, against nearly all of them at level 255. Levels are the square root of magnitudes, so the top is `255 * 10^(12 / 40)`, twice level 255.
const TOP: f32 = 508.8;

/// Bar fall speed (heights per second) and peak-marker hold time (seconds). Rising is never slowed.
const BAR_FALL: f32 = 400.0 / 255.0;
const CAP_HOLD: f64 = 0.4;
const CAP_FALL: f32 = 150.0 / 255.0;

/// A spectrum of vertical bars from the left edge to the right edge, low to high pitch on a log scale from 20 Hz, as tall as the levels of the [`Rdft`](crate::viz::Rdft) spectrogram.
///
/// Above 500 Hz, a bar takes the loudest level of the bins of the spectrogram under it. Below, where a bar is narrower than a bin, it blends into the levels of a longer window, as the bass of [`Persistence`](crate::viz::Persistence) does, so that close bass tones stand as bars of their own rather than as one slope.
///
/// A bar is as tall as its level, on the scale of FFplay from level 0 at the bottom to 12 dB above its white at the top, where level 255 lies halfway up. Each row is as bright as it is high, so that low bars fade toward black alone and toward transparent over a spectrogram, and the marker that holds each peak for a moment has the color the spectrogram gives the level. As there, red is the left channel, green the right, and blue their average: a bar with both channels is gray to white, and the part only one channel reaches is red or green. Bars sink smoothly.
pub struct Bars {
    cadence: Cadence,
    spectrum: LogSpectrum,
    bars: Vec<Bar>,
    /// Whether the frame shows `bars`; false after a reset, when everything is drawn.
    painted: bool,
    reach: Reach,
}

#[derive(Clone, Copy, Debug, Default)]
struct Bar {
    levels: [f32; 2],
    peak: f32,
    hold: f64,
    peak_color: [u8; 3],
    shown: Look,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    heights: [u32; 2],
    cap: Option<(u32, [u8; 3])>,
}

impl Look {
    fn changed_rows(&self, other: &Self) -> Option<(u32, u32)> {
        let mut span: Option<(u32, u32)> = None;
        let mut add = |lo: u32, hi: u32| {
            if lo < hi {
                span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        };
        for (&a, &b) in self.heights.iter().zip(&other.heights) {
            add(a.min(b), a.max(b));
        }
        if self.cap != other.cap {
            for (row, _) in [self.cap, other.cap].into_iter().flatten() {
                add(row, row + CAP_ROWS);
            }
        }
        span
    }

    /// Returns the color of row `row` from the bottom of a frame `height` rows tall.
    fn color(&self, row: u32, height: u32) -> [u8; 3] {
        let [a, b] = self.heights;
        if row < a || row < b {
            // As bright as the row is high, rounded up so a lit row is never black.
            let level = ((row + 1) * 255).div_ceil(height).min(255) as u8;
            let lit = |h: u32| if row < h { level } else { 0 };
            return color(lit(a), lit(b));
        }
        match self.cap {
            Some((cap, rgb)) if (cap..cap + CAP_ROWS).contains(&row) => rgb,
            _ => [0, 0, 0],
        }
    }
}

impl Bars {
    /// The bar update period, the same as the columns of the spectrogram.
    pub const DEFAULT_PERIOD: f64 = super::Rdft::DEFAULT_PERIOD;

    pub fn new() -> Self {
        Self {
            cadence: Cadence::default(),
            spectrum: LogSpectrum::new(),
            bars: Vec::new(),
            painted: false,
            reach: Reach::default(),
        }
    }

    /// Analyzes as FFplay would for a window `height` pixels tall; see [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_height(mut self, height: Option<u32>) -> Self {
        self.spectrum.high.set_reference_height(height);
        self
    }

    /// Analyzes as FFplay would for audio at `rate` Hz; see [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_rate(mut self, rate: f32) -> Self {
        self.spectrum.high.set_reference_rate(Some(rate));
        self
    }

    fn count(width: u32) -> usize {
        ((width + GAP) / (BAR_WIDTH + GAP)).max(1) as usize
    }

    fn columns(i: usize, n: usize, width: u32) -> (u32, u32) {
        let start = (i as u64 * u64::from(width) / n as u64) as u32;
        let end = ((i as u64 + 1) * u64::from(width) / n as u64) as u32;
        (start, end.saturating_sub(GAP).max(start + 1).min(width))
    }

    /// Advances the same bar heights and peak markers for both pixel and rectangle output.
    fn advance(&mut self, width: u32, height: u32, samples: Samples<'_>, elapsed: f64) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        let Some(step) = self.cadence.step(elapsed) else {
            return false;
        };
        let n = Self::count(width);
        if self.bars.len() != n {
            self.bars.clear();
            self.bars.resize(n, Bar::default());
            self.painted = false;
        }
        let levels = self.spectrum.analyze(samples, height, n as u32);
        // Levels are the square roots of magnitudes.
        let gain = self.reach.gain().sqrt();
        let mut peak: f32 = 0.0;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let targets = levels.each_ref().map(|at| {
                let level = at(i);
                peak = peak.max(level);
                (level * gain).floor().clamp(0.0, TOP)
            });
            Self::settle(bar, targets, step);
        }
        self.reach.note((peak / TOP).powi(2));
        true
    }

    fn settle(bar: &mut Bar, targets: [f32; 2], step: f64) {
        let fall = BAR_FALL * TOP * step as f32;
        for (level, target) in bar.levels.iter_mut().zip(targets) {
            *level = target.max(*level - fall);
        }
        let top = bar.levels[0].max(bar.levels[1]);
        if top >= bar.peak {
            bar.peak = top;
            bar.hold = CAP_HOLD;
            bar.peak_color = color(
                bar.levels[0].min(255.0) as u8,
                bar.levels[1].min(255.0) as u8,
            );
        } else if bar.hold > 0.0 {
            bar.hold -= step;
        } else {
            bar.peak = (bar.peak - CAP_FALL * TOP * step as f32).max(0.0);
        }
    }

    fn look(bar: &Bar, height: u32) -> Look {
        let rows = |level: f32| (level.clamp(0.0, TOP) / TOP * height as f32) as u32;
        let cap = rows(bar.peak);
        Look {
            heights: bar.levels.map(rows),
            cap: (cap > 0).then_some((cap, bar.peak_color)),
        }
    }
}

impl Default for Bars {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Bars {
    fn window_len(&self, _width: u32, height: u32, sample_rate: f32) -> usize {
        self.spectrum.window_len(height, sample_rate)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if !self.advance(width, height, samples, elapsed) {
            return;
        }
        let n = self.bars.len();

        if !self.painted {
            frame.fill(frame.bounds(), [0, 0, 0]);
            frame.mark(frame.bounds());
            for bar in &mut self.bars {
                bar.shown = Look::default();
            }
        }
        // Neighboring bars that change are uploaded together when that wastes little: each run keeps the area that changed in it beside the rectangle around it.
        let mut run: Option<(Rect, u64)> = None;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let look = Self::look(bar, height);
            let changed = look.changed_rows(&bar.shown);
            bar.shown = look;
            // A peak marker can sit above the frame.
            let Some((lo, hi)) = changed.map(|(lo, hi)| (lo, hi.min(height))) else {
                continue;
            };
            if lo >= hi {
                continue;
            }
            let (x0, x1) = Self::columns(i, n, width);
            for row in lo..hi {
                let rect = Rect {
                    x: x0,
                    y: height - 1 - row,
                    width: x1 - x0,
                    height: 1,
                };
                frame.fill(rect, look.color(row, height));
            }
            if !self.painted {
                continue;
            }
            let rect = Rect {
                x: x0,
                y: height - hi,
                width: x1 - x0,
                height: hi - lo,
            };
            run = match run {
                Some((r, changed)) if worth_merging(r, changed, rect) => {
                    Some((r.union(rect), changed + area(rect)))
                }
                other => {
                    if let Some((done, _)) = other {
                        frame.mark(done);
                    }
                    Some((rect, area(rect)))
                }
            };
        }
        if let Some((done, _)) = run {
            frame.mark(done);
        }
        self.painted = true;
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

    fn draws_bars(&self) -> bool {
        true
    }

    fn draw_bars(
        &mut self,
        width: u32,
        height: u32,
        samples: Samples<'_>,
        elapsed: f64,
        out: &mut Vec<BarSlice>,
    ) -> Option<bool> {
        if !self.advance(width, height, samples, elapsed) {
            return Some(false);
        }
        let n = self.bars.len();

        let mut changed = !self.painted;
        for bar in &mut self.bars {
            let look = Self::look(bar, height);
            if look != bar.shown {
                changed = true;
                bar.shown = look;
            }
        }
        self.painted = true;
        if !changed {
            return Some(false);
        }

        out.clear();
        for (i, bar) in self.bars.iter().enumerate() {
            let [lh, rh] = bar.shown.heights;
            let (cap_row, cap_rgb) = bar.shown.cap.unwrap_or((0, [0, 0, 0]));
            if lh == 0 && rh == 0 && cap_row == 0 {
                continue;
            }
            let (x0, x1) = Self::columns(i, n, width);
            out.push(BarSlice {
                x: x0.min(u32::from(u16::MAX)) as u16,
                width: (x1 - x0).min(u32::from(u16::MAX)) as u16,
                left_height: lh.min(height).min(u32::from(u16::MAX)) as u16,
                right_height: rh.min(height).min(u32::from(u16::MAX)) as u16,
                cap_row: cap_row.min(height).min(u32::from(u16::MAX)) as u16,
                cap_rgb,
            });
        }
        Some(true)
    }

    fn reset(&mut self) {
        self.cadence.reset();
        self.bars.clear();
        self.painted = false;
        self.reach.reset();
    }
}

fn area(r: Rect) -> u64 {
    u64::from(r.width) * u64::from(r.height)
}

/// Returns whether uploading `run`, in which `changed` pixels changed, and `b` as one rectangle copies at most twice the pixels that changed; each upload has a fixed cost, so a little waste is cheaper than many small uploads. Against the area of `run` rather than what changed in it, a run would grow ever more wasteful, to the whole width of the frame.
fn worth_merging(run: Rect, changed: u64, b: Rect) -> bool {
    area(run.union(b)) <= 2 * (changed + area(b))
}

#[cfg(test)]
mod tests;
