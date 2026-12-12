//! Video frames and visual layers packed with their binary headers into the payloads that the canvases of the desktop web view draw.

use ffmpeg_next as ffmpeg;

use crate::viz::{BarSlice, Blend, Frame, Rect};

/// Payload kind byte signaling that playback is paused or stopped so the webview can park its loop.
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

pub(crate) fn pack_yuv420p_payload(
    seq: u64,
    frame: &ffmpeg::frame::Video,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let cw = w / 2;
    let ch = h / 2;
    let bt709 = match frame.color_space() {
        ffmpeg::color::Space::BT709 => true,
        ffmpeg::color::Space::Unspecified => height >= 720,
        _ => false,
    };
    let full_range = frame.color_range() == ffmpeg::color::Range::JPEG;
    let flags = u8::from(bt709) | (u8::from(full_range) << 1);
    let mut out = Vec::with_capacity(18 + w * h + 2 * cw * ch);
    out.push(FRAME_KIND_VIDEO_YUV);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(flags);
    copy_plane(&mut out, frame.data(0), frame.stride(0), w, h);
    copy_plane(&mut out, frame.data(1), frame.stride(1), cw, ch);
    copy_plane(&mut out, frame.data(2), frame.stride(2), cw, ch);
    out
}

pub(crate) fn pack_rgba_payload(
    seq: u64,
    frame: &ffmpeg::frame::Video,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let rows = height as usize;
    let mut out = Vec::with_capacity(17 + row_bytes * rows);
    out.push(FRAME_KIND_VIDEO);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    copy_plane(&mut out, frame.data(0), frame.stride(0), row_bytes, rows);
    out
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

pub(crate) fn pack_bars_layer(
    payload: &mut Vec<u8>,
    order: u8,
    width: u32,
    height: u32,
    clear: bool,
    overlay: bool,
    bars: &[BarSlice],
) {
    let mode = if overlay {
        LAYER_MODE_BARS_OVERLAY
    } else {
        LAYER_MODE_BARS_OPAQUE
    };
    let count = u16::try_from(bars.len()).unwrap_or(u16::MAX);
    payload.push(order);
    payload.push(mode);
    payload.extend_from_slice(&width.to_le_bytes());
    payload.extend_from_slice(&height.to_le_bytes());
    payload.push(u8::from(clear));
    payload.extend_from_slice(&count.to_le_bytes());
    for bar in bars.iter().take(usize::from(count)) {
        payload.extend_from_slice(&bar.x.to_le_bytes());
        payload.extend_from_slice(&bar.width.to_le_bytes());
        payload.extend_from_slice(&bar.left_height.to_le_bytes());
        payload.extend_from_slice(&bar.right_height.to_le_bytes());
        payload.extend_from_slice(&bar.cap_row.to_le_bytes());
        payload.extend_from_slice(&bar.cap_rgb);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn pack_rects_layer(
    payload: &mut Vec<u8>,
    order: u8,
    width: u32,
    height: u32,
    clear: bool,
    blend: Blend,
    frame: &Frame,
    dirty: &[Rect],
    scratch: &mut Vec<u8>,
) {
    payload.push(order);
    payload.push(LAYER_MODE_RECTS);
    payload.extend_from_slice(&width.to_le_bytes());
    payload.extend_from_slice(&height.to_le_bytes());
    payload.push(u8::from(clear));
    let count = u16::try_from(dirty.len()).unwrap_or(u16::MAX);
    payload.extend_from_slice(&count.to_le_bytes());
    for &rect in dirty.iter().take(usize::from(count)) {
        blend.copy_rect(frame, rect, scratch);
        payload.extend_from_slice(&rect.x.to_le_bytes());
        payload.extend_from_slice(&rect.y.to_le_bytes());
        payload.extend_from_slice(&rect.width.to_le_bytes());
        payload.extend_from_slice(&rect.height.to_le_bytes());
        payload.extend_from_slice(scratch);
    }
}

/// Scales `(src_w, src_h)` to fit inside `(max_w, max_h)` without enlarging, keeping aspect ratio.
pub(crate) fn fit_size(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (src_w.max(1), src_h.max(1));
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let scale = (f64::from(max_w) / f64::from(src_w)).min(f64::from(max_h) / f64::from(src_h));
    let w = (f64::from(src_w) * scale).round().max(2.0) as u32;
    let h = (f64::from(src_h) * scale).round().max(2.0) as u32;
    (w, h)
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
    fn fit_size_scales_down_and_never_upscales() {
        assert_eq!(fit_size(640, 480, 1280, 720), (640, 480));
        assert_eq!(fit_size(3840, 2160, 1280, 720), (1280, 720));
        assert_eq!(fit_size(1920, 1080, 800, 800), (800, 450));
        assert_eq!(fit_size(0, 0, 800, 800), (1, 1));
    }

    #[test]
    fn yuv_payload_packs_the_planes_without_their_padding() {
        let mut frame = numbered(Pixel::YUV420P, 6, 4);
        assert!(frame.stride(0) > 6, "the test needs padded rows");
        let out = pack_yuv420p_payload(7, &frame, 6, 4);
        assert_eq!(out[0], FRAME_KIND_VIDEO_YUV);
        assert_eq!(u64::from_le_bytes(out[1..9].try_into().unwrap()), 7);
        assert_eq!((u32_at(&out, 9), u32_at(&out, 13)), (6, 4));
        assert_eq!(out[17], 0, "small, unspecified, limited range: BT.601");
        let luma = &out[18..18 + 24];
        assert_eq!(luma, [[0; 6], [1; 6], [2; 6], [3; 6]].concat());
        let chroma = &out[42..];
        assert_eq!(chroma, [16, 16, 16, 17, 17, 17, 32, 32, 32, 33, 33, 33]);

        frame.set_color_space(ffmpeg::color::Space::BT709);
        frame.set_color_range(ffmpeg::color::Range::JPEG);
        assert_eq!(pack_yuv420p_payload(7, &frame, 6, 4)[17], 0b11);
    }

    #[test]
    fn rgba_payload_packs_rows_of_four_bytes_a_pixel() {
        let frame = numbered(Pixel::RGBA, 3, 2);
        let out = pack_rgba_payload(1, &frame, 3, 2);
        assert_eq!(out[0], FRAME_KIND_VIDEO);
        assert_eq!((u32_at(&out, 9), u32_at(&out, 13)), (3, 2));
        assert_eq!(&out[17..], [[0; 12], [1; 12]].concat());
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
        pack_bars_layer(&mut out, 9, 320, 200, true, true, &[bar, bar]);
        assert_eq!(&out[..2], [9, LAYER_MODE_BARS_OVERLAY]);
        assert_eq!((u32_at(&out, 2), u32_at(&out, 6)), (320, 200));
        assert_eq!(&out[10..13], [1, 2, 0]);
        assert_eq!(out.len(), 13 + 2 * 13);
        assert_eq!(&out[13..26], [1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 7, 8]);

        out.clear();
        pack_bars_layer(&mut out, 0, 1, 1, false, false, &[]);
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
        let (mut out, mut scratch) = (Vec::new(), Vec::new());
        pack_rects_layer(
            &mut out,
            3,
            4,
            2,
            false,
            Blend::Opaque,
            &frame,
            &[rect],
            &mut scratch,
        );
        assert_eq!(&out[..2], [3, LAYER_MODE_RECTS]);
        assert_eq!(&out[10..13], [0, 1, 0]);
        assert_eq!((u32_at(&out, 13), u32_at(&out, 21)), (1, 2));
        assert_eq!(&out[29..], [0, 100, 200, 255, 0, 0, 0, 255]);

        out.clear();
        pack_rects_layer(
            &mut out,
            3,
            4,
            2,
            true,
            Blend::Overlay,
            &frame,
            &[rect],
            &mut scratch,
        );
        assert_eq!(out[10], 1);
        assert_eq!(&out[29..], [0, 128, 255, 200, 0, 0, 0, 0]);
    }
}
