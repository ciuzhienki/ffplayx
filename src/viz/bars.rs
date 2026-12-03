use super::spectrum::{Analyzer, Bands, Scale, color};
use super::{BarSlice, Frame, Rect, Samples, Visualizer};

/// Bar and gap widths in pixels.
const BAR_WIDTH: u32 = 5;
const GAP: u32 = 2;

/// Rows of the peak marker above each bar.
const CAP_ROWS: u32 = 2;

/// Bar fall speed (levels per second) and peak-marker hold time (seconds). Rising is never slowed.
const BAR_FALL: f32 = 400.0;
const CAP_HOLD: f64 = 0.4;
const CAP_FALL: f32 = 150.0;

/// Limits how many periods one call catches up on after a stall.
const MAX_PERIODS_PER_DRAW: f64 = 4.0;

/// A spectrum of vertical bars from the left edge to the right edge, drawn from the same
/// analysis as the [`Rdft`](crate::viz::Rdft) spectrogram: the newest spectrogram column, laid
/// on its side.
///
/// A bar is as tall as its level, and each row has the brightness the spectrogram gives
/// that level, so the top of a bar has the color of the spectrogram. As there, red is the left
/// channel, green the right, and blue their average: a bar with both channels is gray to
/// white, and the part only one channel reaches is red or green. Bars sink smoothly, and a
/// marker holds each peak for a moment.
pub struct Bars {
    period: f64,
    scale: Scale,
    pending: f64,
    analyzer: Analyzer,
    bands: Bands,
    bars: Vec<Bar>,
    /// Whether the frame shows `bars`; false after a reset, when everything is drawn.
    painted: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Bar {
    /// Shown level of the left and right channel.
    levels: [f32; 2],
    peak: f32,
    hold: f64,
    peak_color: [u8; 3],
    /// What the frame shows for this bar.
    shown: Look,
}

/// The rows a bar covers: the height of each channel, and its peak marker if any.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    heights: [u32; 2],
    cap: Option<(u32, [u8; 3])>,
}

impl Look {
    /// Returns the rows from the bottom that differ between `self` and `other`.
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
            // The level this row stands for, rounded up so a lit row is never black.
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
    pub const DEFAULT_PERIOD: f64 = 0.02;

    pub fn new() -> Self {
        Self {
            period: Self::DEFAULT_PERIOD,
            scale: Scale::Linear,
            pending: 0.0,
            analyzer: Analyzer::new(),
            bands: Bands::default(),
            bars: Vec::new(),
            painted: false,
        }
    }

    /// Analyzes as FFplay would for a window `height` pixels tall; see
    /// [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_height(mut self, height: Option<u32>) -> Self {
        self.analyzer.set_reference_height(height);
        self
    }

    /// Analyzes as FFplay would for audio at `rate` Hz; see [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_rate(mut self, rate: f32) -> Self {
        self.analyzer.set_reference_rate(Some(rate));
        self
    }

    /// Spreads frequencies from left to right by `scale`.
    pub fn with_scale(mut self, scale: Scale) -> Self {
        self.scale = scale;
        self
    }

    /// Returns how many bars fit in `width` pixels.
    fn count(width: u32) -> usize {
        ((width + GAP) / (BAR_WIDTH + GAP)).max(1) as usize
    }

    /// Returns the columns of bar `i` of `n`, spread evenly over `width`.
    fn columns(i: usize, n: usize, width: u32) -> (u32, u32) {
        let start = (i as u64 * u64::from(width) / n as u64) as u32;
        let end = ((i as u64 + 1) * u64::from(width) / n as u64) as u32;
        (start, end.saturating_sub(GAP).max(start + 1).min(width))
    }

    /// Moves the shown levels and peaks toward `targets` over `step` seconds.
    fn settle(bar: &mut Bar, targets: [u8; 2], step: f64) {
        let fall = BAR_FALL * step as f32;
        for (level, target) in bar.levels.iter_mut().zip(targets) {
            *level = f32::from(target).max(*level - fall);
        }
        let top = bar.levels[0].max(bar.levels[1]);
        if top >= bar.peak {
            bar.peak = top;
            bar.hold = CAP_HOLD;
            bar.peak_color = color(bar.levels[0] as u8, bar.levels[1] as u8);
        } else if bar.hold > 0.0 {
            bar.hold -= step;
        } else {
            bar.peak = (bar.peak - CAP_FALL * step as f32).max(0.0);
        }
    }

    /// Returns the rows that `bar` covers in a frame `height` rows tall.
    fn look(bar: &Bar, height: u32) -> Look {
        let rows = |level: f32| (level.clamp(0.0, 255.0) * height as f32 / 255.0) as u32;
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
        self.analyzer.window_len(height, sample_rate)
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

        let n = Self::count(width);
        if self.bars.len() != n {
            self.bars = vec![Bar::default(); n];
            self.painted = false;
        }
        let bins = self.analyzer.bins(height);
        let bin_hz = self.analyzer.bin_hz(height, samples.sample_rate);
        self.bands.update(self.scale, n as u32, bins, bin_hz);
        let [left, right] = self.analyzer.analyze(samples, height);

        if !self.painted {
            frame.fill(frame.bounds(), [0, 0, 0]);
            frame.mark(frame.bounds());
            for bar in &mut self.bars {
                bar.shown = Look::default();
            }
        }
        // Neighboring bars that change are uploaded together when that wastes little.
        let mut run: Option<Rect> = None;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let targets = [self.bands.level(i, left), self.bands.level(i, right)];
            Self::settle(bar, targets, step);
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
                Some(r) if worth_merging(r, rect) => Some(union(r, rect)),
                other => {
                    if let Some(done) = other {
                        frame.mark(done);
                    }
                    Some(rect)
                }
            };
        }
        if let Some(done) = run {
            frame.mark(done);
        }
        self.painted = true;
    }

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.analyzer.set_reference_height(height);
    }

    fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.analyzer.set_reference_rate(rate);
    }

    fn draw_bars(
        &mut self,
        width: u32,
        height: u32,
        samples: Samples<'_>,
        elapsed: f64,
        out: &mut Vec<BarSlice>,
    ) -> Option<bool> {
        if width == 0 || height == 0 {
            return Some(false);
        }
        self.pending += elapsed.max(0.0);
        let due = ((self.pending + 1e-9) / self.period).floor();
        if due < 1.0 {
            return Some(false);
        }
        self.pending = if due > MAX_PERIODS_PER_DRAW {
            0.0
        } else {
            (self.pending - due * self.period).max(0.0)
        };
        let step = due.min(MAX_PERIODS_PER_DRAW) * self.period;

        let n = Self::count(width);
        if self.bars.len() != n {
            self.bars = vec![Bar::default(); n];
            self.painted = false;
        }
        let bins = self.analyzer.bins(height);
        let bin_hz = self.analyzer.bin_hz(height, samples.sample_rate);
        self.bands.update(self.scale, n as u32, bins, bin_hz);
        let [left, right] = self.analyzer.analyze(samples, height);

        let mut changed = !self.painted;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let targets = [self.bands.level(i, left), self.bands.level(i, right)];
            Self::settle(bar, targets, step);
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
        self.pending = 0.0;
        self.painted = false;
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// Returns whether uploading `a` and `b` as one rectangle copies at most twice their area;
/// each upload has a fixed cost, so a little waste is cheaper than many small uploads.
fn worth_merging(a: Rect, b: Rect) -> bool {
    let area = |r: Rect| u64::from(r.width) * u64::from(r.height);
    area(union(a, b)) <= 2 * (area(a) + area(b))
}

#[cfg(test)]
mod tests;
