//! A shared time axis for the stereo field, chromagram, and envelope.

use super::{Cadence, Frame, Rect};

#[derive(Default)]
pub(super) struct History {
    pub cadence: Cadence,
    x: u32,
}

/// Cover about five seconds on a typical screen.
pub(super) fn stride(width: u32) -> u32 {
    width.div_ceil(300).min(12)
}

/// Compress the louder channel and apply the same gain to both, retaining the ratio of their amplitudes even in bright passages.
pub(super) fn levels(power: [f32; 2], gain: f32) -> [f32; 2] {
    let [l, r] = power;
    let peak = l.max(r).sqrt();
    if peak <= 0.0 {
        return [0.0; 2];
    }
    let scale = 255.0 * (1.0 - (-gain * peak).exp()) / peak;
    power.map(|p| p.sqrt() * scale)
}

impl History {
    /// Return the columns in time order. Mark only the new strip, in two parts if it wraps. No light is drawn ahead of the cursor.
    pub fn advance(
        &mut self,
        frame: &mut Frame,
        steps: u32,
    ) -> impl ExactSizeIterator<Item = u32> + use<> {
        let (width, height) = (frame.width(), frame.height());
        let count = (steps * stride(width)).min(width);
        let x = self.x % width.max(1);
        let first = count.min(width - x);
        for (x, width) in [(x, first), (0, count - first)] {
            frame.mark(Rect {
                x,
                y: 0,
                width,
                height,
            });
        }
        self.x = (x + count) % width.max(1);
        (0..count).map(move |dx| if dx < first { x + dx } else { dx - first })
    }

    pub fn reset(&mut self) {
        self.cadence.reset();
        self.x = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_marks_both_parts_at_the_right_edge_and_leaves_the_older_audio_intact() {
        let mut frame = Frame::new(301, 1);
        let mut history = History::default();
        for _ in 0..150 {
            for x in history.advance(&mut frame, 1) {
                frame.set(x, 0, [10, 80, 0]);
            }
        }
        frame.take_dirty();
        let columns = history.advance(&mut frame, 1).collect::<Vec<_>>();
        assert_eq!(columns, [300, 0]);
        let rects = frame.take_dirty();
        assert_eq!(rects.len(), 2);
        assert_eq!((rects[0].x, rects[0].width), (300, 1));
        assert_eq!((rects[1].x, rects[1].width), (0, 1));
        history.reset();
        assert_eq!(history.advance(&mut frame, 1).next(), Some(0));
    }
}
