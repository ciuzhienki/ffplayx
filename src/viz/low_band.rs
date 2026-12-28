//! High-resolution low-frequency analysis for the visuals on a log axis. The bars and persistence spectrum use the same Welch levels. The reassigned spectrogram shares their filter and decimation before using the phase of the bass frequencies.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use super::spectrum::{Analyzer, Bands, LOG_MIN_HZ, Scale, Span, level, weight, welch};
use super::{SAMPLE_SCALE, Samples};

/// Lowest and highest frequencies (Hz) of the one-octave cosine blend from the long low-frequency window to the standard FFplay window.
const CROSSOVER_LO: f64 = 250.0;
pub(super) const CROSSOVER_HI: f64 = 500.0;

/// Target sample rate after decimation: high enough that `Nyquist` (~3 kHz) sits six times above [`CROSSOVER_HI`].
const LOW_TARGET_RATE: f64 = 6000.0;

/// Decimated Welch window length (~0.34 s at 48 kHz), giving ~2.9 Hz true bin spacing.
const LOW_WINDOW: usize = 2048;

/// Zero-padded FFT length (4x [`LOW_WINDOW`]), giving ~0.73 Hz spacing so the curve at 20 Hz has ~8 points across each main lobe.
const LOW_FFT_LEN: usize = 8192;

/// Upper bound on input samples requested from the audio tap, leaving room in its 32768-sample ring buffer for catch-up steps at 96 kHz.
const MAX_INPUT_LEN: usize = 24_576;

const MAX_DECIM: usize = 16;

/// The same logarithmic spectrum drives bar heights and the persistence trace.
pub(super) struct LogSpectrum {
    pub high: Analyzer,
    pub low: LowBand,
    bands: Bands,
    low_map: LowMap,
}

impl LogSpectrum {
    pub fn new() -> Self {
        Self {
            high: Analyzer::new(),
            low: LowBand::new(),
            bands: Bands::default(),
            low_map: LowMap::default(),
        }
    }

    pub fn window_len(&self, height: u32, sample_rate: f32) -> usize {
        self.high
            .window_len(height, sample_rate)
            .max(LowBand::window_len(sample_rate))
    }

    /// Returns a level lookup for each channel, retaining headroom above white.
    pub fn analyze(
        &mut self,
        samples: Samples<'_>,
        height: u32,
        positions: u32,
    ) -> [impl Fn(usize) -> f32 + '_; 2] {
        let bins = self.high.bins(height);
        let bin_hz = self.high.bin_hz(height, samples.sample_rate);
        self.bands.update(Scale::Log, positions, bins, bin_hz);
        let [left, right] = self.high.analyze_fine(samples, height);
        let [bass_l, bass_r] = self.low.analyze(samples, bins);
        self.low_map.update(
            positions,
            bins,
            bin_hz,
            LowBand::bin_hz(samples.sample_rate),
            bass_l.len(),
        );
        let (bands, map) = (&self.bands, &self.low_map);
        [(left, bass_l), (right, bass_r)]
            .map(|(high, low)| move |i| map.blend(i, low, || bands.value(i, high)))
    }
}

/// Decimation and window geometry for one input sample rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub decim: usize,
    half: usize,
    pub decimated_len: usize,
    pub input_len: usize,
}

impl Layout {
    pub fn new(sample_rate: f32, length: usize) -> Self {
        let rate = f64::from(sample_rate.max(1.0));
        let decim = ((rate / LOW_TARGET_RATE).floor() as usize).clamp(1, MAX_DECIM);
        let half = if decim > 1 { 4 * decim } else { 0 };
        let max_decimated = MAX_INPUT_LEN.saturating_sub(2 * half) / decim;
        let decimated_len = length.min(max_decimated).max(4);
        let input_len = decimated_len * decim + 2 * half;
        Self {
            decim,
            half,
            decimated_len,
            input_len,
        }
    }
}

/// Computes FFplay-calibrated fine levels up to [`CROSSOVER_HI`] from a decimated, zero-padded Welch FFT.
pub(super) struct LowBand {
    planner: RealFftPlanner<f32>,
    fft: Option<Arc<dyn RealToComplex<f32>>>,
    layout: Option<Layout>,
    // Each filter reuses the overlap with the previous window of the same channel.
    decimators: [Decimator; 2],
    weights: Vec<f64>,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    levels: [Vec<f32>; 2],
}

impl LowBand {
    pub fn new() -> Self {
        Self {
            planner: RealFftPlanner::new(),
            fft: None,
            layout: None,
            decimators: Default::default(),
            weights: Vec::new(),
            input: Vec::new(),
            spectrum: Vec::new(),
            scratch: Vec::new(),
            levels: [Vec::new(), Vec::new()],
        }
    }

    /// Returns how many input samples at `sample_rate` the low-frequency window needs.
    pub fn window_len(sample_rate: f32) -> usize {
        Layout::new(sample_rate, LOW_WINDOW).input_len
    }

    /// Returns the frequency spacing in Hz of each bin at `sample_rate`.
    pub fn bin_hz(sample_rate: f32) -> f64 {
        let rate = f64::from(sample_rate.max(1.0));
        let layout = Layout::new(sample_rate, LOW_WINDOW);
        rate / (layout.decim * LOW_FFT_LEN) as f64
    }

    /// Analyzes both channels up to just past [`CROSSOVER_HI`], calibrated to match [`Analyzer::analyze_fine`](super::spectrum::Analyzer::analyze_fine) for `ref_bins`.
    pub fn analyze(&mut self, samples: Samples<'_>, ref_bins: u32) -> &[Vec<f32>; 2] {
        let layout = Layout::new(samples.sample_rate, LOW_WINDOW);
        let bin_hz = Self::bin_hz(samples.sample_rate);
        let max_bin = LOW_FFT_LEN / 2 + 1;
        let needed = ((CROSSOVER_HI / bin_hz).ceil() as usize + 4).min(max_bin);
        if samples.is_silent() {
            for levels in &mut self.levels {
                levels.clear();
                levels.resize(needed, 0.0);
            }
            return &self.levels;
        }
        let fft = self.prepare(layout);
        let w = weight(ref_bins, layout.decimated_len);

        let mono = samples.left == samples.right;
        for ((decimator, channel), levels) in self
            .decimators
            .iter_mut()
            .zip([samples.left, samples.right])
            .zip(&mut self.levels)
            .take(if mono { 1 } else { 2 })
        {
            // Web Audio advances in blocks that often line up with the filter grid.
            // The desktop tap follows the presentation clock down to individual samples.
            let filtered = decimator.filter(channel, layout, cfg!(feature = "web"));
            for ((slot, &weight), &sample) in self.input.iter_mut().zip(&self.weights).zip(filtered)
            {
                *slot = (f64::from(sample * SAMPLE_SCALE) * weight) as f32;
            }
            if let Some(rest) = self.input.get_mut(layout.decimated_len..) {
                rest.fill(0.0);
            }
            if fft
                .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch)
                .is_err()
            {
                debug_assert!(false, "low-band buffers come from the same plan");
                self.spectrum.fill(Complex::default());
            }

            levels.clear();
            levels.extend(
                self.spectrum
                    .iter()
                    .take(needed)
                    .map(|&bin| level(bin, w) as f32),
            );
        }
        if mono {
            let [left, right] = &mut self.levels;
            right.clone_from(left);
        }
        &self.levels
    }

    fn prepare(&mut self, layout: Layout) -> Arc<dyn RealToComplex<f32>> {
        let fft = match &self.fft {
            Some(fft) => fft.clone(),
            None => {
                let fft = self.planner.plan_fft_forward(LOW_FFT_LEN);
                self.input = fft.make_input_vec();
                self.spectrum = fft.make_output_vec();
                self.scratch = fft.make_scratch_vec();
                self.fft = Some(fft.clone());
                fft
            }
        };
        if self.layout == Some(layout) {
            return fft;
        }
        self.layout = Some(layout);
        self.weights = welch(layout.decimated_len);
        fft
    }
}

/// Low-pass filter before taking every nth sample. The two ends allow for half the filter each, so the center of the result matches the center of the input.
#[derive(Default)]
pub(super) struct Decimator {
    fir: Vec<f32>,
    previous: Vec<f32>,
    padded: Vec<f32>,
    output: Vec<f32>,
}

impl Decimator {
    /// Keep each channel's previous input to find the actual step, even when playback timing varies.
    pub fn sliding_samples<'a>(&'a mut self, channel: &'a [f32], layout: Layout) -> &'a [f32] {
        self.filter(channel, layout, true)
    }

    fn filter<'a>(&'a mut self, channel: &'a [f32], layout: Layout, sliding: bool) -> &'a [f32] {
        let source: &[f32] = if let Some(tail) = channel
            .len()
            .checked_sub(layout.input_len)
            .and_then(|start| channel.get(start..))
        {
            tail
        } else {
            let pad = layout.input_len.saturating_sub(channel.len());
            self.padded.clear();
            self.padded.resize(pad, 0.0);
            self.padded.extend_from_slice(channel);
            &self.padded
        };

        if layout.decim == 1 {
            return source;
        }
        let taps = layout.half * 2 + 1;
        if self.fir.len() != taps {
            self.fir = blackman_lowpass(layout.decim, layout.half);
            self.previous.clear();
        }
        if sliding && let Some(skip) = overlap(&self.previous, source, layout) {
            self.output.copy_within(skip.., 0);
            self.output.truncate(layout.decimated_len - skip);
        } else {
            self.output.clear();
        }
        self.previous.clear();
        if sliding {
            self.previous.extend_from_slice(source);
        }
        let rest = source.split_at(self.output.len() * layout.decim).1;
        self.output.extend(
            rest.windows(taps)
                .step_by(layout.decim)
                .map(|x| dot(x, &self.fir)),
        );
        &self.output
    }
}

/// Find a candidate on the filter grid, then check every input bit including the taps at both ends.
/// Only try one candidate so repeated samples cannot turn a failed search into quadratic work.
fn overlap(previous: &[f32], source: &[f32], layout: Layout) -> Option<usize> {
    if previous.len() != source.len() {
        return None;
    }
    let head = source.first_chunk::<4>()?;
    let skip = previous
        .windows(head.len())
        .step_by(layout.decim)
        .take(layout.decimated_len)
        .position(|start| start == head)?;
    let hop = skip * layout.decim;
    equal_samples(
        previous.split_at(hop).1,
        source.split_at(source.len() - hop).0,
    )
    .then_some(skip)
}

/// Compare whole groups of floats by their bits, so even a sign change at zero invalidates the cached output.
fn equal_samples(a: &[f32], b: &[f32]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let (a, ar) = a.as_chunks::<8>();
    let (b, br) = b.as_chunks::<8>();
    a.iter()
        .zip(b)
        .all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits))
        && ar.iter().zip(br).all(|(x, y)| x.to_bits() == y.to_bits())
}

/// Returns the sum of the products of `a` and `b`, in eight running sums that the compiler keeps in vector registers, rather than one, whose order it may not change.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    const LANES: usize = 8;
    let (a_lanes, a_rest) = a.as_chunks::<LANES>();
    let (b_lanes, b_rest) = b.as_chunks::<LANES>();
    let mut sums = [0.0f32; LANES];
    for (x, y) in a_lanes.iter().zip(b_lanes) {
        for ((sum, &x), &y) in sums.iter_mut().zip(x).zip(y) {
            *sum += x * y;
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(&x, &y)| x * y).sum();
    sums.iter().sum::<f32>() + rest
}

/// The share of the bass analysis on the logarithmic axis. The two windows meet over one octave.
pub(super) fn bass_share(hz: f64) -> f32 {
    if hz <= CROSSOVER_LO {
        1.0
    } else if hz >= CROSSOVER_HI {
        0.0
    } else {
        let t = (hz / CROSSOVER_LO).ln() / (CROSSOVER_HI / CROSSOVER_LO).ln();
        (0.5 * (1.0 + (PI * t).cos())) as f32
    }
}

/// Maps each position on a log axis up to [`CROSSOVER_HI`], a screen column or a bar, to its low-band bin span and its weight in the blend across the crossover.
#[derive(Default)]
struct LowMap {
    key: Option<(u32, u32, u64, u64)>,
    /// The positions from the lowest that use the low-band spectrum, each with `(weight, span)`.
    columns: Vec<(f32, Span)>,
}

impl LowMap {
    /// Matches the map to `width` positions over the `bins` bins of `hi_bin_hz` Hz that [`Bands`](super::spectrum::Bands) spreads on a log axis, and the `low_bins` bins of `low_bin_hz` Hz of the low band.
    pub fn update(
        &mut self,
        width: u32,
        bins: u32,
        hi_bin_hz: f64,
        low_bin_hz: f64,
        low_bins: usize,
    ) {
        let key = Some((width, bins, hi_bin_hz.to_bits(), low_bin_hz.to_bits()));
        if self.key == key {
            return;
        }
        self.key = key;
        self.columns.clear();
        if width == 0 || bins == 0 || hi_bin_hz <= 0.0 || low_bin_hz <= 0.0 || low_bins == 0 {
            return;
        }
        // Match the logarithmic frequency axis of `Bands::update` exactly so the crossover introduces no horizontal shift.
        let top_hz = f64::from(bins) * hi_bin_hz;
        let bottom_hz = LOG_MIN_HZ.max(hi_bin_hz).min(top_hz / 2.0);
        let ratio = top_hz / bottom_hz;
        let hz_at = |i: u32| bottom_hz * ratio.powf(f64::from(i) / f64::from(width));

        for x in 0..width {
            let (f0, f1) = (hz_at(x), hz_at(x + 1));
            let fc = (f0 * f1).sqrt();
            if fc >= CROSSOVER_HI {
                break;
            }
            let weight = bass_share(fc);
            let (start, end) = (f0 / low_bin_hz, f1 / low_bin_hz);
            let span = if end - start >= 1.0 {
                let lo = (start.floor() as usize).min(low_bins - 1);
                Span::Max(lo, (end.ceil() as usize).clamp(lo + 1, low_bins))
            } else {
                let center = fc / low_bin_hz;
                let lo = (center.floor() as usize).min(low_bins - 1);
                Span::Blend(lo, (center - lo as f64).clamp(0.0, 1.0) as f32)
            };
            self.columns.push((weight, span));
        }
    }

    /// Returns the level of position `x`: from the low band, or the level `hi_level` of [`Bands`](super::spectrum::Bands), or a blend of both across the crossover.
    pub fn blend(&self, x: usize, low_levels: &[f32], hi_level: impl FnOnce() -> f32) -> f32 {
        match self.columns.get(x) {
            Some(&(weight, span)) if weight >= 1.0 => span.value(low_levels),
            Some(&(weight, span)) => span.value(low_levels) * weight + hi_level() * (1.0 - weight),
            None => hi_level(),
        }
    }
}

/// Builds a unity-DC-gain Blackman-windowed `sinc` low-pass filter with cutoff at the decimated `Nyquist` (`0.5 / decim`), rejecting every aliasing band of `[0, CROSSOVER_HI]` by more than 60 dB.
fn blackman_lowpass(decim: usize, half: usize) -> Vec<f32> {
    let taps = 2 * half + 1;
    let m = (2 * half) as f64;
    let fc = 0.5 / decim as f64;
    let mut fir: Vec<f32> = (0..taps)
        .map(|k| {
            let n = k as f64 - half as f64;
            let sinc = if n == 0.0 {
                2.0 * fc
            } else {
                (TAU * fc * n).sin() / (PI * n)
            };
            let w =
                0.42 - 0.5 * (TAU * k as f64 / m).cos() + 0.08 * (2.0 * TAU * k as f64 / m).cos();
            (sinc * w) as f32
        })
        .collect();
    let sum: f32 = fir.iter().sum();
    if sum > 0.0 {
        for tap in &mut fir {
            *tap /= sum;
        }
    }
    fir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bass_levels_match_fresh_windows_across_mono_stereo_and_rate_changes() {
        let mut low = LowBand::new();
        for rate in [48_000.0, 44_100.0, 48_000.0] {
            let len = LowBand::window_len(rate);
            let tone = |hz: f32| {
                (0..len + 3200)
                    .map(|i| (std::f32::consts::TAU * hz * i as f32 / rate).sin())
                    .collect::<Vec<_>>()
            };
            let (left, right) = (tone(71.0), tone(124.0));
            for start in [0, 768, 1536, 2304, 3101, 0] {
                let second = if start == 1536 { &left } else { &right };
                let samples = Samples {
                    left: &left[start..start + len],
                    right: &second[start..start + len],
                    sample_rate: rate,
                };
                assert_eq!(
                    low.analyze(samples, 1080),
                    LowBand::new().analyze(samples, 1080),
                    "at {start} samples, {rate} Hz"
                );
            }
        }
    }

    #[test]
    fn reuse_matches_filtering_from_scratch_even_after_an_unexpected_step() {
        let layout = Layout::new(48_000.0, 1280);
        let mut signal: Vec<_> = (0..layout.input_len + 5000)
            .map(|i| (i as f32 * 0.07).sin())
            .collect();
        let mut sliding = Decimator::default();
        for start in [0, 800, 1600, 2401, 3200, 0, 768, 1664, 1664] {
            // Even a single changed sample inside the overlap must invalidate reuse.
            if start == 1600 {
                signal[start + 417] += 0.5;
            }
            let source = &signal[start..start + layout.input_len];
            let mut fresh = Decimator::default();
            assert!(
                equal_samples(
                    sliding.sliding_samples(source, layout),
                    fresh.filter(source, layout, false)
                ),
                "start {start}"
            );
        }
    }
}
