//! How long a draw loop may wait, so that a high-refresh display does not draw more often than the visualizers or the video change.

use super::Rdft;

/// How early a wait ends before the frame is due, so that the animation frame that follows still lands in time on a 60 Hz display.
const FRAME_LEAD_MS: f64 = 8.0;

/// Shorter waits are skipped, so 120 or 144 fps video draws on every animation frame.
const MIN_SLEEP_MS: u32 = 4;

/// The longest wait, so that a change nothing announces still shows soon.
const MAX_SLEEP_MS: u32 = 50;

/// The most columns one draw catches up on, as in [`Rdft`] and [`Bars`](super::Bars).
pub(super) const MAX_COLUMNS_PER_DRAW: u32 = 4;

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

/// Where between two whole numbers of frames in 20 ms a column takes the more: past seven tenths, so that the common displays sit clear of it, and a column leans to the shorter, which moves more often.
const FRAMES_ROUND_UP: f64 = 0.7;

/// How close to that point an estimate of the frame may come and keep the number of frames that a column spans already.
const FRAMES_HOLD: f64 = 0.05;

/// Returns how many display frames of `frame` seconds a column spans, near the 20 ms of FFplay, at least one: one at 60 and 75 Hz, two at 120 Hz, three at 144 Hz, five at 240 Hz. Every column then shows after the same number of frames, where 20 ms on a 60 Hz display would skip one frame in six.
pub fn frames_per_column(frame: f64) -> u32 {
    ((Rdft::DEFAULT_PERIOD / frame - FRAMES_ROUND_UP).ceil() as u32).max(1)
}

/// Says when a column is due, so that a draw between two skips reading audio and drawing.
///
/// A column lasts the 20 ms of FFplay until [`Cadence::lock`] learns the display, and then a whole number of its frames. Locked, a column may come up to half a frame early, which shows on the frame nearest it, and what it leaves within half a frame is dropped rather than carried, so that an estimate of the frame a little off does not shift a column by a frame now and then.
#[derive(Clone, Copy, Debug)]
pub struct Cadence {
    elapsed: f64,
    /// The time past the last column, or before it while locked.
    carry: f64,
    period: f64,
    /// Half a display frame while locked, else none.
    slack: f64,
    frames: Option<u32>,
}

impl Default for Cadence {
    fn default() -> Self {
        Self {
            elapsed: 0.0,
            carry: 0.0,
            period: Rdft::DEFAULT_PERIOD,
            slack: 0.0,
            frames: None,
        }
    }
}

impl Cadence {
    /// Sets a visualizer's period to the one chosen by the stage, starting a fresh column.
    pub(super) fn set_period(&mut self, period: f64) {
        if period > 0.0 {
            *self = Self {
                period,
                ..Self::default()
            };
        }
    }

    /// Returns the time covered by the columns due, for visuals that redraw in place.
    pub(super) fn step(&mut self, elapsed: f64) -> Option<f64> {
        self.advance(elapsed).map(|n| f64::from(n) * self.period)
    }

    /// Locks columns to frames of `frame` seconds, or back to 20 ms for `None`, or for a frame outside 2 to 100 ms; returns whether the period of a column changed, which the visualizers must then take.
    pub fn lock(&mut self, frame: Option<f64>) -> bool {
        let frame = frame.filter(|f| (0.002..=0.1).contains(f));
        let (period, slack, frames) = match frame {
            Some(frame) => {
                let mut n = frames_per_column(frame);
                // An estimate that wavers about the point between two keeps the one it has.
                if let Some(held) = self.frames
                    && held != n
                    && (Rdft::DEFAULT_PERIOD / frame - f64::from(held.min(n)) - FRAMES_ROUND_UP)
                        .abs()
                        < FRAMES_HOLD
                {
                    n = held;
                }
                (f64::from(n) * frame, frame / 2.0, Some(n))
            }
            None => (Rdft::DEFAULT_PERIOD, 0.0, None),
        };
        // A new estimate of the same display moves the period by a hair, which needs no new period.
        let changed = frames != self.frames || (period - self.period).abs() > self.period / 100.0;
        if changed {
            self.period = period;
            self.carry = 0.0;
        }
        self.slack = slack;
        self.frames = frames;
        changed
    }

    /// The seconds of a column, as each step passes them to the visualizers.
    pub fn period(&self) -> f64 {
        self.period
    }

    /// How many display frames a column spans, while locked.
    pub fn frames(&self) -> Option<u32> {
        self.frames
    }

    /// Adds `dt` seconds, and returns how many columns are due, at most four, or `None` while none is.
    pub fn advance(&mut self, dt: f64) -> Option<u32> {
        self.elapsed += dt.max(0.0);
        let total = self.carry + self.elapsed;
        let due = ((total + self.slack + 1e-9) / self.period).floor();
        if due < 1.0 {
            return None;
        }
        self.elapsed = 0.0;
        if due > f64::from(MAX_COLUMNS_PER_DRAW) {
            self.carry = 0.0;
            return Some(MAX_COLUMNS_PER_DRAW);
        }
        let carry = total - due * self.period;
        self.carry = if carry.abs() <= self.slack {
            0.0
        } else {
            carry.max(-self.slack)
        };
        Some(due as u32)
    }

    pub fn wait_ms(&self) -> u32 {
        wait_ms_until(self.remaining())
    }

    /// Returns the seconds until the earliest frame that a column may show on, `0` once one may.
    pub fn remaining(&self) -> f64 {
        (self.period - self.slack - (self.carry + self.elapsed)).max(0.0)
    }

    pub fn reset(&mut self) {
        self.elapsed = 0.0;
        self.carry = 0.0;
    }
}

/// Estimates the frame of a display from the time between animation frames, some of which a loop that waits skips: each lasts a whole number of frames, as many as it is long against a gap of one frame, so that the estimate is their total over the frames they span. A display that changes its refresh, as a variable one does, gives times that are not whole numbers of frames, and no estimate.
#[derive(Clone, Debug, Default)]
pub struct FrameClock {
    /// The newest times between animation frames, in seconds.
    gaps: std::collections::VecDeque<f64>,
}

/// How many gaps the estimate takes, and how many it needs.
const CLOCK_GAPS: usize = 32;
const CLOCK_LEAST: usize = 8;

/// How far from a whole number of frames a gap may be, as timestamps that round to a millisecond leave them.
const CLOCK_TOLERANCE: f64 = 0.25;

impl FrameClock {
    /// Adds the time between two animation frames; one outside 2 to 100 ms, as after a pause, is not a run of frames.
    pub fn push(&mut self, gap: f64) {
        if !(0.002..=0.1).contains(&gap) {
            return;
        }
        if self.gaps.len() == CLOCK_GAPS {
            self.gaps.pop_front();
        }
        self.gaps.push_back(gap);
    }

    pub fn clear(&mut self) {
        self.gaps.clear();
    }

    /// Returns the frame of the display in seconds, once enough gaps agree on one.
    pub fn frame(&self) -> Option<f64> {
        if self.gaps.len() < CLOCK_LEAST {
            return None;
        }
        // The middle of the gaps of one frame, as the shortest may be a millisecond short.
        let shortest = self.gaps.iter().copied().fold(f64::INFINITY, f64::min);
        let mut single = [0.0; CLOCK_GAPS];
        let mut count = 0;
        for (slot, &gap) in single
            .iter_mut()
            .zip(self.gaps.iter().filter(|&&gap| gap <= shortest * 1.5))
        {
            *slot = gap;
            count += 1;
        }
        let single = single.get_mut(..count)?;
        single.sort_unstable_by(f64::total_cmp);
        let unit = *single.get(count / 2)?;
        let (mut time, mut frames, mut whole) = (0.0, 0.0, 0usize);
        for &gap in &self.gaps {
            let n = (gap / unit).round();
            if (1.0..=8.0).contains(&n) && (gap / unit - n).abs() <= CLOCK_TOLERANCE {
                time += gap;
                frames += n;
                whole += 1;
            }
        }
        // Three gaps in four must be whole numbers of frames.
        (whole * 4 >= self.gaps.len() * 3).then_some(time / frames)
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
    fn unlocked_columns_last_20_ms_and_say_how_long_to_wait() {
        let mut cadence = Cadence::default();
        let dt = 1.0 / 144.0;
        let columns: u32 = (0..144).filter_map(|_| cadence.advance(dt)).sum();
        assert_eq!(columns, 50);
        cadence.reset();
        assert_eq!(cadence.advance(dt), None);
        assert_eq!(cadence.wait_ms(), 5);
        assert_eq!(cadence.advance(dt), None);
        assert_eq!(cadence.wait_ms(), 0);
        assert_eq!(cadence.advance(dt), Some(1));
        assert!(cadence.wait_ms() >= 10);
        // A long stall draws at most four columns, and drops the rest.
        assert_eq!(cadence.advance(1.0), Some(4));
        assert_eq!(cadence.advance(0.019), None);
    }

    #[test]
    fn a_column_spans_the_whole_number_of_frames_nearest_20_ms() {
        for (hz, frames) in [
            (30.0, 1),
            (50.0, 1),
            (59.94, 1),
            (60.0, 1),
            (75.0, 1),
            (90.0, 2),
            (100.0, 2),
            (120.0, 2),
            (144.0, 3),
            (165.0, 3),
            (240.0, 5),
        ] {
            assert_eq!(frames_per_column(1.0 / hz), frames, "{hz} Hz");
        }
    }

    #[test]
    fn locking_sets_the_period_and_a_hair_of_difference_keeps_it() {
        let mut cadence = Cadence::default();
        assert!(cadence.lock(Some(1.0 / 144.0)));
        assert_eq!(cadence.frames(), Some(3));
        assert!((cadence.period() - 3.0 / 144.0).abs() < 1e-12);
        assert!(!cadence.lock(Some(1.0 / 144.0 * 1.004)));
        assert!(!cadence.lock(Some(1.0 / 144.0)));
        // Nothing steady, or a frame no display has, goes back to 20 ms.
        assert!(cadence.lock(None));
        assert_eq!((cadence.period(), cadence.frames()), (0.02, None));
        assert!(!cadence.lock(Some(0.5)));
        assert!(!cadence.lock(Some(f64::NAN)));

        // About the point between one frame and two, at 85 Hz, an estimate that wavers keeps its number.
        assert!(cadence.lock(Some(1.0 / 84.0)));
        assert_eq!(cadence.frames(), Some(1));
        cadence.lock(Some(1.0 / 85.5));
        assert_eq!(cadence.frames(), Some(1));
        assert!(cadence.lock(Some(1.0 / 90.0)));
        assert_eq!(cadence.frames(), Some(2));
    }

    /// Plays a page at `hz` for ten seconds, whose timestamps round to a millisecond and whose estimate of the frame is `error` off, dropping the frames in `dropped`, and asking only on the first frame on which a column may show. Returns the frame of each request and how many columns it drew.
    fn page(hz: f64, error: f64, dropped: &[u32]) -> Vec<(u32, u32)> {
        let frame = 1.0 / hz;
        let mut cadence = Cadence::default();
        cadence.lock(Some(frame * (1.0 + error)));
        let at = |i: u32| (f64::from(i) * frame * 1000.0).round() / 1000.0;
        // The first request, on frame 0, starts the clock and learns when a column may show.
        let (mut last, mut due_at) = (0.0, cadence.remaining());
        let mut requests = Vec::new();
        for i in 1..=(hz as u32 * 10) {
            if dropped.contains(&i) {
                continue;
            }
            let t = at(i);
            if t + 1e-5 < due_at {
                let mut early = cadence;
                assert!(early.advance(t - last).is_none(), "{hz} Hz, frame {i}");
                continue;
            }
            let columns = cadence.advance(t - last).unwrap_or(0);
            requests.push((i, columns));
            last = t;
            due_at = t + cadence.remaining();
        }
        requests
    }

    #[test]
    fn locked_columns_come_every_so_many_frames_however_the_clock_is_off() {
        for hz in [59.94, 60.0, 75.0, 120.0, 144.0, 165.0, 240.0] {
            let n = frames_per_column(1.0 / hz);
            for error in [-0.005, 0.0, 0.005] {
                let requests = page(hz, error, &[]);
                assert!(
                    requests.iter().all(|&(_, columns)| columns == 1),
                    "{hz} Hz, {error}: each request draws one column"
                );
                assert!(
                    requests.windows(2).all(|w| w[1].0 - w[0].0 == n),
                    "{hz} Hz, {error}: a column every {n} frames: {:?}",
                    requests.iter().map(|r| r.0).take(20).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn a_dropped_frame_draws_two_columns_and_shifts_nothing() {
        let requests = page(60.0, 0.002, &[100, 300, 301]);
        let columns: u32 = requests.iter().map(|r| r.1).sum();
        assert_eq!(columns, 600, "one column a frame over 10 s");
        assert!(requests.contains(&(101, 2)) && requests.contains(&(302, 3)));
        assert!(
            requests
                .iter()
                .filter(|r| r.1 == 1)
                .all(|r| r.0 != 101 && r.0 != 302)
        );
    }

    fn clock(gaps: impl IntoIterator<Item = f64>) -> Option<f64> {
        let mut clock = FrameClock::default();
        for gap in gaps {
            clock.push(gap);
        }
        clock.frame()
    }

    #[test]
    fn the_frame_comes_from_runs_of_whole_frames() {
        // 144 Hz, stamped to the millisecond, some gaps two or three frames long, as a loop that waits leaves them.
        let frame = 1.0 / 144.0;
        let stamps: Vec<f64> = [0, 2, 3, 5, 6, 9, 10, 11, 13, 14, 16, 17, 19, 20, 23, 24, 25]
            .iter()
            .map(|&i: &u32| (f64::from(i) * frame * 1000.0).round() / 1000.0)
            .collect();
        let estimate = clock(stamps.windows(2).map(|w| w[1] - w[0])).unwrap();
        assert!((estimate / frame - 1.0).abs() < 0.005, "{estimate}");

        // A variable display, or too few frames, gives no estimate; a pause is no frame.
        let varying = [7.0, 9.6, 12.4, 8.1, 11.2, 13.0, 7.4, 10.5]
            .iter()
            .cycle()
            .take(32)
            .map(|ms| ms / 1000.0);
        assert_eq!(clock(varying), None);
        assert_eq!(clock(std::iter::repeat_n(frame, 7)), None);
        assert_eq!(clock(std::iter::repeat_n(0.5, 20)), None);
        assert!(clock(std::iter::repeat_n(frame, 8)).is_some());
    }
}
