//! A history of the stereo field. Each frequency contributes at its own position between the speakers.

use super::history::{History, levels, stride};
use super::spectrum::color;
use super::windowed::Windowed;
use super::{Frame, SAMPLE_SCALE, Samples, Visualizer};

pub struct Stereo {
    history: History,
    spectrum: Windowed<1>,
    left: Vec<f32>,
    power: Vec<[f32; 2]>,
}

impl Stereo {
    pub fn new() -> Self {
        Self {
            history: History::default(),
            spectrum: Windowed::hann(),
            left: Vec::new(),
            power: Vec::new(),
        }
    }

    fn fft_len(rate: f32) -> usize {
        ((rate * 0.075) as usize)
            .clamp(64, 8192)
            .next_power_of_two()
    }

    /// Put each frequency at its own balance, measured in screen rows. Keep both channel powers for the color. A quadratic kernel shares each bin among at most three pixels and sums to one.
    fn analyze(&mut self, samples: Samples<'_>, height: u32) {
        self.power.clear();
        self.power.resize(height as usize, [0.0; 2]);
        if samples.is_silent() {
            return;
        }
        let len = Self::fft_len(samples.sample_rate);
        let [left] = self.spectrum.transform(samples.left, len, len);
        self.left.clear();
        self.left.extend(left.iter().map(|c| c.norm_sqr()));
        let [right] = self.spectrum.transform(samples.right, len, len);
        let scale = (SAMPLE_SCALE * len as f32).recip().powi(2);
        for (&l, r) in self.left.iter().zip(right).skip(1) {
            let r = r.norm_sqr();
            if !((l + r).is_finite() && l + r > 0.0) {
                continue;
            }
            // A sound on one side alone lies on the first or last row, so the picture has no empty band there.
            let pos = r / (l + r) * (height - 1) as f32;
            let row = pos.round() as i32;
            let d = pos - row as f32;
            for (i, weight) in [
                (row - 1, 0.5 * (0.5 - d).powi(2)),
                (row, 0.75 - d * d),
                (row + 1, 0.5 * (0.5 + d).powi(2)),
            ] {
                if let Some([a, b]) = self.power.get_mut(i.clamp(0, height as i32 - 1) as usize) {
                    *a += l * scale * weight;
                    *b += r * scale * weight;
                }
            }
        }
    }
}

impl Default for Stereo {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Stereo {
    fn window_len(&self, width: u32, _: u32, rate: f32) -> usize {
        let count = stride(width).max(1);
        let extra = self.history.cadence.period() * f64::from(rate) * f64::from(count - 1)
            / f64::from(count);
        Self::fft_len(rate) + (extra.round() as usize).min(8192)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }
        let Some(steps) = self.history.cadence.advance(elapsed) else {
            return;
        };
        // Sample the movement within a display frame. Connecting peaks across frames could join entirely unrelated sounds.
        let columns = self.history.advance(frame, steps);
        let count = columns.len();
        let hop = self.history.cadence.period() * f64::from(samples.sample_rate) * f64::from(steps)
            / count as f64;
        let len = Self::fft_len(samples.sample_rate);
        let (left, right) = samples.newest(self.window_len(width, height, samples.sample_rate));
        for (i, x) in columns.enumerate() {
            let back = ((count - i - 1) as f64 * hop).round() as usize;
            let end = left.len() - back.min(left.len().saturating_sub(len));
            self.analyze(
                Samples {
                    left: left.split_at(end).0,
                    right: right.split_at(end).0,
                    sample_rate: samples.sample_rate,
                },
                height,
            );
            for (y, &power) in self.power.iter().enumerate() {
                let [l, r] = levels(power, 42.0);
                frame.set(x, y as u32, color(l as u8, r as u8));
            }
        }
    }

    fn set_period(&mut self, period: f64) {
        self.history.cadence.set_period(period);
    }

    fn reset(&mut self) {
        self.history.reset();
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    #[test]
    fn separate_sources_stay_apart_while_a_shared_tone_stays_centered() {
        let mut stereo = Stereo::new();
        let mut frame = Frame::new(120, 301);
        let sample_rate = 48_000.0;
        let len = stereo.window_len(120, 301, sample_rate);
        let tone = |hz: f32| -> Vec<_> {
            (0..len)
                .map(|i| 0.7 * (TAU * hz * i as f32 / sample_rate).sin())
                .collect()
        };
        let left = tone(375.0);
        let right = tone(1500.0);
        let separate = Samples {
            left: &left,
            right: &right,
            sample_rate,
        };
        stereo.draw(separate, 0.02, &mut frame);
        let [r, g, _] = frame.get(0, 0);
        assert!(r > 200 && g < r / 2);
        let [r, g, _] = frame.get(0, 300);
        assert!(g > 200 && r < g / 2);
        assert!(frame.get(0, 150)[0] < 5);

        let opposite: Vec<_> = left.iter().map(|v| -v).collect();
        let shared = Samples {
            right: &opposite,
            ..separate
        };
        stereo.draw(shared, 0.02, &mut frame);
        let [r, g, b] = frame.get(1, 150);
        assert!(r > 200 && g == r && b == r);
        assert_eq!(frame.get(1, 0), [0; 3]);
        assert_eq!(frame.get(1, 300), [0; 3]);
        stereo.reset();
        stereo.draw(
            Samples {
                left: &[],
                right: &[],
                sample_rate,
            },
            0.02,
            &mut frame,
        );
        assert_eq!(frame.get(0, 0), [0; 3]);
    }

    #[test]
    fn the_power_ratio_sets_the_row_and_a_fixed_tone_lights_only_its_neighbors() {
        let mut stereo = Stereo::new();
        let sample_rate = 48_000.0;
        let height = 540;
        let len = stereo.window_len(960, height, sample_rate);
        let left: Vec<_> = (0..len)
            .map(|i| (TAU * 375.0 * i as f32 / sample_rate).sin() * 0.5)
            .collect();
        let right: Vec<_> = left.iter().map(|s| s * 0.5).collect();
        let mut frame = Frame::new(960, height);
        stereo.draw(
            Samples {
                left: &left,
                right: &right,
                sample_rate,
            },
            0.02,
            &mut frame,
        );
        // Right power is one fifth of the total.
        let expected = 0.2 * (height - 1) as f32;
        for x in 0..4 {
            let lit: Vec<_> = (0..height).filter(|&y| frame.get(x, y)[0] > 0).collect();
            assert!(!lit.is_empty() && lit.len() <= 3, "{lit:?}");
            for y in lit {
                assert!((y as f32 - expected).abs() < 1.51);
                let [l, r, b] = frame.get(x, y);
                assert_eq!(r, l / 2);
                assert_eq!(b, ((u16::from(l) + u16::from(r)) / 2) as u8);
            }
        }
        assert!((0..height).all(|y| frame.get(4, y) == [0; 3]));
    }

    #[test]
    fn the_columns_in_a_frame_sample_different_moments_of_a_pan() {
        let mut stereo = Stereo::new();
        let sample_rate = 48_000.0;
        let len = stereo.window_len(960, 301, sample_rate);
        let left: Vec<_> = (0..len)
            .map(|i| (TAU * 375.0 * i as f32 / sample_rate).sin() * 0.2)
            .collect();
        let right: Vec<_> = left
            .iter()
            .enumerate()
            .map(|(i, s)| s * i as f32 / len as f32)
            .collect();
        let mut frame = Frame::new(960, 301);
        stereo.draw(
            Samples {
                left: &left,
                right: &right,
                sample_rate,
            },
            0.02,
            &mut frame,
        );
        let peak = |x| (0..301).max_by_key(|&y| frame.get(x, y)[0]).unwrap();
        assert!(peak(0) < peak(1) && peak(1) < peak(2) && peak(2) < peak(3));
    }
}
