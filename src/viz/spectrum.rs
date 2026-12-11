//! The spectrum analysis behind `ffplay -showmode rdft`, shared by every visual built on it, and the mapping of its bins to rows or bars on a linear or logarithmic axis.

use std::cell::RefCell;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use super::{SAMPLE_SCALE, Samples};

/// The lowest frequency a logarithmic axis shows; hearing starts about here.
pub(crate) const LOG_MIN_HZ: f64 = 20.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    /// Equal steps in frequency from 0 Hz, as FFplay draws.
    #[default]
    Linear,
    /// Equal steps in pitch from 20 Hz, so each octave gets the same room.
    Log,
}

/// Computes the `rdft` levels of FFplay: a Welch-windowed FFT per channel whose size and range come from the window height, with each bin's magnitude mapped to 0..=255.
///
/// FFplay derives the FFT size and the visible frequency range from the window height, so the picture changes with the window. A reference height fixes both to what FFplay shows in a window of that height (for example full screen).
///
/// The frequency of each bin also depends on the sample rate. A reference rate makes the spectrum look as FFplay would draw audio at that rate, whatever rate the input has.
pub(crate) struct Analyzer {
    reference_height: Option<u32>,
    reference_rate: Option<f32>,
    planner: RealFftPlanner<f32>,
    fft: Option<Arc<dyn RealToComplex<f32>>>,
    /// The Welch window of the plan, one weight a sample, as FFplay computes each.
    weights: Vec<f64>,
    input: Vec<f32>,
    spectra: [Vec<Complex<f32>>; 2],
    scratch: Vec<Complex<f32>>,
    levels: [Vec<u8>; 2],
    fine: [Vec<f32>; 2],
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            reference_height: None,
            reference_rate: None,
            planner: RealFftPlanner::new(),
            fft: None,
            weights: Vec::new(),
            input: Vec::new(),
            spectra: [Vec::new(), Vec::new()],
            scratch: Vec::new(),
            levels: [Vec::new(), Vec::new()],
            fine: [Vec::new(), Vec::new()],
        }
    }

    /// Sets the window height whose FFplay spectrum to reproduce; `None` uses the height passed to each call.
    pub fn set_reference_height(&mut self, height: Option<u32>) {
        self.reference_height = height.filter(|&h| h > 0);
    }

    /// Sets the sample rate whose FFplay spectrum to reproduce; `None` uses the rate of the samples.
    pub fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.reference_rate = rate.filter(|&r| r > 0.0);
    }

    /// Returns how many bins, from 0 Hz up, FFplay shows in a window `height` pixels tall.
    pub fn bins(&self, height: u32) -> u32 {
        self.reference_height.unwrap_or(height)
    }

    pub fn window_len(&self, height: u32, sample_rate: f32) -> usize {
        let len = 2 * nb_freq(self.bins(height));
        match self.reference_rate {
            Some(reference) if reference != sample_rate => {
                // Same duration as the FFplay window at the reference rate, kept even.
                let scaled = (len as f64 * f64::from(sample_rate) / f64::from(reference)).round();
                ((scaled as usize) / 2 * 2).max(2)
            }
            _ => len,
        }
    }

    pub fn bin_hz(&self, height: u32, sample_rate: f32) -> f64 {
        let rate = self.reference_rate.unwrap_or(sample_rate);
        f64::from(rate) / (2 * nb_freq(self.bins(height))) as f64
    }

    /// Returns the FFplay weight that turns a magnitude into a level, `sqrt(w * magnitude)`, for a window of `len` samples, scaled from it to the window of FFplay.
    pub fn weight(&self, height: u32, len: usize) -> f64 {
        let nb_freq = nb_freq(self.bins(height));
        1.0 / (nb_freq as f64).sqrt() * (2 * nb_freq) as f64 / len as f64
    }

    pub fn analyze(&mut self, samples: Samples<'_>, height: u32) -> &[Vec<u8>; 2] {
        let bins = self.bins(height) as usize;
        let len = self.window_len(height, samples.sample_rate);
        let w = self.weight(height, len);
        let key = Key {
            len,
            bins,
            w: w.to_bits(),
        };
        let tails = [tail(samples.left, len), tail(samples.right, len)];
        if LAST.with_borrow(|last| last.matches(key, tails)) {
            LAST.with_borrow(|last| {
                for (mine, theirs) in self.levels.iter_mut().zip(&last.levels) {
                    mine.clone_from(theirs);
                }
            });
            return &self.levels;
        }
        for (ch, channel) in [samples.left, samples.right].into_iter().enumerate() {
            self.transform(ch, channel, len);
            let (Some(spectrum), Some(levels)) = (self.spectra.get(ch), self.levels.get_mut(ch))
            else {
                continue;
            };
            levels.clear();
            levels.extend(spectrum.iter().take(bins).map(|&bin| level(bin, w)));
            // Bins above the input's `Nyquist` frequency stay dark.
            levels.resize(bins, 0);
        }
        LAST.with_borrow_mut(|last| last.keep(key, tails, &self.levels));
        &self.levels
    }

    /// Returns the levels of [`Analyzer::analyze`] before FFplay truncates them to whole numbers, and above 255 too, for visuals that place a level between pixels. They are not shared between layers.
    pub fn analyze_fine(&mut self, samples: Samples<'_>, height: u32) -> &[Vec<f32>; 2] {
        let bins = self.bins(height) as usize;
        let len = self.window_len(height, samples.sample_rate);
        let w = self.weight(height, len);
        for (ch, channel) in [samples.left, samples.right].into_iter().enumerate() {
            self.transform(ch, channel, len);
            let (Some(spectrum), Some(levels)) = (self.spectra.get(ch), self.fine.get_mut(ch))
            else {
                continue;
            };
            levels.clear();
            levels.extend(spectrum.iter().take(bins).map(|&bin| {
                let (re, im) = (f64::from(bin.re), f64::from(bin.im));
                (w * (re * re + im * im).sqrt()).sqrt() as f32
            }));
            levels.resize(bins, 0.0);
        }
        &self.fine
    }

    fn plan(&mut self, len: usize) -> Arc<dyn RealToComplex<f32>> {
        match &self.fft {
            Some(fft) if fft.len() == len => fft.clone(),
            _ => {
                let fft = self.planner.plan_fft_forward(len);
                let half = len as f64 / 2.0;
                self.weights = (0..len)
                    .map(|x| {
                        let w = (x as f64 - half) / half;
                        1.0 - w * w
                    })
                    .collect();
                self.input = fft.make_input_vec();
                self.spectra = [fft.make_output_vec(), fft.make_output_vec()];
                self.scratch = fft.make_scratch_vec();
                self.fft = Some(fft.clone());
                fft
            }
        }
    }

    /// Fills `spectra[ch]` with the Welch-windowed spectrum of the newest `len` samples.
    fn transform(&mut self, ch: usize, samples: &[f32], len: usize) {
        let fft = self.plan(len);
        // Zero-pad at the front when the caller has fewer samples than the window.
        let tail = tail(samples, len);
        let padded =
            std::iter::repeat_n(0.0, len.saturating_sub(tail.len())).chain(tail.iter().copied());
        for ((value, &weight), sample) in self.input.iter_mut().zip(&self.weights).zip(padded) {
            *value = (f64::from(sample * SAMPLE_SCALE) * weight) as f32;
        }
        let Some(spectrum) = self.spectra.get_mut(ch) else {
            return;
        };
        // The buffers come from the same plan, which `realfft` checks; a spectrum it refused stays dark.
        if fft
            .process_with_scratch(&mut self.input, spectrum, &mut self.scratch)
            .is_err()
        {
            debug_assert!(false, "rdft buffers come from the same plan");
            spectrum.fill(Default::default());
        }
    }
}

/// The newest `len` samples of `samples`, or all of them where there are fewer, which the window pads in front.
fn tail(samples: &[f32], len: usize) -> &[f32] {
    samples
        .get(samples.len().saturating_sub(len)..)
        .unwrap_or_default()
}

thread_local! {
    /// The last analysis on this thread. The visuals draw their layers one after another on one thread, from the same samples, so that a layer whose window matches the one before takes its levels, rather than a second analysis of the same audio.
    static LAST: RefCell<Last> = RefCell::new(Last::default());
}

/// What levels depend on besides the samples: the window, the bins shown, and the weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    len: usize,
    bins: usize,
    w: u64,
}

#[derive(Debug, Default)]
struct Last {
    key: Option<Key>,
    tails: [Vec<f32>; 2],
    levels: [Vec<u8>; 2],
}

impl Last {
    fn matches(&self, key: Key, tails: [&[f32]; 2]) -> bool {
        self.key == Some(key) && self.tails[0] == tails[0] && self.tails[1] == tails[1]
    }

    fn keep(&mut self, key: Key, tails: [&[f32]; 2], levels: &[Vec<u8>; 2]) {
        self.key = Some(key);
        for (kept, tail) in self.tails.iter_mut().zip(tails) {
            kept.clear();
            kept.extend_from_slice(tail);
        }
        for (kept, level) in self.levels.iter_mut().zip(levels) {
            kept.clone_from(level);
        }
    }
}

/// Returns the FFplay bin count for a display of `height` pixels: the smallest power of two whose double is at least `2 * height`.
pub(crate) fn nb_freq(height: u32) -> usize {
    (2 * height as usize).max(2).next_power_of_two() / 2
}

/// Maps a spectrum bin to a color channel the way FFplay does, including truncation.
///
/// The magnitude is the root of the sum of squares, as FFplay takes it for the left channel, in double precision; its `hypot` for the right channel gives the same levels, for none of 10 million bins from silence to past full scale differs, and takes more than twice as long.
fn level(bin: Complex<f32>, w: f64) -> u8 {
    let (re, im) = (f64::from(bin.re), f64::from(bin.im));
    let magnitude = (re * re + im * im).sqrt();
    ((w * magnitude).sqrt() as i64).min(255) as u8
}

/// Returns the `rdft` color of FFplay for a left and a right level: red is the left channel, green the right, and blue their average.
pub(crate) fn color(left: u8, right: u8) -> [u8; 3] {
    [
        left,
        right,
        ((u16::from(left) + u16::from(right)) >> 1) as u8,
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Span {
    /// The loudest bin in `lo..hi`, so narrow tones survive shrinking.
    Max(usize, usize),
    /// A blend of bin `lo` and the next one, where a position is narrower than a bin.
    Blend(usize, f32),
}

/// Maps `n` display positions, lowest frequency first, to the shown bins.
#[derive(Default)]
pub(crate) struct Bands {
    key: Option<(Scale, u32, u32, u64)>,
    spans: Vec<Span>,
}

impl Bands {
    pub fn update(&mut self, scale: Scale, n: u32, bins: u32, bin_hz: f64) {
        let key = Some((scale, n, bins, bin_hz.to_bits()));
        if self.key == key {
            return;
        }
        self.key = key;
        let (n_, bins_) = (n as usize, bins as usize);
        self.spans = match scale {
            // With as many positions as bins, each position is exactly one bin, as in FFplay.
            Scale::Linear => (0..n_)
                .map(|i| {
                    let lo = i * bins_ / n_;
                    Span::Max(lo, ((i + 1) * bins_ / n_).max(lo + 1))
                })
                .collect(),
            Scale::Log => {
                let top = f64::from(bins);
                let bottom = (LOG_MIN_HZ / bin_hz).max(1.0).min(top / 2.0);
                let at = |i: usize| bottom * (top / bottom).powf(i as f64 / f64::from(n));
                (0..n_)
                    .map(|i| {
                        let (start, end) = (at(i), at(i + 1));
                        if end - start >= 1.0 {
                            let lo = (start.floor() as usize).min(bins_ - 1);
                            Span::Max(lo, (end.ceil() as usize).clamp(lo + 1, bins_))
                        } else {
                            let center = (start + end) / 2.0;
                            let lo = (center.floor() as usize).min(bins_ - 1);
                            Span::Blend(lo, (center - lo as f64) as f32)
                        }
                    })
                    .collect()
            }
        };
    }

    pub fn level(&self, i: usize, levels: &[u8]) -> u8 {
        let at = |bin: usize| f32::from(levels.get(bin).copied().unwrap_or(0));
        match self.spans.get(i) {
            Some(&Span::Max(lo, hi)) => levels
                .get(lo..hi)
                .and_then(|span| span.iter().copied().max())
                .unwrap_or(0),
            Some(&Span::Blend(lo, t)) => {
                let (a, b) = (at(lo), at((lo + 1).min(levels.len().saturating_sub(1))));
                (a + (b - a) * t).round() as u8
            }
            None => 0,
        }
    }

    /// Returns what [`Bands::level`] returns, for levels that are not whole numbers.
    pub fn value(&self, i: usize, levels: &[f32]) -> f32 {
        let at = |bin: usize| levels.get(bin).copied().unwrap_or(0.0);
        match self.spans.get(i) {
            Some(&Span::Max(lo, hi)) => levels
                .get(lo..hi)
                .map_or(0.0, |span| span.iter().copied().fold(0.0, f32::max)),
            Some(&Span::Blend(lo, t)) => {
                let (a, b) = (at(lo), at((lo + 1).min(levels.len().saturating_sub(1))));
                a + (b - a) * t
            }
            None => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forget() {
        LAST.with_borrow_mut(|last| *last = Last::default());
    }

    fn tone(len: usize, step: f32) -> Vec<f32> {
        (0..len).map(|i| (i as f32 * step).sin() * 0.5).collect()
    }

    /// The levels of `samples` from an analyzer with nothing to share, as a second analysis would give them.
    fn alone(reference: Option<u32>, samples: Samples<'_>, height: u32) -> [Vec<u8>; 2] {
        forget();
        let mut analyzer = Analyzer::new();
        analyzer.set_reference_height(reference);
        analyzer.analyze(samples, height).clone()
    }

    #[test]
    fn a_second_layer_of_the_same_window_takes_the_same_levels() {
        let rate = 48_000.0;
        let (left, right) = (tone(4096, 0.05), tone(4096, 0.11));
        let samples = Samples {
            left: &left,
            right: &right,
            sample_rate: rate,
        };
        forget();
        let (mut first, mut second) = (Analyzer::new(), Analyzer::new());
        first.analyze(samples, 300);
        let shared = second.analyze(samples, 300).clone();
        assert!(LAST.with_borrow(|last| last.key.is_some()));
        assert_eq!(shared, alone(None, samples, 300));

        // Another reference height shows other bins, and analyzes on its own.
        forget();
        let mut wide = Analyzer::new();
        wide.set_reference_height(Some(1080));
        wide.analyze(samples, 300);
        let mut narrow = Analyzer::new();
        narrow.set_reference_height(Some(720));
        let own = narrow.analyze(samples, 300).clone();
        assert_eq!(own, alone(Some(720), samples, 300));
        assert_ne!(own[0].len(), alone(Some(1080), samples, 300)[0].len());
    }

    #[test]
    fn a_buffer_read_again_with_new_samples_is_analyzed_again() {
        fn mono(b: &[f32]) -> Samples<'_> {
            Samples {
                left: b,
                right: b,
                sample_rate: 48_000.0,
            }
        }
        forget();
        let mut buffer = tone(2048, 0.05);
        let mut analyzer = Analyzer::new();
        let before = analyzer.analyze(mono(&buffer), 200).clone();
        buffer.copy_from_slice(&tone(2048, 0.2));
        let after = analyzer.analyze(mono(&buffer), 200).clone();
        assert_ne!(before, after);
        assert_eq!(after, alone(None, mono(&buffer), 200));
    }

    #[test]
    fn levels_from_the_sum_of_squares_match_those_of_hypot() {
        let mut state: u64 = 7;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let w = 1.0 / (2048f64).sqrt();
        for _ in 0..200_000 {
            // Magnitudes from silence to past full scale, evenly on a log scale.
            let magnitude = 10f64.powf(next() * 9.0 - 2.0);
            let angle = next() * std::f64::consts::TAU;
            let bin = Complex::new(
                (magnitude * angle.cos()) as f32,
                (magnitude * angle.sin()) as f32,
            );
            let hypot = f64::from(bin.re).hypot(f64::from(bin.im));
            let expected = ((w * hypot).sqrt() as i64).min(255) as u8;
            assert_eq!(level(bin, w), expected, "{bin:?}");
        }
    }

    #[test]
    fn nb_freq_matches_ffplay_loop() {
        fn ffplay(height: u32) -> usize {
            let mut bits = 1;
            while (1usize << bits) < 2 * height as usize {
                bits += 1;
            }
            1 << (bits - 1)
        }
        for height in [0, 1, 2, 3, 255, 256, 257, 480, 1080, 2160] {
            assert_eq!(nb_freq(height), ffplay(height), "height {height}");
        }
    }

    #[test]
    fn linear_bands_take_the_loudest_bin_of_each_group() {
        let mut bands = Bands::default();
        bands.update(Scale::Linear, 2, 4, 10.0);
        assert_eq!(bands.level(0, &[1, 7, 3, 4]), 7);
        assert_eq!(bands.level(1, &[1, 7, 3, 4]), 4);
        // More positions than bins repeat bins.
        bands.update(Scale::Linear, 4, 2, 10.0);
        assert_eq!(
            (0..4).map(|i| bands.level(i, &[5, 9])).collect::<Vec<_>>(),
            [5, 5, 9, 9]
        );
    }

    #[test]
    fn log_bands_give_each_octave_the_same_room() {
        // 1024 bins of 10 Hz reach 10240 Hz; 20 Hz to 10240 Hz is 9 octaves.
        let (bins, bin_hz, n) = (1024, 10.0, 900);
        let mut bands = Bands::default();
        bands.update(Scale::Log, n, bins, bin_hz);
        // The position that shows a tone in one bin brightest.
        let position = |hz: f64| {
            let mut levels = vec![0; bins as usize];
            levels[(hz / bin_hz) as usize] = 255;
            (0..n as usize)
                .max_by_key(|&i| bands.level(i, &levels))
                .unwrap()
        };
        // 640 Hz is 5 octaves above 20 Hz, so 5/9 of the way up; 5120 Hz is 8/9.
        assert!(position(640.0).abs_diff(500) <= 2, "{}", position(640.0));
        assert!(position(5120.0).abs_diff(800) <= 2, "{}", position(5120.0));
        // Low positions are narrower than a bin and blend neighbors.
        let mut ramp: Vec<u8> = vec![0; bins as usize];
        ramp[2] = 100;
        ramp[3] = 200;
        let levels: Vec<u8> = (0..n as usize).map(|i| bands.level(i, &ramp)).collect();
        assert!(levels.iter().any(|&l| l > 100 && l < 200));
    }
}
