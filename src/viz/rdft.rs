use super::spectrum::{Analyzer, Bands, Scale, color};
use super::{Frame, Rect, Samples, Visualizer};

/// Limits how many columns one call may add, so a long stall (for example a hidden tab)
/// does not paint a wall of identical columns.
const MAX_COLUMNS_PER_DRAW: u32 = 4;

/// A spectrogram that matches `ffplay -showmode rdft`.
///
/// Each column shows one spectrum with low frequencies at the bottom. Red is the left
/// channel, green is the right channel, and blue is their average. The cursor moves one
/// column per period and wraps to the left edge when it reaches the right edge.
///
/// A reference height draws what FFplay shows in a window of that height (for example full
/// screen) scaled to the frame, and a reference rate draws audio as FFplay would at that
/// rate; see [`Rdft::with_reference_height`] and [`Rdft::with_reference_rate`].
pub struct Rdft {
    period: f64,
    pending: f64,
    xpos: u32,
    analyzer: Analyzer,
    bands: Bands,
}

impl Rdft {
    /// The default column period, from the `-rdftspeed` option of FFplay.
    pub const DEFAULT_PERIOD: f64 = 0.02;

    pub fn new() -> Self {
        Self::with_period(Self::DEFAULT_PERIOD)
    }

    /// Creates a spectrogram that adds one column every `period` seconds.
    pub fn with_period(period: f64) -> Self {
        assert!(period > 0.0, "rdft period must be positive, got {period}");
        Self {
            period,
            pending: 0.0,
            xpos: 0,
            analyzer: Analyzer::new(),
            bands: Bands::default(),
        }
    }

    /// Draws as FFplay would in a window `height` pixels tall, scaled to the frame.
    pub fn with_reference_height(mut self, height: u32) -> Self {
        self.set_reference_height(Some(height));
        self
    }

    /// Sets the window height whose FFplay picture to reproduce; `None` uses the frame height.
    pub fn set_reference_height(&mut self, height: Option<u32>) {
        self.analyzer.set_reference_height(height);
    }

    /// Draws as FFplay would for audio at `rate` Hz, whatever the input rate is.
    ///
    /// The FFT covers the same time span and bin spacing as FFplay at `rate`, and levels
    /// are rescaled to its window length, so only the input resolution differs.
    pub fn with_reference_rate(mut self, rate: f32) -> Self {
        self.analyzer.set_reference_rate(Some(rate));
        self
    }

    /// Returns the cursor column where the next spectrum goes.
    pub fn cursor(&self) -> u32 {
        self.xpos
    }
}

impl Default for Rdft {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer for Rdft {
    fn window_len(&self, _width: u32, height: u32, sample_rate: f32) -> usize {
        self.analyzer.window_len(height, sample_rate)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }

        self.pending += elapsed.max(0.0);
        // The epsilon keeps sums such as 0.01 + 0.03 from landing just below a period.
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

        let bins = self.analyzer.bins(height);
        let bin_hz = self.analyzer.bin_hz(height, samples.sample_rate);
        self.bands.update(Scale::Linear, height, bins, bin_hz);
        let [left, right] = self.analyzer.analyze(samples, height);
        for _ in 0..columns.min(width) {
            if self.xpos >= width {
                self.xpos = 0;
            }
            for y in 0..height {
                let row = y as usize;
                let rgb = color(self.bands.level(row, left), self.bands.level(row, right));
                frame.set(self.xpos, height - 1 - y, rgb);
            }
            frame.mark(Rect {
                x: self.xpos,
                y: 0,
                width: 1,
                height,
            });
            self.xpos += 1;
        }
    }

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.analyzer.set_reference_height(height);
    }

    fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.analyzer.set_reference_rate(rate);
    }

    fn reset(&mut self) {
        self.pending = 0.0;
        self.xpos = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viz::SAMPLE_SCALE;
    use std::f64::consts::TAU;

    const RATE: f32 = 44100.0;

    fn sine(len: usize, cycles: f64, amplitude: f64) -> Vec<f32> {
        (0..len)
            .map(|i| (amplitude * (TAU * cycles * i as f64 / len as f64).sin()) as f32)
            .collect()
    }

    /// Computes the FFplay level for one bin with a direct DFT in f64.
    fn reference_level(samples: &[f32], bin: usize) -> u8 {
        let n = samples.len();
        let nb_freq = n / 2;
        let (mut re, mut im) = (0.0, 0.0);
        for (x, &s) in samples.iter().enumerate() {
            let w = (x as f64 - nb_freq as f64) / nb_freq as f64;
            let v = f64::from(s) * f64::from(SAMPLE_SCALE) * (1.0 - w * w);
            let angle = -TAU * (bin * x) as f64 / n as f64;
            re += v * angle.cos();
            im += v * angle.sin();
        }
        // Transcribed from FFplay (`sqrt(w * hypot(re, imag))`).
        let w = 1.0 / (nb_freq as f64).sqrt();
        ((w * (re * re + im * im).sqrt()).sqrt() as i64).min(255) as u8
    }

    #[test]
    fn sine_lands_in_its_bin_with_ffplay_colors() {
        let height = 64;
        let mut rdft = Rdft::new();
        let len = rdft.window_len(1, height, RATE);
        let quiet = sine(len, 10.0, 0.01);
        let silence = vec![0.0; len];
        let row_of = |bin: u32| height - 1 - bin;

        // Unsaturated stereo tone: checks exact FFplay scaling (`1 / sqrt(nb_freq)`),
        // channel color mapping, and selectivity against off-bin frequencies.
        let stereo = draw_once(&mut rdft, height, &quiet, &silence);
        let peak = stereo.get(0, row_of(10));
        let expected = reference_level(&quiet, 10);
        assert!((10..200).contains(&expected), "expected {expected}");
        assert!(peak[0].abs_diff(expected) <= 1, "{peak:?} vs {expected}");
        assert_eq!(peak[1], 0);
        assert_eq!(peak[2], peak[0] / 2);
        for bin in (0..height).filter(|b| b.abs_diff(10) > 2) {
            assert!(stereo.get(0, row_of(bin))[0] < peak[0], "bin {bin}");
        }

        // Identical channels produce equal red, green, and blue; loud tones saturate at 255.
        let mono = draw_once(&mut rdft, height, &quiet, &quiet);
        let gray = mono.get(0, row_of(10));
        assert_eq!(gray, [gray[0]; 3]);
        let loud = sine(len, 10.0, 0.9);
        assert_eq!(
            draw_once(&mut rdft, height, &loud, &silence).get(0, row_of(10))[0],
            255
        );
    }

    fn draw_once(rdft: &mut Rdft, height: u32, left: &[f32], right: &[f32]) -> Frame {
        let mut frame = Frame::new(1, height);
        rdft.draw(
            Samples {
                left,
                right,
                sample_rate: RATE,
            },
            Rdft::DEFAULT_PERIOD,
            &mut frame,
        );
        frame
    }

    /// Returns `len` samples of a sine at `hz` sampled at `rate`.
    fn tone(rate: f32, hz: f64, amplitude: f64, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (amplitude * (TAU * hz * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    #[test]
    fn reference_rate_keeps_rows_and_levels_at_other_input_rates() {
        let height = 256;
        // Bin 40 at 44.1 kHz with `nb_freq` 256 is 40 * 44100 / 512 Hz.
        let hz = 40.0 * 44100.0 / 512.0;
        let draw_at = |rate: f32| {
            let mut rdft = Rdft::new().with_reference_rate(RATE);
            let len = rdft.window_len(1, height, rate);
            let left = tone(rate, hz, 0.05, len);
            let mut frame = Frame::new(1, height);
            let samples = Samples {
                left: &left,
                right: &left,
                sample_rate: rate,
            };
            rdft.draw(samples, Rdft::DEFAULT_PERIOD, &mut frame);
            let row = (0..height).max_by_key(|&y| frame.get(0, y)[0]).unwrap();
            (len, height - 1 - row, frame.get(0, row)[0])
        };

        let (len_ref, bin_ref, level_ref) = draw_at(RATE);
        assert_eq!((len_ref, bin_ref), (512, 40));
        for rate in [48000.0, 96000.0] {
            let (len, bin, level) = draw_at(rate);
            assert_eq!(
                len,
                (512.0 * rate / RATE).round() as usize / 2 * 2,
                "rate {rate}"
            );
            assert_eq!(bin, bin_ref, "rate {rate}");
            assert!(
                level.abs_diff(level_ref) <= 2,
                "rate {rate}: {level} vs {level_ref}"
            );
        }
    }

    #[test]
    fn reference_height_scales_bins_to_rows() {
        // Equal reference and frame height matches plain FFplay pixel-for-pixel.
        let reference = 200;
        let len = Rdft::new().window_len(1, reference, RATE);
        assert_eq!(len, 512);
        let left = sine(len, 120.0, 0.5);
        let right = sine(len, 70.0, 0.05);
        let plain = draw_once(&mut Rdft::new(), reference, &left, &right);
        let mut fixed = Rdft::new().with_reference_height(reference);
        assert_eq!(fixed.window_len(1, 50, RATE), len);
        assert_eq!(
            draw_once(&mut fixed, reference, &left, &right).pixels(),
            plain.pixels()
        );

        let silence = vec![0.0; len];
        // Shrinking 200 bins to 50 rows puts bin 120 on row 30 from the bottom.
        let mut rdft = Rdft::new().with_reference_height(reference);
        let small = draw_once(&mut rdft, 50, &left, &silence);
        let row = (0..50).max_by_key(|&y| small.get(0, y)[0]).unwrap();
        assert_eq!(50 - 1 - row, 30);

        // Growing 200 bins to 400 rows puts bin 120 on rows 240 and 241.
        let mut rdft = Rdft::new().with_reference_height(reference);
        let large = draw_once(&mut rdft, 400, &left, &silence);
        let row = (0..400).max_by_key(|&y| large.get(0, y)[0]).unwrap();
        assert!((240..=241).contains(&(400 - 1 - row)), "row {row}");
    }

    #[test]
    fn cursor_advances_per_period_wraps_and_bounds_stalls() {
        let mut frame = Frame::new(3, 4);
        frame.take_dirty();
        let mut rdft = Rdft::new();
        let silence = vec![0.0; rdft.window_len(1, 4, RATE)];
        let samples = Samples {
            left: &silence,
            right: &silence,
            sample_rate: RATE,
        };
        let columns =
            |frame: &mut Frame| -> Vec<u32> { frame.take_dirty().iter().map(|r| r.x).collect() };

        rdft.draw(samples, 0.0, &mut frame);
        assert!(columns(&mut frame).is_empty());

        rdft.draw(samples, 0.05, &mut frame);
        assert_eq!(columns(&mut frame), [0, 1]);

        rdft.draw(samples, 0.03, &mut frame);
        assert_eq!(columns(&mut frame), [2, 0]);
        assert_eq!(rdft.cursor(), 1);

        let mut wide = Frame::new(100, 4);
        wide.take_dirty();
        rdft.draw(samples, 10.0, &mut wide);
        assert_eq!(wide.take_dirty().len(), MAX_COLUMNS_PER_DRAW as usize);
    }
}
