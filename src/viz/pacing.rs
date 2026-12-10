//! How long a draw loop may wait, so that a high-refresh display does not draw more often than the visualizers or the video change.

use super::Rdft;

/// How early a wait ends before the frame is due, so that the animation frame that follows still lands in time on a 60 Hz display.
const FRAME_LEAD_MS: f64 = 8.0;

/// Shorter waits are skipped, so 120 or 144 fps video draws on every animation frame.
const MIN_SLEEP_MS: u32 = 4;

/// The longest wait, so that a change nothing announces still shows soon.
const MAX_SLEEP_MS: u32 = 50;

/// The most periods one draw catches up on, as in [`Rdft`] and [`Bars`](super::Bars).
const MAX_PERIODS_PER_DRAW: f64 = 4.0;

/// Returns how many milliseconds to wait before requesting an animation frame for content due in `remaining_secs`, or `0` to request it now.
pub fn wait_ms_until(remaining_secs: f64) -> u32 {
    if !remaining_secs.is_finite() || remaining_secs <= 0.0 {
        return 0;
    }
    let delay = (remaining_secs * 1000.0 - FRAME_LEAD_MS).floor();
    if delay < f64::from(MIN_SLEEP_MS) {
        0
    } else {
        (delay as u32).min(MAX_SLEEP_MS)
    }
}

/// Follows the 20 ms period of the visualizers, so that a draw between two periods skips reading audio and drawing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cadence {
    elapsed: f64,
    /// The part of a period that the visualizers kept after they last drew.
    carry: f64,
}

impl Cadence {
    /// Adds `dt` seconds, and returns the seconds to pass to the visualizers once a period is due, or `None` while none is.
    pub fn advance(&mut self, dt: f64) -> Option<f64> {
        let period = Rdft::DEFAULT_PERIOD;
        self.elapsed += dt.max(0.0);
        let total = self.carry + self.elapsed;
        let due = ((total + 1e-9) / period).floor();
        if due < 1.0 {
            return None;
        }
        let step = self.elapsed;
        self.elapsed = 0.0;
        self.carry = if due > MAX_PERIODS_PER_DRAW {
            0.0
        } else {
            (total - due * period).max(0.0)
        };
        Some(step)
    }

    pub fn wait_ms(&self) -> u32 {
        wait_ms_until(self.remaining())
    }

    /// Returns the seconds until a period is due, `0` once one is.
    pub fn remaining(&self) -> f64 {
        (Rdft::DEFAULT_PERIOD - (self.carry + self.elapsed)).max(0.0)
    }

    pub fn reset(&mut self) {
        self.elapsed = 0.0;
        self.carry = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_ms_until_paces_low_fps_and_leaves_high_fps_unthrottled() {
        assert_eq!(wait_ms_until(1.0 / 144.0), 0);
        assert_eq!(wait_ms_until(1.0 / 120.0), 0);
        assert_eq!(wait_ms_until(0.0), 0);
        assert_eq!(wait_ms_until(f64::NAN), 0);
        assert_eq!(wait_ms_until(1.0 / 60.0), 8);
        assert_eq!(wait_ms_until(1.0 / 30.0), 25);
        assert_eq!(wait_ms_until(1.0 / 24.0), 33);
        assert_eq!(wait_ms_until(1.0), MAX_SLEEP_MS);
    }

    #[test]
    fn cadence_skips_between_periods_and_keeps_exact_50hz_average_at_144hz() {
        let mut cadence = Cadence::default();
        let dt = 1.0 / 144.0;
        let mut steps = 0usize;
        let mut total_passed = 0.0;
        for _ in 0..144 {
            if let Some(step) = cadence.advance(dt) {
                steps += 1;
                total_passed += step;
            }
        }
        assert_eq!(steps, 50);
        assert!((total_passed - 1.0).abs() < dt);
        cadence.reset();
        assert_eq!(cadence.advance(dt), None);
        assert_eq!(cadence.wait_ms(), 5);
        assert_eq!(cadence.advance(dt), None);
        assert_eq!(cadence.wait_ms(), 0);
        assert!(cadence.advance(dt).is_some());
        assert!(cadence.wait_ms() >= 10);
    }

    /// The frames of `steps` that draw, as `true`.
    fn draws(steps: impl Iterator<Item = f64>) -> Vec<bool> {
        let mut cadence = Cadence::default();
        steps.map(|dt| cadence.advance(dt).is_some()).collect()
    }

    #[test]
    fn a_page_that_asks_on_the_first_frame_when_due_draws_on_each_request() {
        for hz in [60.0, 75.0, 120.0, 144.0, 240.0] {
            let frame = 1.0 / hz;
            // The first request, at 0, starts the clock and learns when the first period is due.
            let mut cadence = Cadence::default();
            let (mut last, mut due_at) = (0.0, cadence.remaining());
            let (mut requests, mut draws) = (0u32, 0u32);
            for i in 1..=(hz as u32 * 10) {
                let t = f64::from(i) * frame;
                // The page passes the frames before the due time without asking; one of them would find nothing.
                if t + 1e-5 < due_at {
                    let mut early = cadence;
                    assert!(early.advance(t - last).is_none(), "{hz} Hz, frame {i}");
                    continue;
                }
                requests += 1;
                let drew = cadence.advance(t - last).is_some();
                assert!(drew, "{hz} Hz, frame {i}: a request when due draws");
                draws += 1;
                last = t;
                due_at = t + cadence.remaining();
            }
            assert_eq!(requests, draws);
            assert!(
                (499..=501).contains(&draws),
                "{hz} Hz: {draws} draws in 10 s"
            );
        }
    }

    #[test]
    fn steps_of_the_display_draw_in_a_pattern_that_repeats() {
        // At 60 Hz, five frames in six draw, the same five each time.
        let even = draws(std::iter::repeat_n(1.0 / 60.0, 600));
        assert_eq!(even.iter().filter(|&&d| d).count(), 500);
        let first = even.get(..6).unwrap();
        assert!(even.chunks(6).all(|six| six == first), "{even:?}");

        // The same frames, each stepped by when a request came, up to a millisecond either side, lose that pattern.
        let shaken = draws((0..600u32).map(|i| 1.0 / 60.0 + f64::from(i * 7 % 5) / 2000.0 - 0.001));
        assert!(shaken.chunks(6).any(|six| six != first), "{shaken:?}");
    }
}
