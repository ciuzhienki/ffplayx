//! Visual layers and scaled video frames rendered in Rust and packed into binary payloads for the desktop web view's canvases.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use crate::viz::{Blend, LayerStats, Rdft, Stage, Visualizer, wait_ms_until};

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

/// What the desktop keeps with each layer: the bytes of a rectangle, which it packs as it copies them.
type Layer = crate::viz::Layer<Vec<u8>>;

#[derive(Default)]
struct LayersState {
    stage: Stage<Vec<u8>>,
    last_tick: Option<Tick>,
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
                (s.stage.cadence.period(), s.stage.cadence.frames())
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
            state.stage.set_reference_height(Some(height));
        }
    }

    pub(crate) fn set_reference_rate(&self, rate: Option<f32>) {
        if let Ok(mut state) = self.layers.lock() {
            state.stage.set_reference_rate(rate);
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
        state
            .stage
            .set_layer(Layer::new(key, order, visualizer, Vec::new()));
    }

    pub(crate) fn remove_layer(&self, key: &str) {
        if let Ok(mut state) = self.layers.lock() {
            state.stage.remove_layer(key);
        }
    }

    pub(crate) fn layer_stats(&self, sample_rate: f32) -> Vec<LayerStats> {
        self.layers
            .lock()
            .map_or_else(|_| Vec::new(), |s| s.stage.layer_stats(sample_rate))
    }

    pub(crate) fn has_layer(&self, key: &str) -> bool {
        self.layers.lock().is_ok_and(|s| s.stage.has_layer(key))
    }

    pub(crate) fn restart_layers(&self) {
        if let Ok(mut state) = self.layers.lock() {
            state.stage.restart();
            state.last_tick = None;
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
        let state = &mut *state;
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
            state.stage.cadence.reset();
            0.0
        };

        state.stage.lock(query.frame_ms.map(|ms| ms / 1000.0));
        state.stage.fit(|layer| layer.fit(width, height));
        if playing && width > 0 && height > 0 {
            let audio_end = &mut state.audio_end;
            state
                .stage
                .step(elapsed, tap.sample_rate(), |len, left, right| {
                    let end = tap.end_at(arrived).max(*audio_end);
                    *audio_end = end;
                    tap.read_until(end, len, left, right);
                });
        }
        let stage = &mut state.stage;
        let wait_ms = if playing && !stage.layers.is_empty() {
            let due = (stage.cadence.remaining() * 1e6).round() as u64;
            self.due_us.store(due, Ordering::Relaxed);
            stage.cadence.wait_ms()
        } else {
            self.due_us.store(NOT_DUE, Ordering::Relaxed);
            0
        };

        let mut payload = Vec::new();
        let mut layer_count = 0u8;
        payload.push(FRAME_KIND_VISUALS);
        payload.push(0); // Placeholder for `layer_count`.
        for (i, layer) in stage.layers.iter_mut().enumerate() {
            let blend = if i > 0 { Blend::Overlay } else { Blend::Opaque };
            let update = layer.update(blend);
            if update.is_empty() {
                continue;
            }
            layer_count += 1;
            let (order, (layer_width, layer_height)) = (layer.order as u8, layer.size());
            if layer.draws_bars() {
                pack_bars_layer(
                    &mut payload,
                    order,
                    layer_width,
                    layer_height,
                    update.clear,
                    blend == Blend::Overlay,
                    &layer.bars,
                );
                continue;
            }
            pack_rects_layer(
                &mut payload,
                order,
                layer_width,
                layer_height,
                update.clear,
                blend,
                &layer.frame,
                &update.rects,
                &mut layer.target,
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
