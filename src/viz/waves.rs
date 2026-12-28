//! A stereo oscilloscope. Both traces share a trigger so the time between them stays visible.

use super::phosphor::{self, Phosphor};
use super::reach::{Reach, is_past};
use super::{Cadence, Frame, Samples, Visualizer};

/// A sweep covers 20 ms whatever the display rate. Leave room in the tap for two more sweeps to find the trigger and for the stage to catch up.
fn sweep(sample_rate: f32) -> usize {
    ((sample_rate * 0.020).round() as usize).clamp(1, 8191)
}

/// Points across a sweep used to recognize its shape at the next rising crossing.
const POINTS: usize = 64;

/// Traces both channels on the same time and amplitude scales, with a short afterglow.
pub struct Waves {
    cadence: Cadence,
    screen: Phosphor,
    trigger: Trigger,
    reach: Reach,
}

#[derive(Default)]
struct Trigger {
    right: bool,
    previous: Option<[f32; POINTS]>,
}

fn sample(channel: &[f32], at: f32) -> f32 {
    let i = at as usize;
    match channel.get(i..) {
        Some([a, b, ..]) => a + (b - a) * (at - i as f32),
        Some([a]) => *a,
        _ => 0.0,
    }
}

impl Trigger {
    /// Pick one channel and stay with it until the other is clearly louder. Adding the two would lose the trigger for sound in opposite phase.
    fn channel<'a>(&mut self, left: &'a [f32], right: &'a [f32]) -> &'a [f32] {
        let energy = |channel: &[f32]| channel.iter().map(|s| s * s).sum::<f32>();
        let (current, other) = if self.right {
            (right, left)
        } else {
            (left, right)
        };
        if energy(other) > 2.0 * energy(current) {
            self.right = !self.right;
            self.previous = None;
        }
        if self.right { right } else { left }
    }

    /// Center the sweep on a rising zero crossing. Of several crossings in one cycle, prefer the one that lines the wave up with the previous sweep. A small bias toward the present lets a new note take over.
    fn start(&mut self, channel: &[f32], span: usize) -> f32 {
        let latest = channel.len() - 1 - span;
        let half = span as f32 * 0.5;
        let shape = |start: f32| -> [f32; POINTS] {
            let mut points = std::array::from_fn(|i| {
                sample(channel, start + i as f32 * span as f32 / POINTS as f32)
            });
            let norm = points.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                for x in &mut points {
                    *x /= norm;
                }
            }
            points
        };
        let mut best = f32::NEG_INFINITY;
        let mut start = latest as f32;
        for (i, &[a, b]) in channel.array_windows::<2>().enumerate() {
            if !(a <= 0.0 && b > 0.0) {
                continue;
            }
            let offset = i as f32 - a / (b - a) - half;
            if !(0.0..=latest as f32).contains(&offset) {
                continue;
            }
            let similarity = self.previous.as_ref().map_or(0.0, |prev| {
                prev.iter().zip(shape(offset)).map(|(a, b)| a * b).sum()
            });
            let score = similarity + 0.15 * offset / span as f32;
            if score > best {
                best = score;
                start = offset;
            }
        }
        self.previous = Some(shape(start));
        start
    }
}

fn feather(distance: f32) -> f32 {
    let core = (1.0 - distance).max(0.0);
    let halo = 1.0 - distance / 6.0;
    core + 0.2 * halo * halo
}

impl Waves {
    pub fn new() -> Self {
        Self {
            cadence: Cadence::default(),
            screen: Phosphor::waveform(),
            trigger: Trigger::default(),
            reach: Reach::default(),
        }
    }

    /// Keep the peaks between pixel boundaries, even when many samples fall in a single column. A wave over full scale leaves the picture and comes back, rather than run flat along the edge.
    fn trace(&mut self, ch: usize, channel: &[f32], start: f32, span: usize, size: (u32, u32)) {
        let (width, height) = size;
        let center = (height - 1) as f32 * 0.5;
        let gain = self.reach.gain();
        let row = |s: f32| {
            let s = s * gain;
            if s.is_finite() {
                // Far enough out that no glow comes back in.
                let out = if is_past(s) { 8.0 * s.signum() } else { 0.0 };
                center - s * center - out
            } else {
                center
            }
        };
        let mut last = start;
        let mut from = row(sample(channel, start));
        for x in 0..width {
            let end = start + (x + 1) as f32 * span as f32 / width as f32;
            let to = row(sample(channel, end));
            let (mut top, mut bottom) = (from.min(to), from.max(to));
            if let Some(inside) = channel.get(last as usize + 1..=end as usize) {
                for &s in inside {
                    let y = row(s);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
            // A bright fine core and a soft halo. Where the beam moves fast, spread its light over the height of the stroke.
            let rise = bottom - top;
            let light = 6.0 / (1.0 + 0.16 * rise).sqrt();
            // Of the stroke and the feather around it, only what lies in the picture.
            let end_row = height as f32 - 1.0;
            if top > end_row + 6.0 || bottom < -6.0 {
                from = to;
                last = end;
                continue;
            }
            let inside = top <= end_row && bottom >= 0.0;
            let first = top.max(0.0).ceil() as u32;
            let last_row = bottom.max(0.0).min(end_row) as u32;
            if inside {
                self.screen.stroke(ch, x, first, last_row, light * 1.2);
            }
            // Feather the two ends. Steep strokes also cast light to either side.
            if top > 0.0 {
                for y in first.saturating_sub(6)..first.min(height) {
                    self.screen
                        .stroke(ch, x, y, y, light * feather(top - y as f32));
                }
            }
            if bottom < end_row {
                let below = if bottom < 0.0 { 0 } else { last_row + 1 };
                for y in below..=((bottom + 6.0) as u32).min(height - 1) {
                    self.screen
                        .stroke(ch, x, y, y, light * feather(y as f32 - bottom));
                }
            }
            if inside && rise > 1.0 {
                let halo = light * 0.18 * (1.0 - rise.recip());
                for neighbor in [x.wrapping_sub(1), x + 1] {
                    self.screen.stroke(ch, neighbor, first, last_row, halo);
                }
            }
            from = to;
            last = end;
        }
    }

    fn accumulate(&mut self, samples: Samples<'_>, elapsed: f64, frame: &Frame) -> bool {
        let size = (frame.width(), frame.height());
        if size.0 == 0 || size.1 == 0 {
            return false;
        }
        let Some(step) = self.cadence.step(elapsed) else {
            return false;
        };
        if self.screen.fit(size.0, size.1) {
            self.trigger = Trigger::default();
        }
        self.screen.fade(step);
        let window = self.window_len(size.0, size.1, samples.sample_rate);
        let (left, right) = samples.newest(window);
        self.reach.note_samples([left, right]);
        let audible = |channel: &[f32]| {
            channel
                .iter()
                .any(|s| s.is_finite() && s.abs() >= 1.0 / super::SAMPLE_SCALE)
        };
        if left.len() < 2 || !(audible(left) || audible(right)) {
            self.trigger = Trigger::default();
            return true;
        }
        let span = sweep(samples.sample_rate).min(left.len() - 1);
        let channel = self.trigger.channel(left, right);
        let start = self.trigger.start(channel, span);
        for (ch, channel) in [left, right].into_iter().enumerate() {
            // A sound outside the selected sweep must not light a flat line at zero.
            let range = start as usize..=(start + span as f32).ceil() as usize;
            if channel.get(range).is_some_and(audible) {
                self.trace(ch, channel, start, span, size);
            }
        }
        true
    }
}

impl Default for Waves {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Waves {
    /// A 40 ms search covers a full cycle down to 25 Hz. The last sample closes the right edge of the sweep.
    fn window_len(&self, _: u32, _: u32, sample_rate: f32) -> usize {
        3 * sweep(sample_rate) + 1
    }

    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        phosphor::frame_size(width, height)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        if self.accumulate(samples, elapsed, frame) {
            self.screen.paint_waves(frame);
        }
    }

    fn draw_intermediate(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        self.accumulate(samples, elapsed, frame);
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
        self.trigger = Trigger::default();
        self.reach.reset();
    }
}

#[cfg(test)]
mod tests;
