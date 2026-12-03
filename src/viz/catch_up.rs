//! How a draw that comes late catches up, the same on both targets.

use super::Rdft;

/// The most steps one draw takes, as [`Rdft`] draws at most as many columns at once.
const MAX_STEPS: usize = 4;

/// Splits the time since the previous draw into steps of one column period, each with the
/// audio of its own time: after a stall, a spectrogram then gets columns that differ, rather
/// than several drawn from the newest audio.
///
/// A draw reads [`CatchUp::read_len`] samples and calls the visualizers once for each of
/// [`CatchUp::steps`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatchUp {
    steps: usize,
    period: f64,
    period_samples: usize,
    elapsed: f64,
}

impl CatchUp {
    /// Plans a draw `elapsed` seconds after the previous one, of samples at `sample_rate`.
    pub fn new(elapsed: f64, sample_rate: f32) -> Self {
        let period = Rdft::DEFAULT_PERIOD;
        let elapsed = elapsed.max(0.0);
        // Below two periods the draw takes one step, so that a frame a little late, such as
        // one at 30 Hz, reads one window as usual.
        let steps = if elapsed >= period * 1.9 {
            ((elapsed / period).floor() as usize).clamp(1, MAX_STEPS)
        } else {
            1
        };
        Self {
            steps,
            period,
            period_samples: (f64::from(sample_rate) * period).round() as usize,
            elapsed,
        }
    }

    /// Returns how many of the newest samples to read for windows of at most `longest`.
    pub fn read_len(&self, longest: usize) -> usize {
        longest + (self.steps - 1) * self.period_samples
    }

    /// Returns, oldest first, for each step the end of its window in the `len` samples read,
    /// and the seconds it advances; the steps add up to the elapsed time.
    pub fn steps(&self, len: usize) -> impl Iterator<Item = (usize, f64)> + use<> {
        let Self {
            steps,
            period,
            period_samples,
            elapsed,
        } = *self;
        (0..steps).map(move |i| {
            let later = steps - 1 - i;
            let advance = if later == 0 {
                (elapsed - (steps - 1) as f64 * period).max(0.0)
            } else {
                period
            };
            (len.saturating_sub(later * period_samples), advance)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_on_time_takes_one_step_of_the_newest_audio() {
        let plan = CatchUp::new(1.0 / 60.0, 48_000.0);
        assert_eq!(plan.read_len(2048), 2048);
        assert_eq!(plan.steps(2048).collect::<Vec<_>>(), [(2048, 1.0 / 60.0)]);
    }

    #[test]
    fn a_late_frame_steps_through_older_audio() {
        let plan = CatchUp::new(0.065, 48_000.0);
        // Three periods of 960 samples: two of them before the newest window.
        assert_eq!(plan.read_len(2048), 2048 + 2 * 960);
        let steps: Vec<_> = plan.steps(2048 + 2 * 960).collect();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].0, 2048);
        assert_eq!(steps[1].0, 2048 + 960);
        assert_eq!(steps[2].0, 2048 + 2 * 960);
        let total: f64 = steps.iter().map(|&(_, advance)| advance).sum();
        assert!((total - 0.065).abs() < 1e-12);
    }

    #[test]
    fn a_long_stall_takes_at_most_four_steps() {
        let plan = CatchUp::new(1.0, 44_100.0);
        assert_eq!(plan.steps(10_000).count(), MAX_STEPS);
    }
}
