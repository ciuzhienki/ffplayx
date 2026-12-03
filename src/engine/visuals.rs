//! Visual layers and scaled video frames rendered in Rust and packed into binary payloads
//! for the desktop web view's canvases.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use crate::viz::{BarSlice, CatchUp, Frame, LayerStats, Samples, Visualizer, brightness_to_alpha};

use super::audio::SampleTap;

/// Payload kind byte signaling that playback is paused or stopped so the webview can park its loop.
pub const FRAME_KIND_IDLE: u8 = 0;

/// Payload kind byte for a scaled RGBA video frame (2D canvas fallback).
pub const FRAME_KIND_VIDEO: u8 = 1;

/// Payload kind byte for one or more dirty visual layer regions.
pub const FRAME_KIND_VISUALS: u8 = 2;

/// Payload kind byte for a planar YUV420P video frame rendered on the GPU via `WebGL`.
pub const FRAME_KIND_VIDEO_YUV: u8 = 3;

/// Visual layer encoding: dirty RGBA rectangles.
pub const LAYER_MODE_RECTS: u8 = 0;

/// Visual layer encoding: vector bars rendered opaquely over black.
pub const LAYER_MODE_BARS_OPAQUE: u8 = 1;

/// Visual layer encoding: vector bars rendered with brightness-as-alpha over lower layers.
pub const LAYER_MODE_BARS_OVERLAY: u8 = 2;

/// Latest encoded binary video frame ready to move to the webview without copying.
#[derive(Default)]
struct VideoPicture {
    seq: u64,
    payload: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Blend {
    Opaque,
    Overlay,
}

struct Layer {
    key: String,
    order: usize,
    width: u32,
    height: u32,
    visualizer: Box<dyn Visualizer + Send>,
    frame: Frame,
    scratch: Vec<u8>,
    bars: Vec<BarSlice>,
    uses_bars: bool,
    bars_dirty: bool,
    blend: Option<Blend>,
    needs_clear: bool,
}

impl Layer {
    fn fit(&mut self, width: u32, height: u32) {
        let (width, height) = if width == 0 || height == 0 {
            (0, 0)
        } else {
            (width, height)
        };
        if (width, height) != (self.width, self.height) {
            self.width = width;
            self.height = height;
            if !self.uses_bars && self.frame.width() > 0 {
                self.frame.resize(width, height);
                // The webview clears the canvas on resize/`needs_clear`, so avoid shipping
                // a full black frame over IPC.
                self.frame.take_dirty();
            }
            self.bars.clear();
            self.bars_dirty = false;
            self.visualizer.reset();
            self.needs_clear = true;
        }
    }

    fn restart(&mut self) {
        if !self.uses_bars && self.frame.width() > 0 {
            self.frame.resize(self.width, self.height);
            self.frame.take_dirty();
        }
        self.bars.clear();
        self.bars_dirty = false;
        self.visualizer.reset();
        self.needs_clear = true;
    }
}

struct LayersState {
    layers: Vec<Layer>,
    left: Vec<f32>,
    right: Vec<f32>,
    last_tick: Option<Instant>,
}

/// Parameters sent by the webview when polling for the next animation frame.
#[derive(Clone, Copy, Debug)]
pub struct FrameQuery {
    pub width: u32,
    pub height: u32,
    pub screen_height: u32,
    pub show_video: bool,
    pub prefer_yuv: bool,
    pub last_video_seq: u64,
}

/// Shared visual renderer and video frame store between the decoder and the asset handler.
pub(crate) struct VisualHost {
    video: Mutex<VideoPicture>,
    video_seq: AtomicU64,
    target_w: AtomicU32,
    target_h: AtomicU32,
    screen_h: AtomicU32,
    wants_video: AtomicBool,
    prefer_yuv: AtomicBool,
    layers: Mutex<LayersState>,
}

impl VisualHost {
    pub(crate) fn new() -> Self {
        Self {
            video: Mutex::new(VideoPicture::default()),
            video_seq: AtomicU64::new(0),
            target_w: AtomicU32::new(1280),
            target_h: AtomicU32::new(720),
            screen_h: AtomicU32::new(0),
            wants_video: AtomicBool::new(true),
            prefer_yuv: AtomicBool::new(true),
            layers: Mutex::new(LayersState {
                layers: Vec::new(),
                left: Vec::new(),
                right: Vec::new(),
                last_tick: None,
            }),
        }
    }

    /// Returns the most recent screen height reported by the monitor or webview, in CSS pixels.
    pub(crate) fn screen_height(&self) -> Option<u32> {
        let h = self.screen_h.load(Ordering::Relaxed);
        (h > 0).then_some(h)
    }

    /// Updates the screen height used as the FFplay FFT reference height on every active layer.
    pub(crate) fn set_screen_height(&self, height: u32) {
        if height == 0 {
            return;
        }
        let prev = self.screen_h.swap(height, Ordering::Relaxed);
        if prev != height
            && let Ok(mut state) = self.layers.lock()
        {
            for layer in &mut state.layers {
                layer.visualizer.set_reference_height(Some(height));
            }
        }
    }

    /// Draws the spectrum of every active layer for `rate`.
    pub(crate) fn set_reference_rate(&self, rate: Option<f32>) {
        if let Ok(mut state) = self.layers.lock() {
            for layer in &mut state.layers {
                layer.visualizer.set_reference_rate(rate);
            }
        }
    }

    /// Returns whether the webview currently displays the video picture (not visuals).
    pub(crate) fn wants_video(&self) -> bool {
        self.wants_video.load(Ordering::Relaxed)
    }

    /// Returns whether the webview accepts planar YUV420P frames for GPU rendering.
    pub(crate) fn prefer_yuv(&self) -> bool {
        self.prefer_yuv.load(Ordering::Relaxed)
    }

    /// Returns the target maximum video canvas bounds `(width, height)` in device pixels.
    pub(crate) fn target_video_size(&self) -> (u32, u32) {
        (
            self.target_w.load(Ordering::Relaxed).clamp(64, 3840),
            self.target_h.load(Ordering::Relaxed).clamp(64, 2160),
        )
    }

    /// Allocates the next monotonic video frame sequence id.
    pub(crate) fn next_video_seq(&self) -> u64 {
        self.video_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Stores a ready-to-send binary video payload for the webview to take without copying.
    pub(crate) fn publish_video_payload(&self, seq: u64, payload: Vec<u8>) {
        if let Ok(mut pic) = self.video.lock() {
            pic.seq = seq;
            pic.payload = payload;
        }
    }

    /// Clears the stored video frame (for example, when loading an audio track or stopping).
    pub(crate) fn clear_video(&self) {
        if let Ok(mut pic) = self.video.lock() {
            pic.payload.clear();
        }
    }

    pub(crate) fn set_layer(
        &self,
        key: &str,
        order: usize,
        mut visualizer: Box<dyn Visualizer + Send>,
    ) {
        if let Some(sh) = self.screen_height() {
            visualizer.set_reference_height(Some(sh));
        }
        let Ok(mut state) = self.layers.lock() else {
            return;
        };
        let layer = Layer {
            key: key.to_string(),
            order,
            width: 0,
            height: 0,
            visualizer,
            frame: Frame::default(),
            scratch: Vec::new(),
            bars: Vec::new(),
            uses_bars: false,
            bars_dirty: false,
            blend: None,
            needs_clear: true,
        };
        match state.layers.iter_mut().find(|l| l.key == key) {
            Some(existing) => *existing = layer,
            None => state.layers.push(layer),
        }
        state.layers.sort_by_key(|l| l.order);
    }

    pub(crate) fn remove_layer(&self, key: &str) {
        if let Ok(mut state) = self.layers.lock() {
            state.layers.retain(|l| l.key != key);
        }
    }

    /// Returns each layer, with how many samples at `sample_rate` it reads.
    pub(crate) fn layer_stats(&self, sample_rate: f32) -> Vec<LayerStats> {
        self.layers.lock().map_or_else(
            |_| Vec::new(),
            |state| {
                state
                    .layers
                    .iter()
                    .map(|l| LayerStats {
                        key: l.key.clone(),
                        width: l.width,
                        height: l.height,
                        window: l.visualizer.window_len(l.width, l.height, sample_rate),
                    })
                    .collect()
            },
        )
    }

    pub(crate) fn has_layer(&self, key: &str) -> bool {
        self.layers
            .lock()
            .is_ok_and(|s| s.layers.iter().any(|l| l.key == key))
    }

    pub(crate) fn restart_layers(&self) {
        if let Ok(mut state) = self.layers.lock() {
            for layer in &mut state.layers {
                layer.restart();
            }
            state.last_tick = None;
        }
    }

    /// Produces a binary payload for the next animation frame, or `None` when nothing changed.
    pub(crate) fn next_payload(
        &self,
        query: FrameQuery,
        playing: bool,
        tap: &SampleTap,
    ) -> Option<Vec<u8>> {
        if query.width > 0 && query.height > 0 {
            self.target_w.store(query.width, Ordering::Relaxed);
            self.target_h.store(query.height, Ordering::Relaxed);
        }
        if query.screen_height > 0 {
            self.set_screen_height(query.screen_height);
        }
        self.wants_video.store(query.show_video, Ordering::Relaxed);
        self.prefer_yuv.store(query.prefer_yuv, Ordering::Relaxed);
        if query.show_video {
            return self.video_payload(query.last_video_seq);
        }
        self.visuals_payload(query.width, query.height, playing, tap)
    }

    fn video_payload(&self, last_seq: u64) -> Option<Vec<u8>> {
        let mut pic = self.video.lock().ok()?;
        if pic.seq == 0 || pic.seq == last_seq || pic.payload.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut pic.payload))
    }

    fn visuals_payload(
        &self,
        width: u32,
        height: u32,
        playing: bool,
        tap: &SampleTap,
    ) -> Option<Vec<u8>> {
        let mut state = self.layers.lock().ok()?;
        let elapsed = if playing {
            let now = Instant::now();
            state.last_tick.replace(now).map_or(0.0, |prev| {
                now.saturating_duration_since(prev).as_secs_f64()
            })
        } else {
            state.last_tick = None;
            0.0
        };

        for layer in &mut state.layers {
            layer.fit(width, height);
        }
        if playing && !state.layers.is_empty() && width > 0 && height > 0 {
            let sample_rate = tap.sample_rate();
            let lens: Vec<usize> = state
                .layers
                .iter()
                .map(|l| l.visualizer.window_len(l.width, l.height, sample_rate))
                .collect();
            let longest = lens.iter().copied().max().unwrap_or(0);
            let plan = CatchUp::new(elapsed, sample_rate);
            let mut left = std::mem::take(&mut state.left);
            let mut right = std::mem::take(&mut state.right);
            tap.read(plan.read_len(longest), &mut left, &mut right);

            for (tail_end, sub_elapsed) in plan.steps(left.len()) {
                for (layer, &len) in state.layers.iter_mut().zip(&lens) {
                    let start = tail_end.saturating_sub(len);
                    let (Some(left), Some(right)) =
                        (left.get(start..tail_end), right.get(start..tail_end))
                    else {
                        continue;
                    };
                    let samples = Samples {
                        left,
                        right,
                        sample_rate,
                    };
                    match layer.visualizer.draw_bars(
                        layer.width,
                        layer.height,
                        samples,
                        sub_elapsed,
                        &mut layer.bars,
                    ) {
                        Some(changed) => {
                            layer.uses_bars = true;
                            if changed {
                                layer.bars_dirty = true;
                            }
                        }
                        None => {
                            if (layer.frame.width(), layer.frame.height())
                                != (layer.width, layer.height)
                            {
                                layer.frame.resize(layer.width, layer.height);
                                layer.frame.take_dirty();
                            }
                            layer
                                .visualizer
                                .draw(samples, sub_elapsed, &mut layer.frame);
                        }
                    }
                }
            }
            state.left = left;
            state.right = right;
        }

        let mut payload = Vec::new();
        let mut layer_count = 0u8;
        payload.push(FRAME_KIND_VISUALS);
        payload.push(0); // Placeholder for `layer_count`.
        for (i, layer) in state.layers.iter_mut().enumerate() {
            let blend = if i > 0 { Blend::Overlay } else { Blend::Opaque };
            let blend_changed = layer.blend.replace(blend) != Some(blend);
            let clear = std::mem::take(&mut layer.needs_clear);

            if layer.uses_bars {
                let dirty = std::mem::take(&mut layer.bars_dirty) || blend_changed;
                if !clear && !dirty {
                    continue;
                }
                layer_count += 1;
                let mode = if blend == Blend::Overlay {
                    LAYER_MODE_BARS_OVERLAY
                } else {
                    LAYER_MODE_BARS_OPAQUE
                };
                let count = u16::try_from(layer.bars.len()).unwrap_or(u16::MAX);
                payload.push(layer.order as u8);
                payload.push(mode);
                payload.extend_from_slice(&layer.width.to_le_bytes());
                payload.extend_from_slice(&layer.height.to_le_bytes());
                payload.push(u8::from(clear));
                payload.extend_from_slice(&count.to_le_bytes());
                for bar in layer.bars.iter().take(usize::from(count)) {
                    payload.extend_from_slice(&bar.x.to_le_bytes());
                    payload.extend_from_slice(&bar.width.to_le_bytes());
                    payload.extend_from_slice(&bar.left_height.to_le_bytes());
                    payload.extend_from_slice(&bar.right_height.to_le_bytes());
                    payload.extend_from_slice(&bar.cap_row.to_le_bytes());
                    payload.extend_from_slice(&bar.cap_rgb);
                }
                continue;
            }

            if blend_changed && !clear && layer.frame.width() > 0 && layer.frame.height() > 0 {
                layer.frame.mark(layer.frame.bounds());
            }
            let dirty = layer.frame.take_dirty();
            if !clear && dirty.is_empty() {
                continue;
            }
            layer_count += 1;
            payload.push(layer.order as u8);
            payload.push(LAYER_MODE_RECTS);
            payload.extend_from_slice(&layer.width.to_le_bytes());
            payload.extend_from_slice(&layer.height.to_le_bytes());
            payload.push(u8::from(clear));
            let count = u16::try_from(dirty.len()).unwrap_or(u16::MAX);
            payload.extend_from_slice(&count.to_le_bytes());
            for &rect in dirty.iter().take(usize::from(count)) {
                layer.frame.copy_rect(rect, &mut layer.scratch);
                if blend == Blend::Overlay {
                    brightness_to_alpha(&mut layer.scratch);
                }
                payload.extend_from_slice(&rect.x.to_le_bytes());
                payload.extend_from_slice(&rect.y.to_le_bytes());
                payload.extend_from_slice(&rect.width.to_le_bytes());
                payload.extend_from_slice(&rect.height.to_le_bytes());
                payload.extend_from_slice(&layer.scratch);
            }
        }
        if layer_count == 0 {
            return None;
        }
        *payload.get_mut(1)? = layer_count;
        Some(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viz::{Bars, Rdft};

    #[test]
    fn screen_height_propagates_and_bars_use_compact_vector_payload() {
        let host = VisualHost::new();
        let tap = SampleTap::new(48_000);
        host.set_layer("spectrogram", 0, Box::new(Rdft::new()));
        host.set_layer("bars", 1, Box::new(Bars::new()));
        host.set_screen_height(1080);
        assert_eq!(host.screen_height(), Some(1080));

        let query = FrameQuery {
            width: 320,
            height: 200,
            screen_height: 1080,
            show_video: false,
            prefer_yuv: true,
            last_video_seq: 0,
        };
        // Initial payload clears layers without shipping full RGBA frames of zeros.
        let first = host.next_payload(query, true, &tap).expect("initial frame");
        assert_eq!(first[0], FRAME_KIND_VISUALS);
        assert!(
            first.len() < 4096,
            "initial payload should be compact, got {} bytes",
            first.len()
        );
    }
}
