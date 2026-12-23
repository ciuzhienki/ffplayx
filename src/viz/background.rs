//! How long drawing may continue after the player goes out of view.

/// Allow one track from the last visible frame, at most five minutes. Streams without a duration get three minutes. Changing tracks while hidden keeps the original deadline.
pub(crate) fn draw_until_ms(now_ms: u64, duration: f64) -> u64 {
    let seconds = if duration.is_finite() && duration > 0.0 {
        duration.min(300.0)
    } else {
        180.0
    };
    now_ms.saturating_add((seconds * 1000.0).ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_drawing_has_a_limit_even_for_a_live_stream() {
        assert_eq!(draw_until_ms(1000, 2.5), 3500);
        assert_eq!(draw_until_ms(1000, 245.0), 246_000);
        assert_eq!(draw_until_ms(1000, 7200.0), 301_000);
        for duration in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(draw_until_ms(1000, duration), 181_000);
        }
    }
}
