//! Playback speeds: presets, the segmented speed slider, and labels.

/// The slowest and fastest speeds the player offers; Chromium plays 0.0625x to 16x.
pub const MIN: f64 = 0.1;
pub const MAX: f64 = 16.0;

/// Speeds of the buttons under the slider.
pub const PRESETS: &[f64] = &[0.5, 0.75, 1.0, 1.5, 2.0, 3.0];

/// Speeds at the evenly spaced marks of the slider; it moves linearly between marks.
pub const MARKS: &[f64] = &[MIN, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, MAX];

/// Speeds that the `[` and `]` keys step through: the presets and the marks.
const STEPS: &[f64] = &[MIN, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 8.0, MAX];

/// Returns where `rate` sits on the slider, from 0 to 1.
pub fn position(rate: f64) -> f64 {
    let rate = rate.clamp(MIN, MAX);
    let segments = (MARKS.len() - 1) as f64;
    let (i, lo, hi) = MARKS
        .windows(2)
        .enumerate()
        .find_map(|(i, pair)| match *pair {
            [lo, hi] if rate <= hi => Some((i, lo, hi)),
            _ => None,
        })
        .unwrap_or((MARKS.len() - 2, MAX, MAX));
    if hi <= lo {
        return 1.0;
    }
    (i as f64 + (rate - lo) / (hi - lo)) / segments
}

/// Returns the speed at `position` (0 to 1) on the slider, rounded to a readable step.
pub fn at(position: f64) -> f64 {
    let scaled = position.clamp(0.0, 1.0) * (MARKS.len() - 1) as f64;
    let i = (scaled.floor() as usize).min(MARKS.len() - 2);
    let (lo, hi) = match MARKS.get(i..i + 2) {
        Some(&[lo, hi]) => (lo, hi),
        _ => (MAX, MAX),
    };
    round(lo + (hi - lo) * (scaled - i as f64))
}

/// Rounds `rate` to 0.05 below 2x, 0.1 below 4x, 0.25 below 8x, and 0.5 above.
pub fn round(rate: f64) -> f64 {
    let step = match rate {
        r if r < 2.0 => 0.05,
        r if r < 4.0 => 0.1,
        r if r < 8.0 => 0.25,
        _ => 0.5,
    };
    ((rate / step).round() * step).clamp(MIN, MAX)
}

/// Returns the next step above or below `rate`, or `None` at either end.
pub fn step(rate: f64, up: bool) -> Option<f64> {
    if up {
        STEPS.iter().copied().find(|&s| s > rate + 1e-9)
    } else {
        STEPS.iter().rev().copied().find(|&s| s < rate - 1e-9)
    }
}

/// Returns the next preset above `rate`, or the first one after the last.
#[cfg_attr(not(feature = "web"), allow(dead_code))]
pub fn next_preset(rate: f64) -> f64 {
    PRESETS
        .iter()
        .copied()
        .find(|&p| p > rate + 1e-9)
        .or_else(|| PRESETS.first().copied())
        .unwrap_or(1.0)
}

/// Formats `rate` as `1x`, `0.75x`, or `1.35x`.
pub fn label(rate: f64) -> String {
    let text = format!("{rate:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text}x")
}

/// Returns whether two speeds are the same for display.
pub fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_maps_marks_and_round_trips() {
        let segments = (MARKS.len() - 1) as f64;
        for (i, &mark) in MARKS.iter().enumerate() {
            assert!(
                (position(mark) - i as f64 / segments).abs() < 1e-9,
                "{mark}"
            );
            assert!(same(at(i as f64 / segments), mark), "{mark}");
        }
        for rate in [0.1, 0.35, 0.75, 1.0, 1.25, 1.5, 2.3, 3.0, 5.5, 12.5, 16.0] {
            assert!(same(at(position(rate)), rate), "{rate}");
        }
        assert!(same(round(1.234), 1.25));
        assert!(same(round(9.7), 9.5));
    }

    #[test]
    fn steps_and_presets_advance_and_wrap() {
        assert_eq!(step(1.0, true), Some(1.5));
        assert_eq!(step(1.0, false), Some(0.75));
        assert_eq!(step(1.2, true), Some(1.5));
        assert_eq!(step(MAX, true), None);
        assert_eq!(step(MIN, false), None);

        assert_eq!(next_preset(1.0), 1.5);
        assert_eq!(next_preset(1.2), 1.5);
        assert_eq!(next_preset(3.0), 0.5);
        assert_eq!(next_preset(16.0), 0.5);
    }

    #[test]
    fn labels_drop_trailing_zeros() {
        assert_eq!(label(1.0), "1x");
        assert_eq!(label(0.75), "0.75x");
        assert_eq!(label(0.1), "0.1x");
        assert_eq!(label(1.35000000001), "1.35x");
        assert_eq!(label(16.0), "16x");
    }
}
