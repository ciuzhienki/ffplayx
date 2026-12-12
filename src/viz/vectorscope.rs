//! The vectorscope: the left channel on the horizontal axis against the right on the vertical, redrawn each period as a glowing white trace after the vectorscope of Academo.

use super::phosphor::{self, MAX_PERIODS_PER_DRAW};
use super::{Frame, Rect, Samples, Visualizer};

/// The quietest sample that draws a trace, one step of 16-bit audio, so that digital silence leaves the frame dark.
const SILENCE: f32 = 1.0 / 32768.0;

/// The alpha of the two wider glow strokes that Academo stacks over its core stroke 1 pixel wide (`lineWidth` 3 and 4 at `0.3` alpha).
const GLOW_ALPHA: f32 = 0.3;

/// The farthest distance in pixels from the center line that the widest stroke, 4 pixels wide, reaches, including its half-pixel feather.
const MAX_DIST: f32 = 2.5;
const MAX_DIST_SQ: f32 = MAX_DIST * MAX_DIST;

/// The left channel against the right, sample by sample, redrawn from scratch each period as a white glowing line from sample to sample.
///
/// The left channel runs left to right and the right channel runs bottom to top, without rotation or nonlinear compression: mono (`L == R`) leans up to the right, out-of-phase sound leans up to the left, left-only lies horizontal, right-only stands vertical, and quadrature stereo opens into a circle.
///
/// Full scale reaches the edge, as the default linear scale of FFmpeg's `avectorscope` draws it, so that quiet music draws a small trace and loud music a large one.
///
/// Each period clears the frame and traces the latest window once with three stacked strokes, a white core 1 pixel wide and two translucent halos 3 and 4 pixels wide, on black, so black turns transparent when layered over a spectrogram.
pub struct Vectorscope {
    period: f64,
    pending: f64,
    /// Squared distance in pixels from each pixel center to the nearest segment of the current frame, capped at [`MAX_DIST_SQ`].
    dist_sq: Vec<f32>,
    size: (u32, u32),
    /// Where `dist_sq` may hold less than [`MAX_DIST_SQ`]: the pixels near the last trace.
    traced: Option<Area>,
    /// What the frame shows.
    shown: Shown,
}

/// What the frame of a [`Vectorscope`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// Anything, after a start or a restart, which may have kept the picture or cleared it.
    Unknown,
    /// Black, all of it.
    Dark,
    /// A trace inside this area, and black around it.
    Lit(Area),
}

/// A rectangle of pixels, from the first column and row to the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Area {
    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn add(area: Option<Self>, other: Self) -> Option<Self> {
        Some(area.map_or(other, |a| a.union(other)))
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.x0,
            y: self.y0,
            width: self.x1 - self.x0 + 1,
            height: self.y1 - self.y0 + 1,
        }
    }
}

impl Vectorscope {
    pub const DEFAULT_PERIOD: f64 = 0.02;

    pub fn new() -> Self {
        Self {
            period: Self::DEFAULT_PERIOD,
            pending: 0.0,
            dist_sq: Vec::new(),
            size: (0, 0),
            traced: None,
            shown: Shown::Unknown,
        }
    }

    /// Returns the Cartesian coordinates `(left, right)` of a sample, or `None` when either channel is non-finite.
    fn point(left: f32, right: f32) -> Option<(f32, f32)> {
        (left.is_finite() && right.is_finite()).then_some((left, right))
    }

    /// Maps squared distance from the line to a monochrome brightness, matching three stacked strokes of widths 1 (opaque), 3 (`0.3` alpha), and 4 (`0.3` alpha).
    fn shade(d_sq: f32) -> u8 {
        if d_sq >= MAX_DIST_SQ {
            return 0;
        }
        let d = d_sq.sqrt();
        let core = (1.0 - d).clamp(0.0, 1.0);
        let inner = (2.0 - d).clamp(0.0, 1.0) * GLOW_ALPHA;
        let outer = (2.5 - d).clamp(0.0, 1.0) * GLOW_ALPHA;
        let v = core * (1.0 - inner) + inner;
        let v = v * (1.0 - outer) + outer;
        // Rounded to the nearest, as `round` does for a value that is not negative, without its call to the C library.
        (v * 255.0 + 0.5) as u8
    }

    /// Clips a segment to the frame expanded by [`MAX_DIST`] using Liang-Barsky in double precision so extreme samples cannot overflow or waste work off screen.
    fn clip_segment(
        from: (f32, f32),
        to: (f32, f32),
        size: (u32, u32),
    ) -> Option<((f32, f32), (f32, f32))> {
        let (x0, y0) = (f64::from(from.0), f64::from(from.1));
        let (x1, y1) = (f64::from(to.0), f64::from(to.1));
        let (dx, dy) = (x1 - x0, y1 - y0);
        let pad = f64::from(MAX_DIST);
        let min_x = -pad;
        let min_y = -pad;
        let max_x = f64::from(size.0.saturating_sub(1)) + pad;
        let max_y = f64::from(size.1.saturating_sub(1)) + pad;
        let mut t0 = 0.0f64;
        let mut t1 = 1.0f64;
        for (p, q) in [
            (-dx, x0 - min_x),
            (dx, max_x - x0),
            (-dy, y0 - min_y),
            (dy, max_y - y0),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    return None;
                }
                continue;
            }
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return None;
                }
                t1 = t1.min(r);
            }
        }
        Some((
            ((x0 + t0 * dx) as f32, (y0 + t0 * dy) as f32),
            ((x0 + t1 * dx) as f32, (y0 + t1 * dy) as f32),
        ))
    }

    /// Updates `self.dist_sq` with the squared distance from nearby pixels to the segment `from..to`, and adds them to `self.traced`.
    fn trace_segment(&mut self, from: (f32, f32), to: (f32, f32), size: (u32, u32)) {
        let Some(((x0, y0), (x1, y1))) = Self::clip_segment(from, to, size) else {
            return;
        };
        let (width, height) = size;
        let (w_max, h_max) = (width as i32 - 1, height as i32 - 1);
        // The pixels within reach of the segment, which the loops below stay inside.
        let near = Area {
            x0: floor_i32(x0.min(x1) - MAX_DIST).clamp(0, w_max) as u32,
            y0: floor_i32(y0.min(y1) - MAX_DIST).clamp(0, h_max) as u32,
            x1: ceil_i32(x0.max(x1) + MAX_DIST).clamp(0, w_max) as u32,
            y1: ceil_i32(y0.max(y1) + MAX_DIST).clamp(0, h_max) as u32,
        };
        self.traced = Area::add(self.traced, near);
        let stride = width as usize;
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len_sq = dx * dx + dy * dy;

        if len_sq <= 1e-6 {
            let x_lo = floor_i32(x0 - MAX_DIST).max(0);
            let x_hi = ceil_i32(x0 + MAX_DIST).min(w_max);
            let y_lo = floor_i32(y0 - MAX_DIST).max(0);
            let y_hi = ceil_i32(y0 + MAX_DIST).min(h_max);
            for y in y_lo..=y_hi {
                let ry = y as f32 - y0;
                let row = y as usize * stride;
                for x in x_lo..=x_hi {
                    let rx = x as f32 - x0;
                    let d_sq = rx * rx + ry * ry;
                    if d_sq < MAX_DIST_SQ
                        && let Some(cell) = self.dist_sq.get_mut(row + x as usize)
                    {
                        *cell = cell.min(d_sq);
                    }
                }
            }
            return;
        }

        let inv_len_sq = 1.0 / len_sq;
        let (x_min, x_max) = (x0.min(x1), x0.max(x1));
        let (y_min, y_max) = (y0.min(y1), y0.max(y1));
        let y_lo = floor_i32(y_min - MAX_DIST).max(0);
        let y_hi = ceil_i32(y_max + MAX_DIST).min(h_max);
        let (x_bound_lo, x_bound_hi) = (x_min - MAX_DIST, x_max + MAX_DIST);
        // A row at a time, whatever the slope, so that the pixels of a row, which lie together in memory, are visited together, in a loop that the compiler turns into one on several pixels at once. Where the segment is across a row, the pixels near it are those within `span` of where it crosses.
        let across = dy.abs() > 1e-3;
        let slope = if across { dx / dy } else { 0.0 };
        let span = MAX_DIST * (1.0 + slope * slope).sqrt();
        for y in y_lo..=y_hi {
            let fy = y as f32;
            let (x_lo, x_hi) = if across {
                let x_line = x0 + (fy - y0) * slope;
                (
                    floor_i32((x_line - span).max(x_bound_lo)).max(0),
                    ceil_i32((x_line + span).min(x_bound_hi)).min(w_max),
                )
            } else {
                (
                    floor_i32(x_bound_lo).max(0),
                    ceil_i32(x_bound_hi).min(w_max),
                )
            };
            if x_lo > x_hi {
                continue;
            }
            let ry = fy - y0;
            let ry_dy = ry * dy;
            let row = y as usize * stride;
            let Some(cells) = self
                .dist_sq
                .get_mut(row + x_lo as usize..=row + x_hi as usize)
            else {
                continue;
            };
            let first = x_lo as f32 - x0;
            let near = |rx: f32, cell: &mut f32| {
                let t = ((rx * dx + ry_dy) * inv_len_sq).clamp(0.0, 1.0);
                let (px, py) = (rx - t * dx, ry - t * dy);
                let d_sq = px * px + py * py;
                // A cell is at most `MAX_DIST_SQ`, so what lies beyond reach changes nothing.
                *cell = cell.min(d_sq);
            };
            // Four pixels at a time, which the compiler turns into one operation each on four lanes; a row is a few pixels long, too short for a loop of any length to pay.
            let (quads, rest) = cells.as_chunks_mut::<4>();
            for (q, quad) in quads.iter_mut().enumerate() {
                let at = first + (q * 4) as f32;
                for (lane, cell) in quad.iter_mut().enumerate() {
                    near(at + lane as f32, cell);
                }
            }
            let at = first + (quads.len() * 4) as f32;
            for (lane, cell) in rest.iter_mut().enumerate() {
                near(at + lane as f32, cell);
            }
        }
    }

    /// Matches `dist_sq` to a frame of `width` by `height` pixels and sets it back to [`MAX_DIST_SQ`] where the last trace left it lower.
    fn fit(&mut self, width: u32, height: u32) {
        if self.size != (width, height) {
            self.size = (width, height);
            self.dist_sq.clear();
            self.dist_sq
                .resize(width as usize * height as usize, MAX_DIST_SQ);
            self.traced = None;
            self.shown = Shown::Unknown;
        }
        if let Some(area) = self.traced.take() {
            for row in self.rows_mut(area) {
                row.fill(MAX_DIST_SQ);
            }
        }
    }

    /// Returns the part of each row of `dist_sq` inside `area`.
    fn rows_mut(&mut self, area: Area) -> impl Iterator<Item = &mut [f32]> {
        let width = self.size.0 as usize;
        self.dist_sq
            .chunks_exact_mut(width.max(1))
            .skip(area.y0 as usize)
            .take((area.y1 - area.y0 + 1) as usize)
            .filter_map(move |row| row.get_mut(area.x0 as usize..=area.x1 as usize))
    }

    /// Paints `area` of the frame from `dist_sq`, and marks it.
    fn paint(&self, frame: &mut Frame, area: Area) {
        let width = self.size.0 as usize;
        let (x0, x1) = (area.x0 as usize, area.x1 as usize);
        for (pixels, dist_sq) in frame
            .pixels_mut()
            .chunks_exact_mut(width * 4)
            .zip(self.dist_sq.chunks_exact(width))
            .skip(area.y0 as usize)
            .take((area.y1 - area.y0 + 1) as usize)
        {
            let (Some(pixels), Some(dist_sq)) = (
                pixels.as_chunks_mut::<4>().0.get_mut(x0..=x1),
                dist_sq.get(x0..=x1),
            ) else {
                continue;
            };
            for (pixel, &d_sq) in pixels.iter_mut().zip(dist_sq) {
                let v = Self::shade(d_sq);
                *pixel = [v, v, v, 255];
            }
        }
        frame.mark(area.rect());
    }

    /// Traces the samples of the last period, `left` against `right`, with full scale at the edge of the largest centered square, and paints what changed; on silence, clears what the last trace lit.
    fn trace(&mut self, left: &[f32], right: &[f32], frame: &mut Frame) {
        let size = self.size;
        let has_signal = left
            .iter()
            .zip(right)
            .any(|(&l, &r)| l.is_finite() && r.is_finite() && l.abs().max(r.abs()) >= SILENCE);
        if !has_signal {
            let clear = match self.shown {
                Shown::Unknown => Some(self.whole()),
                Shown::Lit(area) => Some(area),
                Shown::Dark => None,
            };
            if let Some(area) = clear {
                frame.fill(area.rect(), [0, 0, 0]);
                frame.mark(area.rect());
            }
            self.shown = Shown::Dark;
            return;
        }

        let middle = ((size.0 - 1) as f32 / 2.0, (size.1 - 1) as f32 / 2.0);
        let radius = (size.0.min(size.1) - 1) as f32 / 2.0;
        let mut prev: Option<(f32, f32)> = None;
        let mut isolated: Option<(f32, f32)> = None;
        for (&l, &r) in left.iter().zip(right) {
            let Some((x, y)) = Self::point(l, r) else {
                if let Some(p) = isolated.take() {
                    self.trace_segment(p, p, size);
                }
                prev = None;
                continue;
            };
            let to = (middle.0 + x * radius, middle.1 - y * radius);
            if let Some(from) = prev {
                self.trace_segment(from, to, size);
                isolated = None;
            } else {
                isolated = Some(to);
            }
            prev = Some(to);
        }
        if let Some(p) = isolated {
            self.trace_segment(p, p, size);
        }
        // What the trace lit now, and what it lit before, which goes dark.
        let area = match self.shown {
            Shown::Unknown => Some(self.whole()),
            Shown::Dark => self.traced,
            Shown::Lit(before) => Area::add(self.traced, before),
        };
        if let Some(area) = area {
            self.paint(frame, area);
        }
        self.shown = self.traced.map_or(Shown::Dark, Shown::Lit);
    }

    /// The whole frame, as an area.
    fn whole(&self) -> Area {
        Area {
            x0: 0,
            y0: 0,
            x1: self.size.0 - 1,
            y1: self.size.1 - 1,
        }
    }
}

/// Returns `v` rounded down, as `f32::floor` and a cast to `i32` do, without the call to the C library that `floor` is on `x86-64`.
fn floor_i32(v: f32) -> i32 {
    let whole = v as i32;
    whole - i32::from((whole as f32) > v)
}

/// Returns `v` rounded up, as `f32::ceil` and a cast to `i32` do, without the call to the C library.
fn ceil_i32(v: f32) -> i32 {
    let whole = v as i32;
    whole + i32::from((whole as f32) < v)
}

impl Default for Vectorscope {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns the newest `count` samples of each channel, as many of each, or all where there are fewer.
fn newest(samples: Samples<'_>, count: usize) -> (&[f32], &[f32]) {
    let count = count.min(samples.left.len()).min(samples.right.len());
    let tail = |channel: &[f32]| channel.len() - count;
    (
        samples.left.get(tail(samples.left)..).unwrap_or_default(),
        samples.right.get(tail(samples.right)..).unwrap_or_default(),
    )
}

impl Visualizer for Vectorscope {
    /// The samples of one period, which the trace draws.
    fn window_len(&self, _width: u32, _height: u32, sample_rate: f32) -> usize {
        (self.period * f64::from(sample_rate)).ceil().max(1.0) as usize
    }

    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        phosphor::frame_size(width, height)
    }

    fn draw(&mut self, samples: Samples<'_>, elapsed: f64, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return;
        }
        self.pending += elapsed.max(0.0);
        let due = ((self.pending + 1e-9) / self.period).floor();
        if due < 1.0 {
            return;
        }
        self.pending = if due > MAX_PERIODS_PER_DRAW {
            0.0
        } else {
            (self.pending - due * self.period).max(0.0)
        };

        let rate = f64::from(samples.sample_rate.max(1.0));
        let (left, right) = newest(samples, (self.period * rate).ceil().max(1.0) as usize);

        self.fit(width, height);
        self.trace(left, right, frame);
    }

    fn set_period(&mut self, period: f64) {
        if period > 0.0 {
            self.period = period;
            self.pending = 0.0;
        }
    }

    fn reset(&mut self) {
        self.pending = 0.0;
        self.shown = Shown::Unknown;
    }
}

#[cfg(test)]
mod tests;
