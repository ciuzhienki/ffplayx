//! The reassigned spectrogram: a spectrogram whose energy moves to where the phase of the spectrum places it.

use std::f64::consts::TAU;

use super::spectrum::{Analyzer, LOG_MIN_HZ, color};
use super::windowed::{Windowed, widen};
use super::{Frame, Rect, Samples, Visualizer};

/// Limits how many columns one call may add, as [`Rdft`](crate::viz::Rdft) does.
const MAX_COLUMNS_PER_DRAW: u32 = 4;

/// The most columns that energy may move back or ahead in time; a longer window than the columns of a slow display allow moves less far.
const MAX_REACH: usize = 6;

/// How far in bins of the window, before padding, the energy of a bin may move in frequency: across the main lobe of a tone, 1.43 bins either way under the Welch window, and into its first side lobes, whose energy belongs to the tone too. Further out, and below a low tone, where the leakage of its mirror at negative frequencies mixes in, the phase misplaces energy.
const MAX_BIN_SHIFT: f64 = 2.0;

/// The quietest level of a bin that moves, on the scale of FFplay where 255 is the loudest; below it the phase is too noisy to place the energy, which stays where a spectrogram draws it.
const MIN_LEVEL: f64 = 3.0;

/// How many times its length the window is zero-padded to, for finer bins to move from.
///
/// Each window moves the energy of each bin to one point, so with one bin per bin of the window, the points of a column are fewer than its pixels below some 2 kHz, where a bin spans several rows, and noise draws as specks on black. Bins four times as fine sample the picture densely enough that noise draws as a texture, and the lines stay as thin; up high, where a row spans whole bins of the window, the bins of the window alone do.
const PAD: usize = 4;

/// Where the energy of a bin goes: a column from the middle, fractional, a span of rows, counted from the middle of the bottom row, which is a point where the phase places the energy, and the channels, from the first to the last.
#[derive(Clone, Copy, Debug)]
struct Move {
    column: f32,
    rows: (f32, f32),
    ch: (usize, usize),
    energy: f32,
}

/// A spectrogram of sharp lines, by the reassignment method of time-frequency analysis.
///
/// A spectrogram draws the energy of each bin at the middle of its window and of its band, so a tone spreads over several rows and a click over several columns. This one moves the energy of each bin to the frequency that the phase of the spectrum gives it, and to the moment within the window that the energy comes from, so tones, glides, and vibrato draw as thin lines and drum hits as thin strokes. Moving energy back in time redraws the newest few columns as later windows add to them.
///
/// Rows follow pitch, from 20 Hz at the bottom, so each octave gets the same room; the analysis is that of [`Rdft`](crate::viz::Rdft), and with it the reference height and rate. Colors are those of FFplay: red is the left channel, green the right, and blue their average, so centered sound draws gray to white.
pub struct Reassigned {
    period: f64,
    pending: f64,
    xpos: u32,
    /// Sizes the window as FFplay does; it does not analyze.
    sizing: Analyzer,
    /// The spectra under the Welch window, its slope, and it times each sample's distance from the middle.
    windowed: Windowed<3>,
    /// Where the energy of the newest window goes.
    moves: Vec<Move>,
    /// The row of each bin of the padded window, from the middle of the bottom row.
    rows_of_bins: Vec<f64>,
    /// What `rows_of_bins` was made for: the padded length, the rate, the height, and the top frequency.
    rows_for: Option<(usize, u64, u32, u64)>,
    /// The energy of each row and channel in the columns around the newest: `reach` before it, the newest, and `reach` after it.
    ring: Vec<Vec<[f32; 2]>>,
    reach: usize,
    /// Columns drawn since the last reset, which a redraw may reach back to.
    drawn: usize,
}

impl Reassigned {
    pub const DEFAULT_PERIOD: f64 = 0.02;

    pub fn new() -> Self {
        Self {
            period: Self::DEFAULT_PERIOD,
            pending: 0.0,
            xpos: 0,
            sizing: Analyzer::new(),
            windowed: Windowed::new(),
            moves: Vec::new(),
            rows_of_bins: Vec::new(),
            rows_for: None,
            ring: Vec::new(),
            reach: 0,
            drawn: 0,
        }
    }

    /// Analyzes as FFplay would for a window `height` pixels tall; see [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_height(mut self, height: Option<u32>) -> Self {
        self.sizing.set_reference_height(height);
        self
    }

    pub fn cursor(&self) -> u32 {
        self.xpos
    }

    /// Finds where the energy of the newest window goes, into `moves`, the window zero-padded to [`PAD`] times its length.
    fn analyze(&mut self, samples: Samples<'_>, height: u32) {
        self.moves.clear();
        let rate = f64::from(samples.sample_rate);
        let len = self.sizing.window_len(height, samples.sample_rate);
        if rate <= 0.0 || len < 4 {
            return;
        }
        let padded = len * PAD;
        let bins = (self.sizing.bins(height) as usize).min(len / 2);
        let top = bins as f64 * self.sizing.bin_hz(height, samples.sample_rate);
        let bottom = LOG_MIN_HZ.min(top / 2.0);
        // The natural log of frequency that each row spans.
        let per_row = (top / bottom).ln() / f64::from(height);
        let hz_per_bin = rate / padded as f64;
        let row_of = |hz: f64| (hz / bottom).ln() / per_row - 0.5;
        let rows_for = Some((padded, rate.to_bits(), height, top.to_bits()));
        if self.rows_for != rows_for {
            self.rows_for = rows_for;
            self.rows_of_bins.clear();
            self.rows_of_bins
                .extend((0..=bins * PAD + 1).map(|k| row_of(k as f64 * hz_per_bin)));
        }
        let rows = &self.rows_of_bins;
        // Between the bins it lies between, as finely as the log needs it there.
        let row_at = |bin: f64| {
            let k = bin as usize;
            match (rows.get(k), rows.get(k + 1)) {
                (Some(&a), Some(&b)) if bin >= 32.0 => a + (b - a) * (bin - k as f64),
                _ => row_of(bin * hz_per_bin),
            }
        };
        let w = self.sizing.weight(height, len);
        let floor = (MIN_LEVEL * MIN_LEVEL / w).powi(2);
        // The energy of a bin that would draw at level 0 even alone in a pixel, which its parts and what it shares a pixel with do not exceed.
        let unseen = (1.0 / w).powi(2);
        // Each padded bin takes its part of the energy of a bin of the window.
        let part = 1.0 / PAD as f64;
        // Where several bins share a row, as up high, each gives its share, so noise is not brighter for it.
        let bins_per_row = len as f64 / rate * per_row;
        let (max_shift, max_late) = (MAX_BIN_SHIFT * PAD as f64, len as f64 / 2.0);
        // Mono sound analyzes once, for both channels.
        let same = samples.left == samples.right;
        let channels = if same { 1 } else { 2 };
        for (ch, channel) in [samples.left, samples.right]
            .into_iter()
            .enumerate()
            .take(channels)
        {
            let ch = if same { (0, 1) } else { (ch, ch) };
            let [plain, slope, timed] = self.windowed.transform(channel, len, padded);
            let mut k = 1;
            while k < bins * PAD {
                // Where a row spans a bin of the window or more, as up high, the padded bins between add nothing that shows: each bin of the window, every PAD-th, stands for those around it.
                let stride = if k % PAD == 0 && k as f64 * per_row >= PAD as f64 {
                    PAD
                } else {
                    1
                };
                let (Some(&x), Some(&d), Some(&t)) = (plain.get(k), slope.get(k), timed.get(k))
                else {
                    break;
                };
                let here = k;
                k += stride;
                let (x, d, t) = (widen(x), widen(d), widen(t));
                let power = x.norm_sqr();
                if power < unseen {
                    continue;
                }
                let k = here;
                let share = (k as f64 * hz_per_bin * bins_per_row).max(1.0);
                let energy = (power * part * stride as f64 / share) as f32;
                let shift = -(d * x.conj()).im / power * padded as f64 / TAU;
                let late = (t * x.conj()).re / power;
                let bin = k as f64 + shift;
                let hz = bin * hz_per_bin;
                if power >= floor
                    && shift.abs() <= max_shift
                    && late.abs() <= max_late
                    && hz > bottom
                    && hz < top
                {
                    let row = row_at(bin) as f32;
                    self.moves.push(Move {
                        column: (late / rate / self.period) as f32,
                        rows: (row, row),
                        ch,
                        energy,
                    });
                    continue;
                }
                // Energy that the phase cannot place, too quiet or too far, stays where a spectrogram draws it, spread over the rows of its bin.
                let half = stride as f64 / 2.0;
                let edges = (
                    ((k as f64 - half) * hz_per_bin).max(bottom),
                    ((k as f64 + half) * hz_per_bin).min(top),
                );
                if edges.1 > edges.0 {
                    let (lo, hi) = (row_at(edges.0 / hz_per_bin), row_at(edges.1 / hz_per_bin));
                    self.moves.push(Move {
                        column: 0.0,
                        rows: (lo as f32, hi as f32),
                        ch,
                        energy,
                    });
                }
            }
        }
    }

    /// Moves the columns on by one, and adds the energy of the newest window around the middle one.
    fn step(&mut self) {
        self.ring.rotate_left(1);
        if let Some(last) = self.ring.last_mut() {
            last.fill([0.0; 2]);
        }
        let reach = self.reach as f32;
        for &Move {
            column,
            rows: (lo, hi),
            ch,
            energy,
        } in &self.moves
        {
            let c = column + reach;
            let c0 = floor(c);
            let fc = c - c0;
            for (dc, wc) in [(0, 1.0 - fc), (1, fc)] {
                let Some(col) = self.ring.get_mut((c0 as isize + dc) as usize) else {
                    continue;
                };
                let mut add = |row: f32, part: f32| {
                    if let Some(cells) = col
                        .get_mut(row as usize)
                        .and_then(|c| c.get_mut(ch.0..=ch.1))
                    {
                        for cell in cells {
                            *cell += energy * wc * part;
                        }
                    }
                };
                if hi > lo {
                    // Each row of the span takes the part of it that lies within the row, from half a row below its middle to half a row above.
                    let span = hi - lo;
                    let first = floor(lo + 0.5).max(0.0);
                    let mut row = first;
                    while row - 0.5 < hi {
                        let inside = (row + 0.5).min(hi) - (row - 0.5).max(lo);
                        add(row, inside / span);
                        row += 1.0;
                    }
                } else {
                    let r0 = floor(lo);
                    let fr = lo - r0;
                    if r0 >= 0.0 {
                        add(r0, 1.0 - fr);
                    }
                    if r0 + 1.0 >= 0.0 {
                        add(r0 + 1.0, fr);
                    }
                }
            }
        }
    }

    /// Draws the newest column at the cursor and the ones before it that windows since have added to.
    fn paint(&self, frame: &mut Frame, w: f64) {
        let (width, height) = (frame.width(), frame.height());
        let ages = self.drawn.min(self.reach).min(width as usize - 1) as u32;
        let scale = (w * w) as f32;
        for age in 0..=ages {
            let x = (self.xpos + width - age) % width;
            let Some(column) = self.ring.get(self.reach - age as usize) else {
                continue;
            };
            // As in FFplay, `sqrt(w * magnitude)`, from the energy that the bins moved here.
            let level = |energy: f32| (scale * energy).sqrt().sqrt().min(255.0) as u8;
            for (y, &[left, right]) in column.iter().enumerate().take(height as usize) {
                frame.set(x, height - 1 - y as u32, color(level(left), level(right)));
            }
        }
        let first = self.xpos.checked_sub(ages);
        let spans = match first {
            Some(x) => [(x, ages + 1), (0, 0)],
            None => [
                (0, self.xpos + 1),
                (width + self.xpos - ages, ages - self.xpos),
            ],
        };
        for (x, columns) in spans {
            frame.mark(Rect {
                x,
                y: 0,
                width: columns,
                height,
            });
        }
    }
}

/// Returns `v` rounded down, as `f32::floor` does for the columns and rows of a frame, without the call to the C library that `floor` is on `x86-64`.
fn floor(v: f32) -> f32 {
    let whole = v as i32 as f32;
    whole - f32::from(u8::from(whole > v))
}

impl Default for Reassigned {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Reassigned {
    fn window_len(&self, _width: u32, height: u32, sample_rate: f32) -> usize {
        self.sizing.window_len(height, sample_rate)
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
        let columns = if due > f64::from(MAX_COLUMNS_PER_DRAW) {
            self.pending = 0.0;
            MAX_COLUMNS_PER_DRAW
        } else {
            self.pending = (self.pending - due * self.period).max(0.0);
            due as u32
        };

        let len = self.sizing.window_len(height, samples.sample_rate);
        let half = len as f64 / 2.0 / f64::from(samples.sample_rate.max(1.0));
        let reach = ((half / self.period).ceil() as usize).clamp(1, MAX_REACH);
        if reach != self.reach || self.ring.first().map(Vec::len) != Some(height as usize) {
            self.reach = reach;
            self.ring = vec![vec![[0.0; 2]; height as usize]; 2 * reach + 1];
            self.drawn = 0;
        }
        self.analyze(samples, height);
        let w = self.sizing.weight(height, len);
        for _ in 0..columns.min(width) {
            if self.xpos >= width {
                self.xpos = 0;
            }
            self.step();
            self.paint(frame, w);
            self.xpos += 1;
            self.drawn += 1;
        }
    }

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.sizing.set_reference_height(height);
    }

    fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.sizing.set_reference_rate(rate);
    }

    fn set_period(&mut self, period: f64) {
        if period > 0.0 {
            self.period = period;
            self.pending = 0.0;
        }
    }

    fn reset(&mut self) {
        self.pending = 0.0;
        self.xpos = 0;
        self.drawn = 0;
        for column in &mut self.ring {
            column.fill([0.0; 2]);
        }
    }
}

#[cfg(test)]
mod tests;
