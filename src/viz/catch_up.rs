//! How a draw that comes late catches up, the same on both targets.

/// The most steps one draw takes, as [`Rdft`](super::Rdft) draws at most as many columns at once.
const MAX_STEPS: usize = 4;

/// Splits a draw of several columns, as after a stall, into one step a column, each with the audio of its own time: a spectrogram then gets columns that differ, rather than several drawn from the newest audio.
///
/// A draw reads [`CatchUp::read_len`] samples and calls the visualizers once for each of [`CatchUp::steps`], with the period of a column, which the visualizers take as theirs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatchUp {
    steps: usize,
    period: f64,
    period_samples: usize,
}

impl CatchUp {
    /// Plans `columns` columns of `period` seconds, at most four, from audio at `sample_rate`.
    pub fn new(columns: u32, period: f64, sample_rate: f32) -> Self {
        Self {
            steps: (columns as usize).clamp(1, MAX_STEPS),
            period,
            period_samples: (f64::from(sample_rate) * period).round() as usize,
        }
    }

    /// Returns how many of the newest samples to read for windows of at most `longest`.
    pub fn read_len(&self, longest: usize) -> usize {
        longest + (self.steps - 1) * self.period_samples
    }

    /// Returns, oldest first, for each step the end of its window in the `len` samples read, and the seconds it advances: one period each.
    pub fn steps(&self, len: usize) -> impl Iterator<Item = (usize, f64)> + use<> {
        let Self {
            steps,
            period,
            period_samples,
        } = *self;
        (0..steps).map(move |i| {
            let later = steps - 1 - i;
            (len.saturating_sub(later * period_samples), period)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_takes_one_step_of_the_newest_audio() {
        let plan = CatchUp::new(1, 1.0 / 60.0, 48_000.0);
        assert_eq!(plan.read_len(2048), 2048);
        assert_eq!(plan.steps(2048).collect::<Vec<_>>(), [(2048, 1.0 / 60.0)]);
    }

    #[test]
    fn several_columns_step_through_older_audio() {
        let plan = CatchUp::new(3, 0.02, 48_000.0);
        // Three periods of 960 samples: two of them before the newest window.
        assert_eq!(plan.read_len(2048), 2048 + 2 * 960);
        let steps: Vec<_> = plan.steps(2048 + 2 * 960).collect();
        assert_eq!(
            steps,
            [(2048, 0.02), (2048 + 960, 0.02), (2048 + 2 * 960, 0.02)]
        );
    }

    #[test]
    fn a_long_stall_takes_at_most_four_steps() {
        let plan = CatchUp::new(50, 0.02, 44_100.0);
        assert_eq!(plan.steps(10_000).count(), MAX_STEPS);
        assert_eq!(CatchUp::new(0, 0.02, 44_100.0).steps(10).count(), 1);
    }
}
