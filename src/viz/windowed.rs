//! The spectra of the newest samples under a Welch or Hann window and under windows made from it, whose ratios to the plain spectrum give where in frequency and in time the energy of each bin lies.

use std::f64::consts::PI;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use super::SAMPLE_SCALE;

/// The windows, in the order of the spectra that [`Windowed::transform`] returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Window {
    /// The analysis window itself.
    Plain,
    /// Its slope per sample, whose spectrum against the plain one gives the frequency of a bin's energy.
    Slope,
    /// The window times each sample's distance from the middle, whose spectrum against the plain one gives the moment of a bin's energy.
    Timed,
}

impl Window {
    const ALL: [Self; 3] = [Self::Plain, Self::Slope, Self::Timed];

    fn weights(self, len: usize, hann: bool) -> Vec<f32> {
        let half = len as f64 / 2.0;
        (0..len)
            .map(|x| {
                let from_middle = x as f64 - half;
                let w = from_middle / half;
                let (plain, slope) = if hann {
                    let phase = PI * w;
                    (0.5 * (1.0 + phase.cos()), -PI / len as f64 * phase.sin())
                } else {
                    (1.0 - w * w, -2.0 * from_middle / (half * half))
                };
                (match self {
                    Self::Plain => plain,
                    Self::Slope => slope,
                    Self::Timed => from_middle * plain,
                }) as f32
            })
            .collect()
    }
}

/// The spectra of the first `N` of [`Window::ALL`], from one plan.
pub(super) struct Windowed<const N: usize> {
    hann: bool,
    planner: RealFftPlanner<f32>,
    fft: Option<Arc<dyn RealToComplex<f32>>>,
    windows: [Vec<f32>; N],
    input: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    spectra: [Vec<Complex<f32>>; N],
}

impl<const N: usize> Windowed<N> {
    pub fn new() -> Self {
        Self {
            hann: false,
            planner: RealFftPlanner::new(),
            fft: None,
            windows: std::array::from_fn(|_| Vec::new()),
            input: Vec::new(),
            scratch: Vec::new(),
            spectra: std::array::from_fn(|_| Vec::new()),
        }
    }

    /// The slope goes to zero at both ends, reducing leakage from neighboring frequencies.
    pub fn hann() -> Self {
        Self {
            hann: true,
            ..Self::new()
        }
    }

    fn plan(&mut self, len: usize, padded: usize) -> Arc<dyn RealToComplex<f32>> {
        if let Some(fft) = self
            .fft
            .as_ref()
            .filter(|f| f.len() == padded && self.windows.first().map(Vec::len) == Some(len))
        {
            return fft.clone();
        }
        let fft = self.planner.plan_fft_forward(padded);
        self.windows = std::array::from_fn(|i| {
            Window::ALL
                .get(i)
                .map_or_else(Vec::new, |w| w.weights(len, self.hann))
        });
        self.input = fft.make_input_vec();
        self.scratch = fft.make_scratch_vec();
        self.spectra = std::array::from_fn(|_| fft.make_output_vec());
        self.fft = Some(fft.clone());
        fft
    }

    /// Returns the spectra of the newest `len` samples of `channel`, scaled to 16-bit samples as FFplay takes them, and zero-padded to `padded` samples, at least `len`; fewer samples pad the window in front.
    pub fn transform(
        &mut self,
        channel: &[f32],
        len: usize,
        padded: usize,
    ) -> &[Vec<Complex<f32>>; N] {
        let padded = padded.max(len);
        let fft = self.plan(len, padded);
        let tail = channel
            .get(channel.len().saturating_sub(len)..)
            .unwrap_or_default();
        let pad = len.saturating_sub(tail.len());
        for (window, spectrum) in self.windows.iter().zip(&mut self.spectra) {
            let (zeros, input) = self.input.split_at_mut(pad);
            zeros.fill(0.0);
            for ((value, &weight), &sample) in
                input.iter_mut().zip(window.iter().skip(pad)).zip(tail)
            {
                *value = sample * SAMPLE_SCALE * weight;
            }
            if let Some(rest) = self.input.get_mut(len..) {
                rest.fill(0.0);
            }
            if fft
                .process_with_scratch(&mut self.input, spectrum, &mut self.scratch)
                .is_err()
            {
                debug_assert!(false, "the buffers come from the same plan");
                spectrum.fill(Complex::default());
            }
        }
        &self.spectra
    }
}

/// Returns `c` in double precision, for the ratios of spectra.
pub(super) fn widen(c: Complex<f32>) -> Complex<f64> {
    Complex::new(f64::from(c.re), f64::from(c.im))
}
