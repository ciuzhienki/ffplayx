//! The reassigned spectrogram: a spectrogram whose energy moves to where the phase of the spectrum places it.

use std::f64::consts::TAU;

use super::low_band::{CROSSOVER_HI, Decimator, Layout};
use super::spectrum::Analyzer;
use super::windowed::{Windowed, widen};
use super::{Cadence, Frame, Samples, Visualizer};

mod analysis;
mod axis;
mod paint;
mod parallel;

use axis::Axis;

/// The most columns that energy may move back or ahead in time; a longer window than the columns of a slow display allow moves less far.
const MAX_REACH: usize = 24;

/// Use about 213 ms at 48 kHz. This samples the bass at 4.69 Hz before padding, independent of screen size.
const BASS_LEN: usize = 1280;

struct Channel {
    windowed: Windowed<3>,
    decimator: Decimator,
    moves: Vec<Move>,
    ring: Vec<Vec<f32>>,
}

struct Band {
    channels: [Channel; 2],
    axis: Axis,
}

impl Band {
    fn new(windowed: fn() -> Windowed<3>) -> Self {
        Self {
            channels: std::array::from_fn(|_| Channel {
                windowed: windowed(),
                decimator: Decimator::default(),
                moves: Vec::new(),
                ring: Vec::new(),
            }),
            axis: Axis::default(),
        }
    }
}

/// How far in bins of the window, before padding, the energy of a bin may move in frequency: across the main lobe of a tone, 1.43 bins either way under the Welch window, and into its first side lobes, whose energy belongs to the tone too. Further out, and below a low tone, where the leakage of its mirror at negative frequencies mixes in, the phase misplaces energy.
const MAX_BIN_SHIFT: f64 = 2.0;

/// The quietest level of a bin that moves, on the scale of FFplay where 255 is the loudest; below it the phase is too noisy to place the energy, which stays where a spectrogram draws it.
const MIN_LEVEL: f64 = 3.0;

/// Keep the time axis at full width. A taller display stretches the pitch axis only.
const MAX_ROWS: u32 = 720;

/// Small windows need more padding to keep noise from breaking into isolated points.
fn padding(len: usize) -> usize {
    if len > 1024 { 2 } else { 4 }
}

/// Where the energy of a bin goes: a column from the middle, fractional, a span of rows, counted from the middle of the bottom row, which is a point where the phase places the energy.
#[derive(Clone, Copy, Debug)]
struct Move {
    column: f32,
    rows: (f32, f32),
    energy: f32,
}

/// A spectrogram of sharp lines, by the reassignment method of time-frequency analysis.
///
/// A spectrogram draws the energy of each bin at the middle of its window and of its band, so a tone spreads over several rows and a click over several columns. This one moves the energy of each bin to the frequency that the phase of the spectrum gives it, and to the moment within the window that the energy comes from, so tones, glides, and vibrato draw as thin lines and drum hits as thin strokes. Moving energy back in time redraws the newest few columns as later windows add to them.
///
/// Rows follow pitch from 20 Hz at the bottom, with equal space per octave. Screen height sets the frequency range. The short window grows to at most 2048 samples at 48 kHz. Frequencies and times use the actual rate of the samples, so a file rate change never resizes the transform. The longer window resolves nearby bass tones. Colors are those of FFplay: red is the left channel, green the right, and blue their average, so centered sound draws gray to white.
pub struct Reassigned {
    cadence: Cadence,
    xpos: u32,
    /// Sizes the window as FFplay does; it does not analyze.
    sizing: Analyzer,
    high: Band,
    bass: Band,
    workers: parallel::Workers,
    last_paint: Option<(f32, f32, u32)>,
    /// Share of the long window at the center frequency of each row.
    bass_mix: Vec<f32>,
    levels: [Vec<u8>; 2],
    strip: Vec<[u8; 4]>,
    /// Index of the newest column within each channel's energy ring.
    reach: usize,
    ahead: usize,
    height: u32,
    /// Columns drawn since the last reset, which a redraw may reach back to.
    drawn: usize,
    /// Consecutive columns with no new energy. Keep painting until the last contribution has left the ring.
    empty_steps: usize,
}

impl Reassigned {
    pub const DEFAULT_PERIOD: f64 = super::Rdft::DEFAULT_PERIOD;

    pub fn new() -> Self {
        Self {
            cadence: Cadence::default(),
            xpos: 0,
            sizing: Analyzer::new(),
            high: Band::new(Windowed::new),
            bass: Band::new(Windowed::hann),
            workers: parallel::Workers::default(),
            last_paint: None,
            bass_mix: Vec::new(),
            levels: Default::default(),
            strip: Vec::new(),
            reach: 0,
            ahead: 0,
            height: 0,
            drawn: 0,
            empty_steps: 0,
        }
    }

    /// Uses the frequency range of FFplay at `height` pixels. See [`Rdft`](crate::viz::Rdft).
    pub fn with_reference_height(mut self, height: Option<u32>) -> Self {
        self.sizing.set_reference_height(height);
        self
    }

    pub fn cursor(&self) -> u32 {
        self.xpos
    }

    fn short_len(&self, height: u32, rate: f32) -> usize {
        // Allow the window to span two nominal columns even at high output rates.
        // The display still selects a smaller window on small screens.
        let samples = (f64::from(rate) * 2.0 * Self::DEFAULT_PERIOD).ceil() as usize;
        let limit = samples.clamp(2048, 8192).next_power_of_two();
        self.sizing.window_len(height, rate).min(limit)
    }

    /// Keep the original window alone where it already spans as much time as the bass analysis.
    fn bass_layout(&self, height: u32, rate: f32) -> Option<Layout> {
        let layout = Layout::new(rate, BASS_LEN);
        let short = self.short_len(height, rate);
        (rate >= 8000.0 && short < layout.decimated_len * layout.decim).then_some(layout)
    }

    fn channels_mut(&mut self) -> impl Iterator<Item = &mut Channel> {
        self.high.channels.iter_mut().chain(&mut self.bass.channels)
    }
}

impl Channel {
    /// Contributions to one channel keep their original bin order, independent of the other transforms.
    fn accumulate(&mut self, reach: usize, ahead: usize) {
        // Keep the short window's original coordinates so added history does not change the rounding of fractional columns. Offset only the integer index.
        let history = (reach - ahead) as isize;
        for &Move {
            column,
            rows: (lo, hi),
            energy,
        } in &self.moves
        {
            let c = column + ahead as f32;
            let c0 = floor(c);
            let fc = c - c0;
            let index = history + c0 as isize;
            let row = floor(lo);
            let fr = lo - row;
            for (dc, wc) in [(0, 1.0 - fc), (1, fc)] {
                if wc == 0.0 {
                    continue;
                }
                let Some(col) = self.ring.get_mut((index + dc) as usize) else {
                    continue;
                };
                let value = energy * wc;
                if hi == lo {
                    // Most bins land between two neighboring rows. Only the edges may have a single visible row.
                    if row < 0.0 {
                        if let Some(first) = col.first_mut() {
                            *first += value * fr;
                        }
                    } else if let Some([first, rest @ ..]) = col.get_mut(row as usize..) {
                        *first += value * (1.0 - fr);
                        if let Some(second) = rest.first_mut() {
                            *second += value * fr;
                        }
                    }
                } else {
                    // A bin without a reliable phase contributes in proportion to the overlap with each row.
                    let span = hi - lo;
                    let mut row = floor(lo + 0.5).max(0.0);
                    while row - 0.5 < hi {
                        let inside = (row + 0.5).min(hi) - (row - 0.5).max(lo);
                        if let Some(cell) = col.get_mut(row as usize) {
                            *cell += value * (inside / span);
                        }
                        row += 1.0;
                    }
                }
            }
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
    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        (width, height.min(MAX_ROWS))
    }

    fn window_len(&self, _width: u32, height: u32, sample_rate: f32) -> usize {
        self.bass_layout(height, sample_rate).map_or_else(
            || self.short_len(height, sample_rate),
            |layout| layout.input_len,
        )
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }
        let Some(columns) = self.cadence.advance(elapsed) else {
            return;
        };

        let len = self.short_len(height, samples.sample_rate);
        let input = self.window_len(width, height, samples.sample_rate);
        let hop = self.cadence.period() * f64::from(samples.sample_rate.max(1.0));
        let delay = if input > len {
            (input - len) as f64 / (2.0 * hop)
        } else {
            f64::INFINITY
        };
        // Both windows end at the same sample. Only the past grows with the longer window.
        let columns_for = |n: usize| ((n as f64 / hop).ceil() as usize).clamp(1, MAX_REACH);
        let reach = columns_for(input - len / 2);
        let ahead = columns_for(len / 2);
        let capacity = reach + 1 + ahead;
        if (reach, ahead, height) != (self.reach, self.ahead, self.height) {
            self.reach = reach;
            self.ahead = ahead;
            self.height = height;
            for channel in self.channels_mut() {
                channel.ring = vec![vec![0.0; height as usize]; capacity];
            }
            self.drawn = 0;
            self.empty_steps = 0;
            self.last_paint = None;
        }
        let w = self.sizing.weight(height, len);
        for i in 0..columns.min(width) {
            if self.xpos >= width {
                self.xpos = 0;
            }
            for channel in self.channels_mut() {
                channel.ring.rotate_left(1);
                if let Some(last) = channel.ring.last_mut() {
                    last.fill(0.0);
                }
            }
            if i == 0 {
                self.analyze(samples, height);
            } else {
                // A single draw can cover several columns of the same samples.
                for channel in self.channels_mut() {
                    channel.accumulate(reach, ahead);
                }
            }
            self.empty_steps = if self
                .high
                .channels
                .iter()
                .chain(&self.bass.channels)
                .all(|c| c.moves.is_empty())
            {
                self.empty_steps.saturating_add(1)
            } else {
                0
            };
            self.paint(frame, w, delay as f32);
            self.xpos += 1;
            self.drawn += 1;
        }
    }

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.sizing.set_reference_height(height);
    }

    fn set_period(&mut self, period: f64) {
        self.cadence.set_period(period);
    }

    fn reset(&mut self) {
        self.cadence.reset();
        self.xpos = 0;
        self.drawn = 0;
        self.empty_steps = 0;
        self.last_paint = None;
        for channel in self.channels_mut() {
            for column in &mut channel.ring {
                column.fill(0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests;
