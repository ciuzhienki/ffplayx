//! Video frames and visual layers packed with their binary headers into the payloads that the canvases of the desktop web view draw.

use ffmpeg_next as ffmpeg;

use super::shape::{Colors, turn_pixels, turned};
use crate::viz::{BarSlice, Blend, Frame, Rect};

/// The web view can stop drawing until the window shows or the player wakes it.
pub const FRAME_KIND_IDLE: u8 = 0;
/// Payload kind byte for a scaled RGBA video frame (2D canvas fallback).
pub const FRAME_KIND_VIDEO: u8 = 1;
/// Payload kind byte for one or more dirty visual layer regions.
pub const FRAME_KIND_VISUALS: u8 = 2;
/// Payload kind byte for a planar YUV420P video frame rendered on the GPU via `WebGL`.
pub const FRAME_KIND_VIDEO_YUV: u8 = 3;
pub const LAYER_MODE_RECTS: u8 = 0;
pub const LAYER_MODE_BARS_OPAQUE: u8 = 1;
pub const LAYER_MODE_BARS_OVERLAY: u8 = 2;

/// How many bytes come before the pixels of a picture: its kind, its width and height, and what the numbers of its planes mean.
pub(super) const VIDEO_HEADER: usize = 10;

fn video_header(kind: u8, (width, height): (u32, u32), flags: u8, bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(VIDEO_HEADER + bytes);
    out.push(kind);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(flags);
    out
}

/// Packs the planes of `frame`, `size` large, with what their numbers mean; the page turns them clockwise by `turns` quarters as it draws them.
pub(super) fn pack_yuv420p_payload(
    frame: &ffmpeg::frame::Video,
    size: (u32, u32),
    colors: Colors,
    turns: u8,
) -> Vec<u8> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let (cw, ch) = (w / 2, h / 2);
    let flags = u8::from(colors.bt709) | (u8::from(colors.full) << 1) | (turns << 2);
    let mut out = video_header(FRAME_KIND_VIDEO_YUV, size, flags, w * h + 2 * cw * ch);
    copy_plane(&mut out, frame.data(0), frame.stride(0), w, h);
    copy_plane(&mut out, frame.data(1), frame.stride(1), cw, ch);
    copy_plane(&mut out, frame.data(2), frame.stride(2), cw, ch);
    out
}

/// Packs the pixels of `frame`, `size` large, turned clockwise by `turns` quarters.
pub(super) fn pack_rgba_payload(
    frame: &ffmpeg::frame::Video,
    size: (u32, u32),
    turns: u8,
) -> Vec<u8> {
    let bytes = 4 * size.0 as usize * size.1 as usize;
    let mut out = video_header(FRAME_KIND_VIDEO, turned(size, turns), 0, bytes);
    append_pixels(&mut out, frame, size, turns);
    out
}

/// Adds the pixels of `frame`, `size` large with 4 bytes each, to `out`: without the padding of their rows, and turned clockwise by `turns` quarters.
pub(super) fn append_pixels(
    out: &mut Vec<u8>,
    frame: &ffmpeg::frame::Video,
    size: (u32, u32),
    turns: u8,
) {
    let (row_bytes, rows) = (size.0 as usize * 4, size.1 as usize);
    let mut packed = Vec::new();
    let dst = if turns == 0 {
        &mut *out
    } else {
        packed.reserve(row_bytes * rows);
        &mut packed
    };
    copy_plane(dst, frame.data(0), frame.stride(0), row_bytes, rows);
    if turns != 0 {
        out.extend_from_slice(&turn_pixels(&packed, size, turns));
    }
}

fn copy_plane(dst: &mut Vec<u8>, data: &[u8], stride: usize, row_bytes: usize, rows: usize) {
    if stride == row_bytes
        && let Some(plane) = data.get(..row_bytes * rows)
    {
        dst.extend_from_slice(plane);
        return;
    }
    for y in 0..rows {
        let start = y * stride;
        if let Some(row) = data.get(start..start + row_bytes) {
            dst.extend_from_slice(row);
        }
    }
}

fn layer_header(
    payload: &mut Vec<u8>,
    order: u8,
    mode: u8,
    (width, height): (u32, u32),
    clear: bool,
    count: u16,
) {
    payload.push(order);
    payload.push(mode);
    payload.extend_from_slice(&width.to_le_bytes());
    payload.extend_from_slice(&height.to_le_bytes());
    payload.push(u8::from(clear));
    payload.extend_from_slice(&count.to_le_bytes());
}

pub(crate) fn pack_bars_layer(
    payload: &mut Vec<u8>,
    order: u8,
    size: (u32, u32),
    clear: bool,
    blend: Blend,
    bars: &[BarSlice],
) {
    let mode = match blend {
        Blend::Overlay => LAYER_MODE_BARS_OVERLAY,
        Blend::Opaque => LAYER_MODE_BARS_OPAQUE,
    };
    let count = u16::try_from(bars.len()).unwrap_or(u16::MAX);
    payload.reserve(13 + 13 * usize::from(count));
    layer_header(payload, order, mode, size, clear, count);
    for bar in bars.iter().take(usize::from(count)) {
        payload.extend_from_slice(&bar.x.to_le_bytes());
        payload.extend_from_slice(&bar.width.to_le_bytes());
        payload.extend_from_slice(&bar.left_height.to_le_bytes());
        payload.extend_from_slice(&bar.right_height.to_le_bytes());
        payload.extend_from_slice(&bar.cap_row.to_le_bytes());
        payload.extend_from_slice(&bar.cap_rgb);
    }
}

pub(crate) fn pack_rects_layer(
    payload: &mut Vec<u8>,
    order: u8,
    clear: bool,
    blend: Blend,
    frame: &Frame,
    dirty: &[Rect],
) {
    let count = u16::try_from(dirty.len()).unwrap_or(u16::MAX);
    let rects = dirty.iter().take(usize::from(count));
    let bytes = rects
        .clone()
        .map(|r| 16 + 4 * r.width as usize * r.height as usize)
        .sum::<usize>();
    payload.reserve(13 + bytes);
    layer_header(
        payload,
        order,
        LAYER_MODE_RECTS,
        (frame.width(), frame.height()),
        clear,
        count,
    );
    for &rect in rects {
        payload.extend_from_slice(&rect.x.to_le_bytes());
        payload.extend_from_slice(&rect.y.to_le_bytes());
        payload.extend_from_slice(&rect.width.to_le_bytes());
        payload.extend_from_slice(&rect.height.to_le_bytes());
        blend.append_rect(frame, rect, payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ffmpeg::format::Pixel;
    use ffmpeg::frame::Video;

    /// Fills each row of each plane with its plane and row number, so that padding shows up.
    fn numbered(format: Pixel, width: u32, height: u32) -> Video {
        let mut frame = Video::new(format, width, height);
        for plane in 0..frame.planes() {
            let stride = frame.stride(plane);
            for (y, row) in frame.data_mut(plane).chunks_mut(stride).enumerate() {
                row.fill((plane * 16 + y) as u8);
            }
        }
        frame
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn yuv_payload_packs_the_planes_without_their_padding() {
        let frame = numbered(Pixel::YUV420P, 6, 4);
        assert!(frame.stride(0) > 6, "the test needs padded rows");
        let mut colors = Colors::of(&frame);
        let out = pack_yuv420p_payload(&frame, (6, 4), colors, 0);
        assert_eq!(out[0], FRAME_KIND_VIDEO_YUV);
        assert_eq!((u32_at(&out, 1), u32_at(&out, 5)), (6, 4));
        assert_eq!(out[9], 0, "small, unspecified, limited range: BT.601");
        let (luma, chroma) = out[VIDEO_HEADER..].split_at(24);
        assert_eq!(luma, [[0; 6], [1; 6], [2; 6], [3; 6]].concat());
        assert_eq!(chroma, [16, 16, 16, 17, 17, 17, 32, 32, 32, 33, 33, 33]);

        (colors.bt709, colors.full) = (true, true);
        let turned = pack_yuv420p_payload(&frame, (6, 4), colors, 3);
        assert_eq!(turned[9], 0b1111, "the page turns it");
        assert_eq!(turned[VIDEO_HEADER..], out[VIDEO_HEADER..]);
    }

    #[test]
    fn rgba_payload_packs_rows_of_four_bytes_a_pixel() {
        let frame = numbered(Pixel::RGBA, 3, 2);
        let out = pack_rgba_payload(&frame, (3, 2), 0);
        assert_eq!(out[0], FRAME_KIND_VIDEO);
        assert_eq!((u32_at(&out, 1), u32_at(&out, 5)), (3, 2));
        assert_eq!(&out[VIDEO_HEADER..], [[0; 12], [1; 12]].concat());

        // Turned clockwise, the lower row comes first.
        let out = pack_rgba_payload(&frame, (3, 2), 1);
        assert_eq!((u32_at(&out, 1), u32_at(&out, 5)), (2, 3));
        assert_eq!(&out[VIDEO_HEADER..], [[1; 4], [0; 4]].concat().repeat(3));
    }

    #[test]
    fn bars_layer_packs_a_header_and_each_bar() {
        let bar = BarSlice {
            x: 1,
            width: 2,
            left_height: 3,
            right_height: 4,
            cap_row: 5,
            cap_rgb: [6, 7, 8],
        };
        let mut out = Vec::new();
        pack_bars_layer(&mut out, 9, (320, 200), true, Blend::Overlay, &[bar, bar]);
        assert_eq!(&out[..2], [9, LAYER_MODE_BARS_OVERLAY]);
        assert_eq!((u32_at(&out, 2), u32_at(&out, 6)), (320, 200));
        assert_eq!(&out[10..13], [1, 2, 0]);
        assert_eq!(out.len(), 13 + 2 * 13);
        assert_eq!(&out[13..26], [1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 7, 8]);

        out.clear();
        pack_bars_layer(&mut out, 0, (1, 1), false, Blend::Opaque, &[]);
        assert_eq!(&out[..2], [0, LAYER_MODE_BARS_OPAQUE]);
        assert_eq!(&out[10..], [0, 0, 0]);
    }

    #[test]
    fn rects_layer_packs_dirty_pixels_with_brightness_as_alpha_when_overlaid() {
        let mut frame = Frame::new(4, 2);
        frame.set(1, 0, [0, 100, 200]);
        let rect = Rect {
            x: 1,
            y: 0,
            width: 2,
            height: 1,
        };
        let mut out = Vec::new();
        pack_rects_layer(&mut out, 3, false, Blend::Opaque, &frame, &[rect]);
        assert_eq!(&out[..2], [3, LAYER_MODE_RECTS]);
        assert_eq!(&out[10..13], [0, 1, 0]);
        assert_eq!((u32_at(&out, 13), u32_at(&out, 21)), (1, 2));
        assert_eq!(&out[29..], [0, 100, 200, 255, 0, 0, 0, 255]);

        out.clear();
        pack_rects_layer(&mut out, 3, true, Blend::Overlay, &frame, &[rect]);
        assert_eq!(out[10], 1);
        assert_eq!(&out[29..], [0, 128, 255, 200, 0, 0, 0, 0]);
    }
}
