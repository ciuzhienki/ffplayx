//! Update the short window across the whole spectrum and restrict later corrections to the bass rows.

use super::super::spectrum::color;
use super::super::{Frame, Rect};
use super::Reassigned;

impl Reassigned {
    /// Draws the newest column at the cursor and the ones before it that windows since have added to.
    pub(super) fn paint(&mut self, frame: &mut Frame, w: f64, delay: f32) {
        let (width, height) = (frame.width(), frame.height());
        let ages = self.drawn.min(self.reach).min(width as usize - 1) as u32;
        let scale = (w * w) as f32;
        let ahead = self.ahead;
        let key = (scale, delay, width);
        let stable = self.last_paint.replace(key) == Some(key);
        // With no energy left to settle, only the cursor can overwrite older sound.
        if stable && self.empty_steps > self.reach + ahead {
            let rect = Rect {
                x: self.xpos,
                y: 0,
                width: 1,
                height,
            };
            frame.fill(rect, [0; 3]);
            frame.mark(rect);
            return;
        }
        let full = if stable && !self.bass_mix.is_empty() {
            ages.min(ahead as u32)
        } else {
            ages
        };
        let mut bass_columns = 0;
        for level in &mut self.levels {
            level.resize(height as usize, 0);
        }
        // Keep the working set compact. A full-screen frame can span a page of memory between adjacent rows.
        let stride = ages as usize + 1;
        self.strip.resize(stride * height as usize, [0, 0, 0, 255]);
        for age in 0..=ages {
            let x = (ages - age) as usize;
            let index = self.reach - age as usize;
            let ready = (age as f32 - delay).clamp(0.0, 1.0);
            // Outside the short window only the bass rows can still change.
            if age > full {
                if ready == 0.0 {
                    continue;
                }
                bass_columns += 1;
            }
            let rows = if age <= full {
                height as usize
            } else {
                self.bass_mix.len().min(height as usize)
            };
            let mixed = if ready > 0.0 {
                self.bass_mix.len().min(rows)
            } else {
                0
            };
            // Compute both square roots on contiguous rows before writing a column to the frame.
            for ((high, bass), levels) in self
                .high
                .channels
                .iter()
                .zip(&self.bass.channels)
                .zip(&mut self.levels)
            {
                let (Some(high), Some(bass)) = (high.ring.get(index), bass.ring.get(index)) else {
                    continue;
                };
                let (low, rest) = levels.split_at_mut(mixed);
                let level = |energy: f32| (scale * energy).sqrt().sqrt().min(255.0) as u8;
                for (((out, &l), &b), &share) in
                    low.iter_mut().zip(high).zip(bass).zip(&self.bass_mix)
                {
                    let mix = ready * share;
                    *out = level(l * (1.0 - mix) + b * mix);
                }
                if age <= full {
                    for (out, &l) in rest.iter_mut().zip(high.iter().skip(mixed)) {
                        *out = level(l);
                    }
                }
            }
            let [left, right] = &self.levels;
            for ((&l, &r), row) in left
                .iter()
                .zip(right)
                .take(rows)
                .zip(self.strip.chunks_exact_mut(stride))
            {
                if let Some(pixel) = row.get_mut(x) {
                    let [r, g, b] = color(l, r);
                    *pixel = [r, g, b, 255];
                }
            }
        }
        copy_strip(
            frame,
            &self.strip,
            stride,
            self.xpos,
            full + 1,
            height,
            (ages - full) as usize,
        );
        if bass_columns > 0 {
            let last = (self.xpos + width - (ages + 1 - bass_columns)) % width;
            copy_strip(
                frame,
                &self.strip,
                stride,
                last,
                bass_columns,
                self.bass_mix.len().min(height as usize) as u32,
                0,
            );
        }
    }
}

/// Copy and mark the bottom `rows` of the last `count` columns, ending at `last` and wrapping at the left edge.
fn copy_strip(
    frame: &mut Frame,
    pixels: &[[u8; 4]],
    stride: usize,
    last: u32,
    count: u32,
    rows: u32,
    start: usize,
) {
    let here = count.min(last + 1);
    let wrapped = count - here;
    let frame_width = frame.width() as usize;
    for (x, width, from) in [
        (last + 1 - here, here, start + wrapped as usize),
        (frame.width() - wrapped, wrapped, start),
    ] {
        if width == 0 {
            continue;
        }
        let target = frame.pixels_mut().as_chunks_mut::<4>().0;
        for (src, dst) in pixels
            .chunks_exact(stride)
            .zip(target.rchunks_exact_mut(frame_width))
            .take(rows as usize)
        {
            if let (Some(src), Some(dst)) = (
                src.get(from..from + width as usize),
                dst.get_mut(x as usize..(x + width) as usize),
            ) {
                dst.copy_from_slice(src);
            }
        }
        frame.mark(Rect {
            x,
            y: frame.height() - rows,
            width,
            height: rows,
        });
    }
}
