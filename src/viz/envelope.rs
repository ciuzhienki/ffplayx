//! The stereo envelope: the peak and RMS levels over time, the left channel above the middle of the screen and the right below.

use super::history::{History, stride};
use super::reach::Reach;
use super::{Frame, Samples, Visualizer};

/// How long a window the RMS covers, in seconds: long enough that the cycles of a bass note do not ripple its edge.
const RMS_SECONDS: f32 = 0.030;

/// The color of each channel, as the spectrogram has it, and a lighter one for the RMS line.
const COLORS: [[[f32; 3]; 2]; 2] = [
    [[255.0, 0.0, 127.0], [255.0, 121.0, 184.0]],
    [[0.0, 255.0, 127.0], [100.0, 239.0, 168.0]],
];

/// Heights of the bright band and of the waveform behind it, as fractions of full scale.
#[derive(Clone, Copy, Debug, Default)]
struct Level {
    rms: f32,
    peak: f32,
}

/// Sample counts at one rate and width. The peak covers the samples of one column, so that the outline is that of the waveform itself, as audio editors draw it.
struct Timing {
    period: usize,
    peak: usize,
    rms: usize,
}

/// A short history of the peak and RMS levels of both channels.
#[derive(Default)]
pub struct Envelope {
    history: History,
    /// The RMS levels of the column before, which the line joins on to.
    previous: Option<[f32; 2]>,
    reach: Reach,
}

impl Envelope {
    pub fn new() -> Self {
        Self::default()
    }

    fn timing(&self, width: u32, rate: f32) -> Timing {
        let period = (self.history.cadence.period() * f64::from(rate)).round() as usize;
        let period = period.clamp(1, 8192);
        let hop = period.div_ceil(stride(width).max(1) as usize);
        Timing {
            period,
            peak: hop,
            rms: ((rate * RMS_SECONDS).round() as usize).clamp(hop, 8192),
        }
    }
}

/// Measures the end of `channel`. Levels over full scale stay as they are, so that the picture cuts them off without a line along its edge. Nothing holds or smooths a level after its window has passed.
fn measure(channel: &[f32], timing: &Timing) -> Level {
    let amplitudes = |window: usize| {
        let (_, now) = channel.split_at(channel.len().saturating_sub(window));
        now.iter().filter(|s| s.is_finite()).map(|s| s.abs())
    };
    let peak = amplitudes(timing.peak).fold(0.0, f32::max);
    // A short input has implicit silence to the left, including in the RMS divisor.
    let energy: f32 = amplitudes(timing.rms).map(|a| a * a).sum();
    Level {
        rms: (energy / timing.rms as f32).sqrt(),
        peak,
    }
}

/// Join adjacent measurements with a bright core and a soft edge. Fade the shortest strokes to black so silence never leaves a bright center line.
fn stroke(row: f32, from: f32, to: f32) -> f32 {
    let distance = (row - from.max(to)).max(from.min(to) - row).max(0.0);
    let core = (1.0 - distance).max(0.0);
    let glow = (1.0 - distance / 4.0).max(0.0);
    (0.7 * core + 0.3 * glow * glow) * from.max(to).min(1.0)
}

/// Returns the color `row` pixels from the middle: a darker waveform up to the peak and a band up to the RMS level with a line along its edge. Both brighten farther out.
fn shade(channel: usize, row: f32, from: f32, to: Level, radius: f32) -> [f32; 3] {
    let (rms, peak) = (to.rms * radius, to.peak * radius);
    let inside = |edge: f32| (edge - row + 0.5).clamp(0.0, 1.0) * edge.min(1.0);
    // The height alone sets the brightness, so ripples of the levels leave no stripes in the fill.
    let height = (row / radius).clamp(0.0, 1.0);
    let band = inside(rms) * (0.28 + 0.9 * height).min(0.85);
    let wave = inside(peak) * (0.22 + 0.3 * height);
    let line = 0.85 * stroke(row, from * radius, rms);
    let fill = band.max(wave) * (1.0 - line);
    let [base, light] = COLORS.get(channel).copied().unwrap_or_default();
    std::array::from_fn(|i| {
        let (base, light) = (base.get(i), light.get(i));
        fill * base.copied().unwrap_or(0.0) + line * light.copied().unwrap_or(0.0)
    })
}

fn paint(frame: &mut Frame, x: u32, previous: [f32; 2], current: [Level; 2]) {
    let height = frame.height();
    let center = (height - 1) as f32 * 0.5;
    // Full scale covers the outermost row too, so no dim line is left along the edge.
    let radius = height as f32 * 0.5;
    let ([last_left, last_right], [left, right]) = (previous, current);
    for y in 0..height.div_ceil(2) {
        let row = center - y as f32;
        let mut above = shade(0, row, last_left, left, radius);
        let mut below = shade(1, row, last_right, right, radius);
        let mirrored = height - 1 - y;
        if mirrored == y {
            // An odd height has one row in the middle, which both channels share.
            for (a, b) in above.iter_mut().zip(&mut below) {
                *a = a.max(*b);
                *b = *a;
            }
        }
        frame.set(x, y, above.map(|v| v as u8));
        frame.set(x, mirrored, below.map(|v| v as u8));
    }
}

impl Visualizer for Envelope {
    fn window_len(&self, width: u32, _: u32, rate: f32) -> usize {
        let timing = self.timing(width, rate);
        let count = stride(width).max(1) as usize;
        timing.period - timing.period / count + timing.rms.max(timing.peak)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }
        let Some(steps) = self.history.cadence.advance(elapsed) else {
            return;
        };
        let timing = self.timing(width, samples.sample_rate);
        self.reach.note_samples([samples.left, samples.right]);
        let gain = self.reach.gain();
        let columns = self.history.advance(frame, steps);
        let count = columns.len();
        let span = timing.period * steps as usize;
        for (i, x) in columns.enumerate() {
            let back = (count - i - 1) * span / count;
            let current = [samples.left, samples.right].map(|channel| {
                let end = channel.len().saturating_sub(back);
                let level = measure(channel.split_at(end).0, &timing);
                Level {
                    rms: level.rms * gain,
                    peak: level.peak * gain,
                }
            });
            let rms = current.map(|level| level.rms);
            let previous = self.previous.replace(rms).unwrap_or(rms);
            paint(frame, x, previous, current);
        }
    }

    fn set_volume(&mut self, volume: f32) {
        self.reach.set_volume(volume);
    }

    fn set_period(&mut self, period: f64) {
        self.history.cadence.set_period(period);
    }

    fn reset(&mut self) {
        self.history.reset();
        self.previous = None;
        self.reach.reset();
    }
}

#[cfg(test)]
mod tests;
