#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub(super) fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }
}

/// An opaque RGBA image with a top-left origin that tracks which regions changed.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    dirty: Vec<Rect>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Self {
        let mut frame = Self::default();
        frame.resize(width, height);
        frame
    }

    /// Resizes the frame, clears it to black, and marks it as fully changed.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        // In place, without a temporary image: a window being resized does this every frame.
        self.pixels.resize(width as usize * height as usize * 4, 0);
        self.pixels.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
        self.dirty.clear();
        self.mark(self.bounds());
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bounds(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The RGBA bytes, row by row from the top, for a visual that redraws every pixel; the caller keeps each alpha opaque and marks what it changed.
    pub(crate) fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    pub fn get(&self, x: u32, y: u32) -> [u8; 3] {
        let i = self.offset(x, y);
        match self.pixels.get(i..i + 3) {
            Some(&[r, g, b]) => [r, g, b],
            _ => [0; 3],
        }
    }

    pub fn set(&mut self, x: u32, y: u32, rgb: [u8; 3]) {
        let [r, g, b] = rgb;
        let i = self.offset(x, y);
        if let Some(pixel) = self.pixels.get_mut(i..i + 4) {
            pixel.copy_from_slice(&[r, g, b, 255]);
        }
    }

    /// Fills `rect`, clipped to the frame, with an opaque RGB color; the caller marks it.
    pub fn fill(&mut self, rect: Rect, rgb: [u8; 3]) {
        let x_end = (rect.x + rect.width).min(self.width);
        let y_end = (rect.y + rect.height).min(self.height);
        if rect.x >= x_end || rect.y >= y_end {
            return;
        }
        let [r, g, b] = rgb;
        let pixel = [r, g, b, 255];
        for y in rect.y..y_end {
            let start = self.offset(rect.x, y);
            let end = start + (x_end - rect.x) as usize * 4;
            if let Some(row) = self.pixels.get_mut(start..end) {
                for chunk in row.as_chunks_mut::<4>().0 {
                    *chunk = pixel;
                }
            }
        }
    }

    pub fn mark(&mut self, rect: Rect) {
        if rect.width > 0 && rect.height > 0 {
            let full = self.bounds();
            if self.dirty.last() == Some(&full) {
                return;
            }
            if let Some(previous) = self.dirty.last_mut()
                && previous.x == rect.x
                && previous.width == rect.width
                && previous.y + previous.height == rect.y
            {
                previous.height += rect.height;
                return;
            }
            if rect == full {
                self.dirty.clear();
            }
            self.dirty.push(rect);
        }
    }

    pub fn take_dirty(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.dirty)
    }

    pub fn copy_rect(&self, rect: Rect, out: &mut Vec<u8>) {
        Blend::Opaque.copy_rect(self, rect, out);
    }

    /// Copies the rectangle with brightness as opacity.
    pub fn copy_rect_overlay(&self, rect: Rect, out: &mut Vec<u8>) {
        Blend::Overlay.copy_rect(self, rect, out);
    }

    /// Full rows and single rows are already packed for display.
    pub(crate) fn contiguous(&self, rect: Rect) -> Option<&[u8]> {
        if rect.width != self.width && rect.height != 1 {
            return None;
        }
        let start = (rect.y as usize * self.width as usize + rect.x as usize) * 4;
        self.pixels
            .get(start..start + rect.width as usize * rect.height as usize * 4)
    }

    fn offset(&self, x: u32, y: u32) -> usize {
        debug_assert!(x < self.width && y < self.height);
        (y as usize * self.width as usize + x as usize) * 4
    }
}

/// How a layer joins those below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// Covers them, with black where it has nothing.
    Opaque,
    /// Brightness becomes opacity, so that black lets them through; see [`brightness_to_alpha`].
    Overlay,
}

impl Blend {
    /// Copies the rectangle as this layer shows it.
    pub fn copy_rect(self, frame: &Frame, rect: Rect, out: &mut Vec<u8>) {
        out.clear();
        self.append_rect(frame, rect, out);
    }

    /// Appends the pixels directly after any headers and earlier rectangles.
    pub(crate) fn append_rect(self, frame: &Frame, rect: Rect, out: &mut Vec<u8>) {
        debug_assert!(rect.x + rect.width <= frame.width && rect.y + rect.height <= frame.height);
        if self == Self::Opaque
            && let Some(bytes) = frame.contiguous(rect)
        {
            out.extend_from_slice(bytes);
            return;
        }
        let stride = frame.width as usize * 4;
        let len = rect.width as usize * 4;
        let size = len * rect.height as usize;
        let rows = (rect.y..rect.y + rect.height).filter_map(|row| {
            let base = row as usize * stride + rect.x as usize * 4;
            frame.pixels.get(base..base + len)
        });
        match self {
            Self::Opaque => {
                out.reserve(size);
                for bytes in rows {
                    out.extend_from_slice(bytes);
                }
            }
            Self::Overlay => {
                let start = out.len();
                out.resize(start + size, 0);
                let Some(pixels) = out.get_mut(start..) else {
                    return;
                };
                for (bytes, target) in rows.zip(pixels.chunks_exact_mut(len.max(1))) {
                    // Fresh pixels are transparent. Skip runs of black without branching per pixel.
                    let (src, rest) = bytes.as_chunks::<4>().0.as_chunks::<8>();
                    let (dst, tail) = target.as_chunks_mut::<4>().0.as_chunks_mut::<8>();
                    for (from, to) in src.iter().zip(dst) {
                        if *from != [[0, 0, 0, 255]; 8] {
                            *to = from.map(overlay_pixel);
                        }
                    }
                    for (from, to) in rest.iter().zip(tail) {
                        *to = overlay_pixel(*from);
                    }
                }
            }
        }
    }
}

/// `ceil(2^24 / max)` for each brightest channel `max`, and 0 for black, which then comes out transparent without a branch, which the branch predictor of a picture of lit and dark pixels mixed would often get wrong, and turns a division by it into a multiplication: with numerators below `2^16` and divisors below `2^8`, `n * RECIPROCALS[d] >> 24` is exactly `n / d`.
static RECIPROCALS: [u32; 256] = reciprocals();

#[expect(
    clippy::indexing_slicing,
    reason = "in a constant, where `get_mut` is not available, and the index is below the length of the loop"
)]
const fn reciprocals() -> [u32; 256] {
    let mut table = [0; 256];
    let mut max = 1;
    while max < 256 {
        table[max] = (1u32 << 24).div_ceil(max as u32);
        max += 1;
    }
    table
}

/// Makes each RGBA pixel as opaque as its brightest channel, keeping its color once composited, for drawing one picture over another.
///
/// Over a background `bg`, the result is `c + (1 - max(c)) * bg`, close to the `screen` blend's `c + (1 - c) * bg`: black adds nothing and bright parts cover. The output is not `premultiplied`, as canvas image data expects.
pub fn brightness_to_alpha(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        *pixel = overlay_pixel(*pixel);
    }
}

/// Returns `pixel` as [`brightness_to_alpha`] makes it.
#[inline]
fn overlay_pixel([r, g, b, _]: [u8; 4]) -> [u8; 4] {
    let max = r.max(g).max(b);
    // Rounded to the nearest, as `(c * 255 + max / 2) / max`, without a division for each channel, which is what costs most in a picture of hundreds of thousands of pixels.
    // The product stays below `255.5 * 2^24`, so 32 bits hold it.
    let reciprocal = RECIPROCALS.get(usize::from(max)).copied().unwrap_or(0);
    let half = u32::from(max / 2);
    let scale = |c: u8| (((u32::from(c) * 255 + half) * reciprocal) >> 24) as u8;
    [scale(r), scale(g), scale(b), max]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_becomes_opacity_and_keeps_the_composited_color() {
        let original = [0, 0, 0, 255, 255, 255, 255, 255, 40, 160, 80, 255];
        let mut pixels = original;
        brightness_to_alpha(&mut pixels);
        assert_eq!(pixels[..8], [0, 0, 0, 0, 255, 255, 255, 255]);
        let (rgb, alpha) = (&pixels[8..11], pixels[11]);
        assert_eq!(alpha, 160);
        // Over black, the composited color is the original one, within rounding.
        for (c, original) in rgb.iter().zip([40u8, 160, 80]) {
            let shown = (f64::from(*c) * f64::from(alpha) / 255.0).round() as u8;
            assert!(shown.abs_diff(original) <= 1, "{shown} vs {original}");
        }
    }

    #[test]
    fn the_reciprocal_gives_the_rounded_quotient_of_every_division() {
        for max in 1..=255u16 {
            for c in 0..=max {
                let [scaled, ..] = overlay_pixel([c as u8, 0, max as u8, 255]);
                let expected = (c * 255 + max / 2) / max;
                assert_eq!(u16::from(scaled), expected, "{c} of {max}");
            }
        }
    }

    #[test]
    fn copy_rect_overlay_is_a_copy_made_translucent() {
        let mut frame = Frame::new(3, 2);
        frame.set(1, 0, [40, 160, 80]);
        frame.set(2, 1, [255, 255, 255]);
        let rect = Rect {
            x: 1,
            y: 0,
            width: 2,
            height: 2,
        };
        let (mut copy, mut overlay) = (Vec::new(), Vec::new());
        frame.copy_rect(rect, &mut copy);
        brightness_to_alpha(&mut copy);
        frame.copy_rect_overlay(rect, &mut overlay);
        assert_eq!(overlay, copy);
        assert_eq!(overlay.len(), 16);

        let mut packet = vec![1, 2, 3];
        for rect in [
            rect,
            frame.bounds(),
            Rect {
                x: 0,
                y: 1,
                width: 3,
                height: 1,
            },
        ] {
            let start = packet.len();
            Blend::Opaque.append_rect(&frame, rect, &mut packet);
            frame.copy_rect(rect, &mut copy);
            assert_eq!(&packet[start..], copy);
            let start = packet.len();
            Blend::Overlay.append_rect(&frame, rect, &mut packet);
            brightness_to_alpha(&mut copy);
            assert_eq!(&packet[start..], copy);
        }
        assert_eq!(&packet[..3], [1, 2, 3]);
    }

    #[test]
    fn overlay_skips_black_blocks_and_keeps_both_partial_and_lit_blocks() {
        let mut frame = Frame::new(27, 2);
        frame.set(16, 0, [1, 2, 3]);
        frame.set(25, 1, [255, 0, 128]);
        let mut expected = frame.pixels().to_vec();
        brightness_to_alpha(&mut expected);
        let mut bytes = vec![255; expected.len()];
        Blend::Overlay.copy_rect(&frame, frame.bounds(), &mut bytes);
        assert_eq!(bytes, expected);
    }

    #[test]
    fn copy_rect_reads_rows_of_the_rect() {
        let mut frame = Frame::new(3, 2);
        frame.set(1, 0, [1, 2, 3]);
        frame.set(1, 1, [4, 5, 6]);
        let mut out = Vec::new();
        frame.copy_rect(
            Rect {
                x: 1,
                y: 0,
                width: 1,
                height: 2,
            },
            &mut out,
        );
        assert_eq!(out, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn fill_clips_to_the_frame() {
        let mut frame = Frame::new(3, 2);
        frame.fill(
            Rect {
                x: 2,
                y: 1,
                width: 5,
                height: 5,
            },
            [9, 8, 7],
        );
        assert_eq!(frame.get(2, 1), [9, 8, 7]);
        assert_eq!(frame.get(1, 1), [0, 0, 0]);
        assert_eq!(frame.get(2, 0), [0, 0, 0]);
    }
}
