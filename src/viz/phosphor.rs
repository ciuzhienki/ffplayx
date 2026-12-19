//! The glow of an analog screen: what a trace passes lights up in the colors of the channels and fades, and the frame sizing shared by full-frame visuals.

use std::sync::LazyLock;

use super::spectrum::color;
use super::{Frame, Rect};

/// The most pixels the frame has: the whole picture changes every period, so a large screen draws fewer pixels, which the canvas stretches into a soft glow.
const MAX_PIXELS: u32 = 960 * 540;

/// How fast the glow grows bright as it builds up.
const GAIN: f32 = 0.3;

/// The glow past which a pixel is all but fully bright, which it builds up no further, so that it fades within about two seconds.
pub(super) const FULL_GLOW: f32 = 20.0;

/// The glow below which a pixel shows black, less than one level: `1/1024` of [`FULL_GLOW`], a power of two below it.
const DARK: f32 = FULL_GLOW / 1024.0;

/// The glow below which a pixel goes out. It is far below [`DARK`], so that the faint glow that a steep trace leaves each period still builds up to a level, and far above the subnormal numbers.
const GONE: f32 = 1e-4;

/// How far right the bits of a glow shift to give its step in [`SHADES`]: what remains of the fraction, 7 bits, makes 128 steps an octave, from [`DARK`] up to [`FULL_GLOW`].
const SHADE_SHIFT: u32 = 16;

/// The bits of the glow of step 1 of [`SHADES`]: those of [`DARK`], less a step, so that step 0 holds all the glow below it.
const SHADE_BASE: u32 = DARK.to_bits() - (1 << SHADE_SHIFT);

/// The last step of [`SHADES`], that of [`FULL_GLOW`].
const SHADE_LAST: u32 = (FULL_GLOW.to_bits() - SHADE_BASE) >> SHADE_SHIFT;

/// The level, on the scale of FFplay, of each step of glow, which builds up quickly and then saturates: `1 - exp(-glow * GAIN)` in the middle of the step. A glow is a float that is not negative, whose bits grow with it, so that they give its step without a conversion: see [`shade`].
static SHADES: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=SHADE_LAST)
        .map(|step| {
            if step == 0 {
                return 0;
            }
            let at = |step: u32| f32::from_bits(SHADE_BASE + (step << SHADE_SHIFT));
            let glow = (at(step) + at(step + 1)) / 2.0;
            ((1.0 - (-glow * GAIN).exp()) * 255.0).round() as u8
        })
        .collect()
});

/// Returns the step of [`SHADES`] of a glow, which is not negative.
fn shade(glow: f32) -> usize {
    ((glow.to_bits().saturating_sub(SHADE_BASE) >> SHADE_SHIFT).min(SHADE_LAST)) as usize
}

/// Returns the size of the frame for a canvas of `width` by `height` pixels: the canvas size divided by the least whole number that brings it to at most [`MAX_PIXELS`].
pub(super) fn frame_size(width: u32, height: u32) -> (u32, u32) {
    let area = u64::from(width) * u64::from(height);
    let mut divisor = 1;
    while area / (divisor * divisor) > u64::from(MAX_PIXELS) {
        divisor += 1;
    }
    let shrink = |side: u32| (u64::from(side) / divisor).max(u64::from(side.min(1))) as u32;
    (shrink(width), shrink(height))
}

/// A short run of pixels, so a bright point does not keep a whole row or column active.
const RUN: usize = 32;

#[derive(Clone, Copy, Default)]
struct Run {
    peak: f32,
    shown_dark: bool,
}

#[derive(Default)]
enum Trace {
    #[default]
    Spectrum,
    Waveform,
}

/// The glow of each pixel, one layer a channel, colored as FFplay colors the spectrogram: red is the left channel, green the right, and blue their average, so where both glow the picture is gray to white.
#[derive(Default)]
pub(super) struct Phosphor {
    trace: Trace,
    /// The spectrum uses horizontal runs. The oscilloscope stores columns together so each stroke and its glow touch consecutive pixels.
    glow: [Vec<f32>; 2],
    size: (u32, u32),
    runs: Vec<Run>,
    runs_per_row: usize,
}

impl Phosphor {
    pub fn waveform() -> Self {
        Self {
            trace: Trace::Waveform,
            ..Self::default()
        }
    }

    /// Matches the screen to a frame of `width` by `height` pixels; a new size starts dark. Returns whether the size changed.
    pub fn fit(&mut self, width: u32, height: u32) -> bool {
        let (width, height) = match self.trace {
            Trace::Spectrum => (width, height),
            Trace::Waveform => (height, width),
        };
        if self.size == (width, height) {
            return false;
        }
        self.size = (width, height);
        self.runs_per_row = (width as usize).div_ceil(RUN);
        for channel in &mut self.glow {
            channel.clear();
            channel.resize(width as usize * height as usize, 0.0);
        }
        self.runs.clear();
        self.runs
            .resize(self.runs_per_row * height as usize, Run::default());
        true
    }

    /// Fades the glow by what `seconds` take from it. Glow too faint to ever show again goes out, rather than fade on into the subnormal numbers, which are many times slower to compute with, about 70 seconds after it was lit.
    pub fn fade(&mut self, seconds: f64) {
        // A spectrum builds up over many notes. A waveform keeps just the last few sweeps.
        let lifetime = match self.trace {
            Trace::Spectrum => 0.8,
            Trace::Waveform => 0.028,
        };
        let fade = (-seconds / lifetime).exp() as f32;
        let width = self.size.0 as usize;
        if width == 0 {
            return;
        }
        let [left, right] = &mut self.glow;
        for ((left, right), runs) in left
            .chunks_exact_mut(width)
            .zip(right.chunks_exact_mut(width))
            .zip(self.runs.chunks_exact_mut(self.runs_per_row))
        {
            for ((l, r), run) in left.chunks_mut(RUN).zip(right.chunks_mut(RUN)).zip(runs) {
                if run.peak == 0.0 {
                    continue;
                }
                run.peak *= fade;
                if run.peak < GONE {
                    run.peak = 0.0;
                    l.fill(0.0);
                    r.fill(0.0);
                    continue;
                }
                for channel in [l, r] {
                    for cell in channel {
                        let faded = *cell * fade;
                        *cell = if faded < GONE { 0.0 } else { faded };
                    }
                }
            }
        }
    }

    /// Adds `amount` of glow, up to [`FULL_GLOW`], to the pixels of channel `ch` in column `x` from row `top` down to row `bottom`, counted from the top.
    pub fn deposit(&mut self, ch: usize, x: u32, top: u32, bottom: u32, amount: f32) {
        let (width, height) = self.size;
        let Some(glow) = self.glow.get_mut(ch) else {
            return;
        };
        if x >= width {
            return;
        }
        for y in top..=bottom.min(height.saturating_sub(1)) {
            let (Some(cell), Some(run)) = (
                glow.get_mut(y as usize * width as usize + x as usize),
                self.runs
                    .get_mut(y as usize * self.runs_per_row + x as usize / RUN),
            ) else {
                continue;
            };
            *cell = (*cell + amount).min(FULL_GLOW);
            run.peak = run.peak.max(*cell);
        }
    }

    /// Adds a vertical stroke to a waveform. A long stroke crosses several runs. Track the peak just once per run.
    pub fn stroke(&mut self, ch: usize, x: u32, top: u32, bottom: u32, amount: f32) {
        let (height, width) = self.size;
        if x >= width || top > bottom || bottom >= height {
            return;
        }
        let start = x as usize * height as usize;
        let Some(mut cells) = self
            .glow
            .get_mut(ch)
            .and_then(|channel| channel.get_mut(start + top as usize..=start + bottom as usize))
        else {
            return;
        };
        let row = x as usize * self.runs_per_row;
        let Some(runs) = self
            .runs
            .get_mut(row + top as usize / RUN..=row + bottom as usize / RUN)
        else {
            return;
        };
        let mut count = RUN - top as usize % RUN;
        for run in runs {
            let (here, rest) = cells.split_at_mut(count.min(cells.len()));
            // As in shade(), nonnegative glow has the same order as its bits. Integer min and max let the compiler process several cells at once.
            let mut peak = run.peak.to_bits();
            for cell in here {
                let lit = (*cell + amount).to_bits().min(FULL_GLOW.to_bits());
                *cell = f32::from_bits(lit);
                peak = peak.max(lit);
            }
            run.peak = f32::from_bits(peak);
            cells = rest;
            count = RUN;
        }
    }

    /// Returns the glow of channel `ch`, row by row from the top.
    #[cfg(test)]
    pub fn channel(&self, ch: usize) -> &[f32] {
        self.glow.get(ch).map_or(&[], Vec::as_slice)
    }

    /// Turns the glow out, and forgets what the frame shows, which a restart may have cleared or kept.
    pub fn clear(&mut self) {
        for glow in &mut self.glow {
            glow.fill(0.0);
        }
        self.runs.fill(Run::default());
    }

    /// Paints waveform columns at full brightness on both sides of zero. A dark run only needs painting once.
    pub fn paint_waves(&mut self, frame: &mut Frame) {
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        if height == 0 || width == 0 || self.size != (frame.height(), frame.width()) {
            return;
        }
        let shades: &[u8] = &SHADES;
        let level = |g| shades.get(shade(g)).copied().unwrap_or(0);
        let [left, right] = &self.glow;
        let pixels = frame.pixels_mut().as_chunks_mut::<4>().0;
        let mut painted: [Option<Rect>; 8] = [None; 8];
        let bands = (width * height).div_ceil(65536).min(painted.len());
        for (x, ((l, r), runs)) in left
            .chunks_exact(height)
            .zip(right.chunks_exact(height))
            .zip(self.runs.chunks_exact_mut(self.runs_per_row))
            .enumerate()
        {
            let mut first = height;
            let mut end = 0;
            for (i, ((l, r), run)) in l.chunks(RUN).zip(r.chunks(RUN)).zip(runs).enumerate() {
                let dark = run.peak < DARK;
                if dark && run.shown_dark {
                    continue;
                }
                run.shown_dark = dark;
                let y = i * RUN;
                first = first.min(y);
                end = y + l.len();
                let mut index = y * width + x;
                for (&a, &b) in l.iter().zip(r) {
                    if let Some(pixel) = pixels.get_mut(index) {
                        let [red, green, blue] = color(level(a), level(b));
                        *pixel = [red, green, blue, 255];
                    }
                    index += width;
                }
            }
            if first < end
                && let Some(band) = painted.get_mut(x * bands / width)
            {
                let col = Rect {
                    x: x as u32,
                    y: first as u32,
                    width: 1,
                    height: (end - first) as u32,
                };
                *band = Some(band.map_or(col, |rect| rect.union(col)));
            }
        }
        for rect in painted.into_iter().flatten() {
            frame.mark(rect);
        }
    }

    /// Paints a spectrum, dimming toward the bottom. Rows that were black and stay black are left alone.
    pub fn paint(&mut self, frame: &mut Frame) {
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        if width == 0
            || height == 0
            || (width, height) != (self.size.0 as usize, self.size.1 as usize)
        {
            return;
        }
        // Once, rather than for each pixel, which would check every time that the table is built.
        let shades: &[u8] = &SHADES;
        let [left, right] = &self.glow;
        // Bound the number of canvas uploads while excluding dark margins around a sparse trace.
        // Small frames fit in one band. A full-sized screen needs at most eight.
        let mut painted: [Option<Rect>; 8] = [None; 8];
        let bands = (width * height).div_ceil(65536).min(painted.len());
        for (y, (((row_pixels, row_l), row_r), runs)) in frame
            .pixels_mut()
            .chunks_exact_mut(width * 4)
            .zip(left.chunks_exact(width))
            .zip(right.chunks_exact(width))
            .zip(self.runs.chunks_exact_mut(self.runs_per_row))
            .enumerate()
        {
            // The scale of the row in 16-bit fixed point, which rounds a level as `f32::round` does without its call to the C library, which it is on `x86-64` and in WebAssembly.
            let scale = ((height - y) as f32 / height as f32 * 65536.0) as u32;
            let level = |glow: f32| {
                let base = u32::from(shades.get(shade(glow)).copied().unwrap_or(0));
                ((base * scale + 0x8000) >> 16) as u8
            };
            let mut first = width;
            let mut end = 0;
            for (i, (((pixels, l), r), run)) in row_pixels
                .as_chunks_mut::<4>()
                .0
                .chunks_mut(RUN)
                .zip(row_l.chunks(RUN))
                .zip(row_r.chunks(RUN))
                .zip(runs)
                .enumerate()
            {
                let dark = run.peak < DARK;
                if dark && run.shown_dark {
                    continue;
                }
                run.shown_dark = dark;
                first = first.min(i * RUN);
                end = i * RUN + pixels.len();
                if dark {
                    pixels.fill([0, 0, 0, 255]);
                    continue;
                }
                for ((pixel, &l), &r) in pixels.iter_mut().zip(l).zip(r) {
                    // Most of the picture is dark. A glow is not negative, so its bits compare as it does.
                    let [red, green, blue] = if l.to_bits().max(r.to_bits()) < DARK.to_bits() {
                        [0, 0, 0]
                    } else {
                        color(level(l), level(r))
                    };
                    *pixel = [red, green, blue, 255];
                }
            }
            if first < end
                && let Some(band) = painted.get_mut(y * bands / height)
            {
                let row = Rect {
                    x: first as u32,
                    y: y as u32,
                    width: (end - first) as u32,
                    height: 1,
                };
                *band = Some(band.map_or(row, |rect| rect.union(row)));
            }
        }
        for rect in painted.into_iter().flatten() {
            frame.mark(rect);
        }
    }
}
