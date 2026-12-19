//! Each channel of each window owns its transforms and energy contributions.
//! Each one adds energy to its own ring in bin order before the drawing thread reads it.

use super::*;

#[derive(Clone, Copy)]
struct Request<'a> {
    samples: Samples<'a>,
    short: usize,
    top: f64,
    weight: f64,
    height: u32,
    period: f64,
    mono: bool,
    reach: usize,
    ahead: usize,
}

impl Reassigned {
    pub(super) fn analyze(&mut self, samples: Samples<'_>, height: u32) {
        for channel in self.channels_mut() {
            channel.moves.clear();
        }
        if samples.sample_rate <= 0.0 || !samples.sample_rate.is_finite() || samples.is_silent() {
            return;
        }
        let layout = self.bass_layout(height, samples.sample_rate);
        let short = self.short_len(height, samples.sample_rate);
        // Preserve the upper frequency and level calibration when the FFT stops growing.
        let top =
            f64::from(self.sizing.bins(height)) * self.sizing.bin_hz(height, samples.sample_rate);
        let request = Request {
            samples,
            short,
            top,
            weight: self.sizing.weight(height, short),
            height,
            period: self.cadence.period(),
            mono: samples.left == samples.right,
            reach: self.reach,
            ahead: self.ahead,
        };
        // Small transforms cost too little to cover waking a pool on each draw.
        let changed = self.workers.run(short >= 2048, |scope| {
            let changed =
                layout.is_some_and(|layout| self.bass.analyze(request, Some(layout), scope));
            self.high.analyze(request, None, scope);
            changed
        });
        if changed {
            self.last_paint = None;
            self.bass_mix.clear();
            self.bass_mix.extend(self.bass.axis.bass_weights(height));
        }
    }
}

impl Band {
    /// Both windows end at the same sample. The center of the longer one belongs to an earlier column.
    fn analyze<'s>(
        &'s mut self,
        request: Request<'s>,
        bass: Option<Layout>,
        scope: Option<&parallel::Scope<'s>>,
    ) -> bool {
        let Request {
            samples,
            short,
            top,
            weight,
            height,
            period,
            mono,
            reach,
            ahead,
        } = request;
        let original_rate = f64::from(samples.sample_rate);
        let (len, rate, bins, delay, calibration) = if let Some(layout) = bass {
            let len = layout.decimated_len;
            let rate = original_rate / layout.decim as f64;
            // Include bins that can still move into the crossover.
            let bins =
                ((top.min(CROSSOVER_HI) * len as f64 / rate).ceil() as usize + 2).min(len / 2);
            let delay = (layout.input_len - short) as f64 / (2.0 * original_rate);
            // Match integrated power. The mean squared Welch and Hann weights are 8/15 and 3/8.
            let calibration = (short as f64 / len as f64).powi(2) * (64.0 / 45.0);
            (len, rate, bins, delay, calibration)
        } else {
            let visible = (top * short as f64 / original_rate).ceil() as usize;
            (short, original_rate, visible.min(short / 2), 0.0, 1.0)
        };
        if len < 4 || top <= 0.0 {
            return false;
        }
        let pad = padding(len);
        let padded = len * pad;
        let changed = self.axis.update(len, rate, bins, height, top);
        let axis = &self.axis;
        let w = weight * calibration.sqrt();
        let floor = (MIN_LEVEL * MIN_LEVEL / w).powi(2);
        // The energy of a bin that would draw at level 0 even alone in a pixel, which its parts and what it shares a pixel with do not exceed.
        let unseen = (1.0 / w).powi(2);
        // Each padded bin takes its part of the energy of a bin of the window.
        let part = calibration / pad as f64;
        let (max_shift, max_late) = (MAX_BIN_SHIFT * pad as f64, len as f64 / 2.0);
        let analyze = move |work: &mut Channel, channel: &[f32]| {
            if !mono && channel.iter().all(|&v| v == 0.0) {
                return;
            }
            let input = match bass {
                Some(layout) => work.decimator.sliding_samples(channel, layout),
                None => channel,
            };
            let [plain, slope, timed] = work.windowed.transform(input, len, padded);
            for bin in &axis.bins {
                let k = bin.index;
                let (Some(&x), Some(&d), Some(&t)) = (plain.get(k), slope.get(k), timed.get(k))
                else {
                    break;
                };
                let (x, d, t) = (widen(x), widen(d), widen(t));
                let power = x.norm_sqr();
                if power < unseen {
                    continue;
                }
                let energy = (power * part * bin.stride / bin.share) as f32;
                if power >= floor {
                    let shift = -(d * x.conj()).im / power * padded as f64 / TAU;
                    let late = (t * x.conj()).re / power;
                    let at = k as f64 + shift;
                    let hz = at * axis.hz_per_bin;
                    if shift.abs() <= max_shift
                        && late.abs() <= max_late
                        && hz > axis.bottom
                        && hz < top
                    {
                        let row = axis.row_at(at) as f32;
                        work.moves.push(Move {
                            column: ((late / rate - delay) / period) as f32,
                            rows: (row, row),
                            energy,
                        });
                        continue;
                    }
                }
                if let Some(rows) = bin.fallback {
                    work.moves.push(Move {
                        column: (-delay / period) as f32,
                        rows,
                        energy,
                    });
                }
            }
            work.accumulate(reach, ahead);
        };
        let [left, right] = &mut self.channels;
        let copy = if mono {
            Some(right)
        } else {
            parallel::submit(scope, move || analyze(right, samples.right));
            None
        };
        let first = move || {
            analyze(left, samples.left);
            if let Some(other) = copy {
                other.moves.clone_from(&left.moves);
                other.accumulate(reach, ahead);
            }
        };
        if bass.is_some() {
            parallel::submit(scope, first);
        } else {
            first();
        }
        changed
    }
}
