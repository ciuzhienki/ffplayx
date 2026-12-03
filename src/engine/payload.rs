//! Video frames packed with their binary header into the payloads that the canvases of the
//! desktop web view draw.

use ffmpeg_next as ffmpeg;

use super::visuals::{FRAME_KIND_VIDEO, FRAME_KIND_VIDEO_YUV};

/// Packs a planar YUV420P video frame with its binary header for `WebGL` upload.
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

/// Packs an RGBA video frame with its binary header for the 2D canvas fallback.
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

    #[test]
    fn fit_size_scales_down_and_never_upscales() {
        assert_eq!(fit_size(640, 480, 1280, 720), (640, 480));
        assert_eq!(fit_size(3840, 2160, 1280, 720), (1280, 720));
        assert_eq!(fit_size(1920, 1080, 800, 800), (800, 450));
    }
}
