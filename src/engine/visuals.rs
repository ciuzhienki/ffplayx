//! Visual layers and scaled video frames rendered in Rust and packed into binary payloads for the desktop web view's canvases.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use crate::viz::{
    BarSlice, Cadence, CatchUp, Frame, LayerStats, Rdft, Samples, Visualizer, wait_ms_until,
};

use super::audio::SampleTap;

mod tick;
use super::payload::{FRAME_KIND_VISUALS, pack_bars_layer, pack_rects_layer};
pub use tick::FrameQuery;
use tick::Tick;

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
    /// Matches the frame to a canvas of `width` by `height` pixels, at the size the visualizer draws for it. Returns whether the size changed, which restarts the visualizer.
    fn fit(&mut self, width: u32, height: u32) -> bool {
        let size = if width == 0 || height == 0 {
            (0, 0)
        } else {
            self.visualizer.frame_size(width, height)
        };
        if size == (self.width, self.height) {
            return false;
        }
        (self.width, self.height) = size;
        self.restart();
        true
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

#[derive(Default)]
struct LayersState {
    layers: Vec<Layer>,
    left: Vec<f32>,
    right: Vec<f32>,
    last_tick: Option<Tick>,
    cadence: Cadence,
    /// Where the window of the last draw ended in the tap, which the next does not go back from.
    audio_end: u64,
}

/// Shared visual renderer and video frame store between the decoder and the asset handler.
pub(crate) struct VisualHost {
    origin: Instant,
    video: Mutex<VideoPicture>,
    video_seq: AtomicU64,
    next_video_due_us: AtomicU64,
    target_w: AtomicU32,
    target_h: AtomicU32,
    screen_h: AtomicU32,
    wants_video: AtomicBool,
    prefer_yuv: AtomicBool,
    layers: Mutex<LayersState>,
    /// Microseconds from the last request for visuals until the next period is due, by the clock of its ticks, or `NOT_DUE` when none is.
    due_us: AtomicU64,
}

const NOT_DUE: u64 = u64::MAX;

impl VisualHost {
    pub(crate) fn new() -> Self {
        Self {
            origin: Instant::now(),
            video: Mutex::new(VideoPicture::default()),
            video_seq: AtomicU64::new(0),
            next_video_due_us: AtomicU64::new(0),
            target_w: AtomicU32::new(1280),
            target_h: AtomicU32::new(720),
            screen_h: AtomicU32::new(0),
            wants_video: AtomicBool::new(true),
            prefer_yuv: AtomicBool::new(true),
            layers: Mutex::new(LayersState::default()),
            due_us: AtomicU64::new(NOT_DUE),
        }
    }

    /// Returns the most recent screen height reported by the monitor or webview, in CSS pixels.
    /// The seconds of a column, and how many display frames it spans once locked to them.
    pub(crate) fn column(&self) -> (f64, Option<u32>) {
        self.layers
            .lock()
            .map_or((Rdft::DEFAULT_PERIOD, None), |s| {
                (s.cadence.period(), s.cadence.frames())
            })
    }

    /// Milliseconds from the last request for visuals until the next period is due, by the clock that it gave, or `None` for video and while nothing plays.
    pub(crate) fn due_ms(&self) -> Option<f64> {
        let due = self.due_us.load(Ordering::Relaxed);
        (due != NOT_DUE).then(|| due as f64 / 1000.0)
    }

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

    pub(crate) fn set_reference_rate(&self, rate: Option<f32>) {
        if let Ok(mut state) = self.layers.lock() {
            for layer in &mut state.layers {
                layer.visualizer.set_reference_rate(rate);
            }
        }
    }

    pub(crate) fn wants_video(&self) -> bool {
        self.wants_video.load(Ordering::Relaxed)
    }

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

    pub(crate) fn next_video_seq(&self) -> u64 {
        self.video_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) fn publish_video_payload(&self, seq: u64, payload: Vec<u8>) {
        if let Ok(mut pic) = self.video.lock() {
            pic.seq = seq;
            pic.payload = payload;
        }
    }

    pub(crate) fn clear_video(&self) {
        self.set_next_video_due(None);
        if let Ok(mut pic) = self.video.lock() {
            pic.payload.clear();
        }
    }

    pub(crate) fn set_next_video_due(&self, remaining_secs: Option<f64>) {
        let due = remaining_secs
            .filter(|s| s.is_finite() && *s > 0.0)
            .map_or(0, |s| {
                ((self.origin.elapsed().as_secs_f64() + s) * 1e6) as u64
            });
        self.next_video_due_us.store(due, Ordering::Relaxed);
    }

    fn video_wait_ms(&self) -> u32 {
        let due = self.next_video_due_us.load(Ordering::Relaxed);
        let now = self.origin.elapsed().as_micros() as u64;
        wait_ms_until(due.saturating_sub(now) as f64 / 1e6)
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
        visualizer.set_period(state.cadence.period());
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
        if let Some(existing) = state.layers.iter_mut().find(|l| l.key == key) {
            *existing = layer;
        } else {
            state.layers.push(layer);
        }
        state.layers.sort_by_key(|l| l.order);
        state.cadence.reset();
    }

    pub(crate) fn remove_layer(&self, key: &str) {
        if let Ok(mut state) = self.layers.lock() {
            state.layers.retain(|l| l.key != key);
        }
    }

    pub(crate) fn layer_stats(&self, sample_rate: f32) -> Vec<LayerStats> {
        let Ok(state) = self.layers.lock() else {
            return Vec::new();
        };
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
            state.cadence.reset();
        }
    }

    /// Produces a binary payload for the next animation frame, or `None` when nothing changed, along with how many milliseconds the web view may sleep before polling again.
    pub(crate) fn next_payload(
        &self,
        query: FrameQuery,
        playing: bool,
        tap: &SampleTap,
    ) -> (Option<Vec<u8>>, u32) {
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
            self.due_us.store(NOT_DUE, Ordering::Relaxed);
            let payload = self.video_payload(query.last_video_seq);
            let wait = if playing { self.video_wait_ms() } else { 0 };
            return (payload, wait);
        }
        self.visuals_payload(query, playing, tap)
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
        query: FrameQuery,
        playing: bool,
        tap: &SampleTap,
    ) -> (Option<Vec<u8>>, u32) {
        let (width, height) = (query.width, query.height);
        let arrived = Instant::now();
        let Ok(mut state) = self.layers.lock() else {
            return (None, 0);
        };
        let elapsed = if playing {
            // The animation frames of the page come once per refresh of the display, where a request reaches the engine a little earlier or later each time.
            let tick = query
                .page_ms
                .filter(|ms| ms.is_finite())
                .map_or(Tick::Arrival(arrived), Tick::Page);
            let since = state.last_tick.and_then(|last| tick.since(last));
            state.last_tick = Some(tick);
            since.unwrap_or(0.0)
        } else {
            state.last_tick = None;
            state.cadence.reset();
            0.0
        };

        if state.cadence.lock(query.frame_ms.map(|ms| ms / 1000.0)) {
            let period = state.cadence.period();
            for layer in &mut state.layers {
                layer.visualizer.set_period(period);
            }
        }
        let mut restarted = false;
        for layer in &mut state.layers {
            restarted |= layer.fit(width, height);
        }
        // A restarted visualizer waits a whole period, and the cadence must not run ahead of it.
        if restarted {
            state.cadence.reset();
        }
        if playing
            && !state.layers.is_empty()
            && width > 0
            && height > 0
            && let Some(columns) = state.cadence.advance(elapsed)
        {
            let sample_rate = tap.sample_rate();
            let lens: Vec<usize> = state
                .layers
                .iter()
                .map(|l| l.visualizer.window_len(l.width, l.height, sample_rate))
                .collect();
            let longest = lens.iter().copied().max().unwrap_or(0);
            let plan = CatchUp::new(columns, state.cadence.period(), sample_rate);
            let mut left = std::mem::take(&mut state.left);
            let mut right = std::mem::take(&mut state.right);
            let end = tap.end_at(arrived).max(state.audio_end);
            state.audio_end = end;
            tap.read_until(end, plan.read_len(longest), &mut left, &mut right);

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
        let wait_ms = if playing && !state.layers.is_empty() {
            let due = (state.cadence.remaining() * 1e6).round() as u64;
            self.due_us.store(due, Ordering::Relaxed);
            state.cadence.wait_ms()
        } else {
            self.due_us.store(NOT_DUE, Ordering::Relaxed);
            0
        };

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
                pack_bars_layer(
                    &mut payload,
                    layer.order as u8,
                    layer.width,
                    layer.height,
                    clear,
                    blend == Blend::Overlay,
                    &layer.bars,
                );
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
            pack_rects_layer(
                &mut payload,
                layer.order as u8,
                layer.width,
                layer.height,
                clear,
                blend == Blend::Overlay,
                &layer.frame,
                &dirty,
                &mut layer.scratch,
            );
        }
        if layer_count == 0 {
            return (None, wait_ms);
        }
        if let Some(slot) = payload.get_mut(1) {
            *slot = layer_count;
        }
        (Some(payload), wait_ms)
    }
}

#[cfg(test)]
mod tests;
