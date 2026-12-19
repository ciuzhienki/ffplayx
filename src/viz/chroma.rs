//! A chromagram folds pitches from different octaves into twelve lanes from C at the bottom to B at the top.

use super::history::{History, levels};
use super::spectrum::color;
use super::windowed::Windowed;
use super::{Frame, SAMPLE_SCALE, Samples, Visualizer};

pub struct Chroma {
    history: History,
    spectrum: Windowed<1>,
    levels: [[f32; 2]; 12],
}

impl Chroma {
    pub fn new() -> Self {
        Self {
            history: History::default(),
            spectrum: Windowed::hann(),
            levels: [[0.0; 2]; 12],
        }
    }

    /// Locate the peaks between bins before folding the octaves. The two channels contribute power separately, so a note in opposite phase still shows.
    fn analyze(&mut self, samples: Samples<'_>, len: usize) -> [[f32; 2]; 12] {
        let mut power = [[0.0; 2]; 12];
        if samples.is_silent() || !samples.sample_rate.is_finite() || samples.sample_rate <= 0.0 {
            return power;
        }
        let padded = len * 2;
        let bin_hz = samples.sample_rate / padded as f32;
        let bins = ((4200.0 / bin_hz) as usize).min(padded / 2);
        let mono = samples.left == samples.right;
        // A sine at full scale has a peak of a quarter of the window length under the Hann window.
        let scale = (4.0 / (len as f32 * SAMPLE_SCALE)).powi(2);
        for (ch, channel) in [samples.left, samples.right]
            .into_iter()
            .enumerate()
            .take(if mono { 1 } else { 2 })
        {
            let [spectrum] = self.spectrum.transform(channel, len, padded);
            let peak = spectrum
                .iter()
                .take(bins + 1)
                .skip((50.0 / bin_hz).floor() as usize)
                .map(|b| b.norm_sqr())
                .fold(0.0, f32::max);
            // Reject the secondary peaks of the Hann window. Its first side lobe is about 31 dB below the main peak.
            let floor = (peak * 0.001).max(1e-10 / scale);
            for (k, &[left, center, right]) in spectrum.array_windows::<3>().take(bins).enumerate()
            {
                let p = center.norm_sqr();
                if p < floor || p <= left.norm_sqr() || p < right.norm_sqr() || !p.is_finite() {
                    continue;
                }
                let (a, b, c) = (left.norm_sqr().sqrt(), p.sqrt(), right.norm_sqr().sqrt());
                let shift = 0.5 * (c - a) / ((b - a) + (b - c));
                let hz = (k as f32 + 1.0 + shift) * bin_hz;
                if !(50.0..=4200.0).contains(&hz) {
                    continue;
                }
                let pitch = 69.0 + 12.0 * (hz / 440.0).log2();
                // Let a slide move between neighboring notes, keeping a tuned note in its own lane.
                let low = pitch as usize;
                let t = pitch - low as f32;
                let f = t * t * (3.0 - 2.0 * t);
                for (note, weight) in [(low, 1.0 - f), (low + 1, f)] {
                    if let Some(value) = power.get_mut(note % 12).and_then(|pair| pair.get_mut(ch))
                    {
                        *value += p * scale * weight;
                    }
                }
            }
        }
        if mono {
            for [left, right] in &mut power {
                *right = *left;
            }
        }
        power
    }
}

impl Default for Chroma {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Chroma {
    fn window_len(&self, _: u32, _: u32, rate: f32) -> usize {
        ((rate * 0.16) as usize)
            .clamp(256, 16_384)
            .next_power_of_two()
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }
        let Some(steps) = self.history.cadence.advance(elapsed) else {
            return;
        };
        let len = self.window_len(width, height, samples.sample_rate);
        let current = self.analyze(samples, len).map(|p| levels(p, 11.0));
        let columns = self.history.advance(frame, steps);
        let count = columns.len();
        for (i, x) in columns.enumerate() {
            let t = (i + 1) as f32 / count as f32;
            // The analysis window already spans several frames. Interpolate within the measured interval, with no added hold after a note stops.
            let mut notes = self.levels;
            for (pair, new) in notes.iter_mut().zip(current) {
                for (v, target) in pair.iter_mut().zip(new) {
                    *v += (target - *v) * t;
                }
            }
            for y in 0..height {
                let at = (height as f32 - y as f32 - 0.5) * 12.0 / height as f32;
                let note = at as usize;
                let Some(&[l, r]) = notes.get(note) else {
                    continue;
                };
                let distance = (at - note as f32 - 0.5).abs() * 2.0;
                let width = 0.10 + 0.82 * l.max(r) / 255.0;
                let body = (1.0 - (distance / width).powi(2)).max(0.0);
                let core = (1.0 - distance * 10.0).max(0.0);
                let light = 0.54 * body * body + 0.46 * core;
                frame.set(x, y, color((l * light) as u8, (r * light) as u8));
            }
        }
        self.levels = current;
    }

    fn set_period(&mut self, period: f64) {
        self.history.cadence.set_period(period);
    }

    fn reset(&mut self) {
        self.history.reset();
        self.levels.fill([0.0; 2]);
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    fn tone(hz: f32, rate: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| 0.5 * (TAU * hz * i as f32 / rate).sin())
            .collect()
    }

    #[test]
    fn a_note_stays_in_its_lane_across_octaves_rates_and_reversed_polarity() {
        let mut chroma = Chroma::new();
        for sample_rate in [44_100.0, 48_000.0, 96_000.0] {
            let len = chroma.window_len(320, 240, sample_rate);
            for (hz, note) in [
                (55.0, 9),
                (220.0, 9),
                (440.0, 9),
                (523.25, 0),
                (1975.53, 11),
            ] {
                let left = tone(hz, sample_rate, len);
                let right: Vec<_> = left.iter().map(|v| -v).collect();
                let power = chroma.analyze(
                    Samples {
                        left: &left,
                        right: &right,
                        sample_rate,
                    },
                    len,
                );
                assert!(
                    power[note][0] > 0.15 && power[note][0] == power[note][1],
                    "{hz} Hz at {sample_rate}: {power:?}"
                );
                assert!(
                    power[note][0] > 0.96 * power.iter().map(|p| p[0]).sum::<f32>(),
                    "{hz} Hz at {sample_rate}: {power:?}"
                );
            }
        }
    }

    #[test]
    fn each_note_keeps_its_channel_color_and_stops_with_the_sound() {
        let mut chroma = Chroma::new();
        let mut frame = Frame::new(64, 252);
        let sample_rate = 48_000.0;
        let len = chroma.window_len(64, 252, sample_rate);
        let left = tone(261.63, sample_rate, len);
        let right = tone(392.0, sample_rate, len);
        let chord = Samples {
            left: &left,
            right: &right,
            sample_rate,
        };
        chroma.draw(chord, 0.02, &mut frame);
        // C at the bottom, G seven lanes higher.
        let [r, g, b] = frame.get(0, 241);
        assert!(r > 200 && g == 0 && b == r / 2);
        let [r, g, b] = frame.get(0, 94);
        assert!(g > 200 && r == 0 && b == g / 2);
        assert_eq!(frame.get(0, 220), [0; 3]);
        frame.take_dirty();
        let silence = Samples {
            left: &[],
            right: &[],
            sample_rate,
        };
        chroma.draw(silence, 0.0, &mut frame);
        assert!(frame.take_dirty().is_empty());
        chroma.draw(silence, 0.02, &mut frame);
        assert_eq!(frame.get(1, 241), [0; 3]);
        assert_eq!(frame.get(1, 94), [0; 3]);
        chroma.reset();
        chroma.draw(silence, 0.02, &mut frame);
        assert_eq!(frame.get(0, 241), [0; 3]);
        assert_eq!(chroma.levels, [[0.0; 2]; 12]);
    }

    #[test]
    fn a_quiet_note_beside_a_louder_note_survives_in_both_channels() {
        let sample_rate = 48_000.0;
        let mut chroma = Chroma::new();
        let len = chroma.window_len(64, 252, sample_rate);
        let chord: Vec<_> = tone(440.0, sample_rate, len)
            .iter()
            .zip(tone(659.255, sample_rate, len))
            .map(|(a, e)| a + 0.05 * e)
            .collect();
        let mut frame = Frame::new(64, 252);
        chroma.draw(
            Samples {
                left: &chord,
                right: &chord,
                sample_rate,
            },
            0.02,
            &mut frame,
        );
        let [r, g, b] = frame.get(0, 157);
        assert!(r > 30 && r == g && r == b, "{r} {g} {b}");
        assert!(frame.get(0, 52)[0] > r);
    }
}
