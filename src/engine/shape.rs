//! Finding the picture of a source, and how its pixels become the picture that is seen: their ratio, the turn that a phone notes for a video taken upright, and what their colors mean.

use ffmpeg::codec::packet::side_data::Type as SideData;
use ffmpeg::ffi;
use ffmpeg::format::Pixel;
use ffmpeg::format::context::Input;
use ffmpeg::format::stream::{Disposition, Stream};
use ffmpeg::media::Type;
use ffmpeg::{color, frame};
use ffmpeg_next as ffmpeg;

/// Returns the first video stream that is no cover art, such as the MJPEG cover of an MP3 file.
pub(super) fn picture_stream(input: &Input) -> Option<Stream<'_>> {
    input.streams().find(|s| {
        s.parameters().medium() == Type::Video
            && !s.disposition().contains(Disposition::ATTACHED_PIC)
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape {
    /// How wide a pixel is against its height, 1 for square ones.
    pixel: f64,
    /// Quarter turns clockwise, 0 to 3.
    pub(super) turns: u8,
}

impl Shape {
    #[cfg(test)]
    pub(super) const SQUARE: Self = Self {
        pixel: 1.0,
        turns: 0,
    };

    pub(super) fn of(stream: &Stream) -> Self {
        // SAFETY: the stream and its codec parameters live as long as the input that `stream` borrows.
        let ratios = unsafe {
            let stream = &*stream.as_ptr();
            [
                stream.sample_aspect_ratio,
                (*stream.codecpar).sample_aspect_ratio,
            ]
        };
        let pixel = ratios
            .iter()
            .find(|r| r.num > 0 && r.den > 0)
            .map_or(1.0, |r| f64::from(r.num) / f64::from(r.den));
        let turns = stream
            .side_data()
            .find(|data| data.kind() == SideData::DisplayMatrix)
            .map_or(0, |data| quarter_turns(data.data()));
        Self { pixel, turns }
    }

    /// Returns the size at which a frame of `width` by `height` pixels is seen.
    pub(super) fn seen(self, width: u32, height: u32) -> (u32, u32) {
        let width = (f64::from(width) * self.pixel).round().max(1.0) as u32;
        turned((width, height), self.turns)
    }

    /// Returns the size to scale such a frame to, before its turn, so that it is seen whole within `bounds`, and no larger than it is.
    pub(super) fn scaled(self, width: u32, height: u32, bounds: (u32, u32)) -> (u32, u32) {
        turned(fit_size(self.seen(width, height), bounds), self.turns)
    }
}

/// Returns the size of a picture of `width` by `height` after so many quarter turns.
pub(super) fn turned((width, height): (u32, u32), turns: u8) -> (u32, u32) {
    if turns % 2 == 1 {
        (height, width)
    } else {
        (width, height)
    }
}

/// Scales `size` down to fit inside `bounds`, and never up, keeping its ratio.
fn fit_size(size: (u32, u32), bounds: (u32, u32)) -> (u32, u32) {
    if size.0 == 0 || size.1 == 0 || bounds.0 == 0 || bounds.1 == 0 {
        return (size.0.max(1), size.1.max(1));
    }
    if size.0 <= bounds.0 && size.1 <= bounds.1 {
        return size;
    }
    let across = f64::from(bounds.0) / f64::from(size.0);
    let scale = across.min(f64::from(bounds.1) / f64::from(size.1));
    let scaled = |side: u32| (f64::from(side) * scale).round().max(2.0) as u32;
    (scaled(size.0), scaled(size.1))
}

/// Reads the turn of a display matrix, which holds nine 32-bit numbers, as `av_display_rotation_get` does. A turn by anything but quarters, or a mirror, is left alone.
fn quarter_turns(matrix: &[u8]) -> u8 {
    let numbers = matrix.as_chunks::<4>().0;
    let at = |i: usize| {
        let bytes = numbers.get(i).copied().unwrap_or_default();
        f64::from(i32::from_ne_bytes(bytes))
    };
    let (across, down) = (at(0).hypot(at(3)), at(1).hypot(at(4)));
    if across == 0.0 || down == 0.0 {
        return 0;
    }
    let turns = (at(1) / down).atan2(at(0) / across) / std::f64::consts::FRAC_PI_2;
    if (turns - turns.round()).abs() > 0.02 {
        return 0;
    }
    turns.round().rem_euclid(4.0) as u8
}

/// Turns a packed picture of 4 bytes a pixel by quarters, clockwise.
pub(super) fn turn_pixels(pixels: &[u8], (width, height): (u32, u32), turns: u8) -> Vec<u8> {
    let (width, height) = (width as usize, height as usize);
    let pixels = pixels.as_chunks::<4>().0;
    let mut out = Vec::with_capacity(pixels.len() * 4);
    let mut push = |x: usize, y: usize| {
        out.extend_from_slice(&pixels.get(y * width + x).copied().unwrap_or_default());
    };
    match turns {
        1 => (0..width).for_each(|x| (0..height).rev().for_each(|y| push(x, y))),
        2 => (0..height)
            .rev()
            .for_each(|y| (0..width).rev().for_each(|x| push(x, y))),
        3 => (0..width)
            .rev()
            .for_each(|x| (0..height).for_each(|y| push(x, y))),
        _ => (0..height).for_each(|y| (0..width).for_each(|x| push(x, y))),
    }
    out
}

/// What the numbers of a frame mean as colors. A scaled frame does not carry it on, so it is read from the decoded one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Colors {
    /// The matrix of BT.709, or else that of BT.601.
    pub(super) bt709: bool,
    /// Brightness from 0 to 255, or else from 16 to 235.
    pub(super) full: bool,
    pub(super) rgb: bool,
}

impl Colors {
    pub(super) fn of(frame: &frame::Video) -> Self {
        let rgb = is_rgb(frame.format());
        let bt709 = match frame.color_space() {
            // The matrix of BT.2020 is closer to that of BT.709.
            color::Space::BT709 | color::Space::BT2020NCL | color::Space::BT2020CL => true,
            // As players do, by the height of the source.
            color::Space::Unspecified => frame.height() >= 720,
            _ => false,
        };
        Self {
            bt709: bt709 && !rgb,
            full: !rgb && (frame.color_range() == color::Range::JPEG || is_full(frame.format())),
            rgb,
        }
    }
}

/// Whether `format` says itself that its brightness goes from 0 to 255.
fn is_full(format: Pixel) -> bool {
    matches!(
        format,
        Pixel::YUVJ420P | Pixel::YUVJ422P | Pixel::YUVJ444P | Pixel::YUVJ440P | Pixel::YUVJ411P
    )
}

pub(super) fn is_rgb(format: Pixel) -> bool {
    // SAFETY: FFmpeg keeps the descriptors of its formats in static memory.
    format
        .descriptor()
        .is_some_and(|d| unsafe { (*d.as_ptr()).flags & ffi::AV_PIX_FMT_FLAG_RGB as u64 != 0 })
}

/// Returns the format to convert a frame of `format` to for the page, in planes of brightness and color, without a change of its range.
pub(super) fn planar(format: Pixel) -> Pixel {
    if is_full(format) {
        Pixel::YUVJ420P
    } else {
        Pixel::YUV420P
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The display matrix that FFmpeg writes for a turn by `degrees` clockwise.
    fn matrix(degrees: f64) -> Vec<u8> {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let one = f64::from(1 << 16);
        [
            cos * one,
            sin * one,
            0.0,
            -sin * one,
            cos * one,
            0.0,
            0.0,
            0.0,
            f64::from(1 << 30),
        ]
        .iter()
        .flat_map(|n| (*n as i32).to_ne_bytes())
        .collect()
    }

    #[test]
    fn a_display_matrix_gives_quarter_turns_clockwise() {
        for (degrees, turns) in [(0.0, 0), (90.0, 1), (180.0, 2), (-90.0, 3), (270.0, 3)] {
            assert_eq!(quarter_turns(&matrix(degrees)), turns, "{degrees}");
        }
        assert_eq!(quarter_turns(&matrix(30.0)), 0);
        assert_eq!(quarter_turns(&[]), 0);
    }

    #[test]
    fn pixels_that_are_not_square_and_turns_change_the_size() {
        let shape = |pixel, turns| Shape { pixel, turns };
        assert_eq!(shape(1.0, 0).seen(1920, 1080), (1920, 1080));
        // A PAL DVD of 16:9.
        assert_eq!(shape(64.0 / 45.0, 0).seen(720, 576), (1024, 576));
        assert_eq!(shape(1.0, 1).seen(1920, 1080), (1080, 1920));

        let phone = shape(1.0, 3);
        // Seen 1080 by 1920, it fits as 360 by 640, which is scaled as 640 by 360 before the turn.
        assert_eq!(phone.scaled(1920, 1080, (1280, 640)), (640, 360));
        assert_eq!(shape(2.0, 0).scaled(100, 100, (400, 400)), (200, 100));
    }

    #[test]
    fn a_picture_fits_its_bounds_without_growing() {
        assert_eq!(fit_size((640, 480), (1280, 720)), (640, 480));
        assert_eq!(fit_size((3840, 2160), (1280, 720)), (1280, 720));
        assert_eq!(fit_size((1920, 1080), (800, 800)), (800, 450));
        assert_eq!(fit_size((0, 0), (800, 800)), (1, 1));
    }

    #[test]
    fn turned_pixels_move_their_corners() {
        // 3 by 2 pixels, numbered row by row.
        let pixels: Vec<u8> = (0..6u8).flat_map(|n| [n; 4]).collect();
        let numbers = |turns| -> Vec<u8> {
            turn_pixels(&pixels, (3, 2), turns)
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[0])
                .collect()
        };
        assert_eq!(numbers(0), [0, 1, 2, 3, 4, 5]);
        assert_eq!(numbers(1), [3, 0, 4, 1, 5, 2]);
        assert_eq!(numbers(2), [5, 4, 3, 2, 1, 0]);
        assert_eq!(numbers(3), [2, 5, 1, 4, 0, 3]);
    }

    #[test]
    fn colors_come_from_the_source_and_its_height() {
        let colors = |format, height, space, range| {
            let mut frame = frame::Video::new(format, 64, height);
            frame.set_color_space(space);
            frame.set_color_range(range);
            let colors = Colors::of(&frame);
            (colors.bt709, colors.full, colors.rgb)
        };
        let unknown = color::Space::Unspecified;
        let (limited, full) = (color::Range::MPEG, color::Range::JPEG);
        let yuv = Pixel::YUV420P;
        assert_eq!(colors(yuv, 576, unknown, limited), (false, false, false));
        assert_eq!(colors(yuv, 720, unknown, limited), (true, false, false));
        assert_eq!(
            colors(yuv, 480, color::Space::BT709, full),
            (true, true, false)
        );
        assert_eq!(
            colors(yuv, 1080, color::Space::BT470BG, limited),
            (false, false, false)
        );
        assert_eq!(
            colors(yuv, 2160, color::Space::BT2020NCL, limited),
            (true, false, false)
        );
        let phone = Pixel::YUVJ420P;
        assert_eq!(colors(phone, 1080, unknown, limited), (true, true, false));
        assert_eq!(
            colors(Pixel::BGRA, 1080, unknown, full),
            (false, false, true)
        );
        assert_eq!(planar(Pixel::YUVJ444P), Pixel::YUVJ420P);
        assert_eq!(planar(Pixel::YUV422P10LE), Pixel::YUV420P);
    }
}
