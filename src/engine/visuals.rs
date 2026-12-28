//! Visual layers and scaled video frames rendered in Rust and packed into binary payloads for the desktop web view's canvases.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use crate::viz::{Blend, Layer, LayerStats, Rdft, Stage, Visualizer, draw_until_ms, wait_ms_until};

use super::audio::SampleTap;
use super::shape::Shape;

mod tick;
use super::payload::{FRAME_KIND_VISUALS, pack_bars_layer, pack_rects_layer};
pub use tick::FrameQuery;
use tick::Tick;

#[derive(Default)]
struct VideoPicture {
    /// What the page has yet to get; empty once it did.
    payload: Vec<u8>,
    /// How the picture was drawn last, or `None` without one.
    view: Option<View>,
}

/// How the page gets a picture of `shape` whose frames measure `source`: in planes for WebGL or else in RGBA, scaled to `size`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    pub(super) yuv: bool,
    pub(super) size: (u32, u32),
    shape: Shape,
    source: (u32, u32),
}

#[derive(Default)]
struct LayersState {
    stage: Stage<()>,
    last_tick: Option<Tick>,
    /// Where the window of the last draw ended in the tap, which the next does not go back from.
    audio_end: u64,
    /// Where the tap stood while playback was paused, until the output takes more sound.
    paused_at: Option<u64>,
}

/// Shared visual renderer and video frame store between the decoder and the asset handler.
pub(crate) struct VisualHost {
    origin: Instant,
    video: Mutex<VideoPicture>,
    next_video_due_us: AtomicU64,
    target_w: AtomicU32,
    target_h: AtomicU32,
    screen_h: AtomicU32,
    wants_video: AtomicBool,
    prefer_yuv: AtomicBool,
    /// Whether the page has the newest picture: one of [`NOTHING`], [`SHOWN`], [`STALE`], and [`ASKED`].
    picture: AtomicU8,
    /// Until when the page may draw, from its last request in view. A minimized window may stop asking entirely.
    draw_until_ms: AtomicU64,
    /// Until when the decoder keeps up with the clock, so that the picture is there at once.
    picture_until_ms: AtomicU64,
    /// Until when the page counts as asking for pictures, and as in view.
    watched_until_ms: AtomicU64,
    seen_until_ms: AtomicU64,
    layers: Mutex<LayersState>,
    /// Microseconds from the last request for visuals until the next period is due, by the clock of its ticks, or `NOT_DUE` when none is.
    due_us: AtomicU64,
}

const NOT_DUE: u64 = u64::MAX;

/// No picture was due yet.
const NOTHING: u8 = 0;
/// The page has the newest picture, or finds it with its next request.
const SHOWN: u8 = 1;
/// Playback went on without drawing, as nobody watched.
const STALE: u8 = 2;
/// The picture is being drawn for the page, which waits for it.
const ASKED: u8 = 3;

/// How long after its last request the page still gets each picture, in milliseconds. It asks for the next one within 250 ms.
const WATCHED_MS: u64 = 1000;

/// How long after its last request in view the window counts as seen.
const SEEN_MS: u64 = 2000;

/// How long the decoder still keeps up while the page shows visuals instead, so that switching back and forth shows the picture at once.
const LINGER_MS: u64 = 3000;

impl VisualHost {
    pub(crate) fn new() -> Self {
        Self {
            origin: Instant::now(),
            video: Mutex::new(VideoPicture::default()),
            next_video_due_us: AtomicU64::new(0),
            target_w: AtomicU32::new(1280),
            target_h: AtomicU32::new(720),
            screen_h: AtomicU32::new(0),
            wants_video: AtomicBool::new(true),
            prefer_yuv: AtomicBool::new(true),
            picture: AtomicU8::new(NOTHING),
            draw_until_ms: AtomicU64::new(draw_until_ms(0, f64::NAN)),
            picture_until_ms: AtomicU64::new(draw_until_ms(0, f64::NAN)),
            watched_until_ms: AtomicU64::new(WATCHED_MS),
            seen_until_ms: AtomicU64::new(SEEN_MS),
            layers: Mutex::new(LayersState::default()),
            due_us: AtomicU64::new(NOT_DUE),
        }
    }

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
        (due != NOT_DUE).then_some(due as f64 / 1000.0)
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
            state.stage.set_reference_height(Some(height));
        }
    }

    pub(crate) fn set_reference_rate(&self, rate: Option<f32>) {
        if let Ok(mut state) = self.layers.lock() {
            state.stage.set_reference_rate(rate);
        }
    }

    pub(crate) fn set_volume(&self, volume: f32) {
        if let Ok(mut state) = self.layers.lock() {
            state.stage.set_volume(volume.clamp(0.0, 1.0));
        }
    }

    fn now_ms(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64
    }

    fn is_before(&self, until_ms: &AtomicU64) -> bool {
        self.now_ms() < until_ms.load(Ordering::Relaxed)
    }

    /// Whether the page showed the picture when it last asked.
    pub(crate) fn wants_video(&self) -> bool {
        self.wants_video.load(Ordering::Relaxed)
    }

    /// Notes a request of the page, and returns whether it may draw, `duration` being the length of the track.
    pub(crate) fn request_draw(&self, query: &FrameQuery, duration: f64) -> bool {
        let now = self.now_ms();
        if !query.hidden {
            self.draw_until_ms
                .store(draw_until_ms(now, duration), Ordering::Relaxed);
            self.seen_until_ms.store(now + SEEN_MS, Ordering::Relaxed);
        }
        let until = self.draw_until_ms.load(Ordering::Relaxed);
        if now >= until {
            self.due_us.store(NOT_DUE, Ordering::Relaxed);
            return false;
        }
        if query.show_video {
            self.picture_until_ms.store(until, Ordering::Relaxed);
            self.watched_until_ms
                .store(now + WATCHED_MS, Ordering::Relaxed);
        } else {
            self.picture_until_ms
                .fetch_min(now + LINGER_MS, Ordering::Relaxed);
        }
        true
    }

    /// Lets the decoder start on a new source at once, unless the page may no longer draw.
    pub(crate) fn wake_picture(&self) {
        let until = self.draw_until_ms.load(Ordering::Relaxed);
        self.picture_until_ms
            .fetch_max((self.now_ms() + LINGER_MS).min(until), Ordering::Relaxed);
    }

    /// Whether the decoder keeps up with the clock: the picture is seen, or was not long ago.
    pub(crate) fn picture_awake(&self) -> bool {
        self.is_before(&self.picture_until_ms)
    }

    /// Whether the page asks for pictures, which are then drawn as they come due.
    pub(crate) fn is_watched(&self) -> bool {
        self.is_before(&self.watched_until_ms)
    }

    /// Whether the window is in view, as far as its page asks for frames.
    pub(crate) fn is_seen(&self) -> bool {
        self.is_before(&self.seen_until_ms)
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

    /// How the page wants a picture of `shape` whose frames measure `source`.
    pub(super) fn view(&self, shape: Shape, source: (u32, u32)) -> View {
        let yuv = self.prefer_yuv();
        let (width, height) = shape.scaled(source.0, source.1, self.target_video_size());
        let size = if yuv {
            // Colors come for two by two pixels.
            ((width & !1).max(2), (height & !1).max(2))
        } else {
            (width, height)
        };
        View {
            yuv,
            size,
            shape,
            source,
        }
    }

    /// Hands the page a picture, drawn as `view` says, in place of one that it has yet to get.
    pub(super) fn publish_video(&self, view: View, payload: Vec<u8>) {
        if let Ok(mut pic) = self.video.lock() {
            *pic = VideoPicture {
                payload,
                view: Some(view),
            };
        }
        self.picture.store(SHOWN, Ordering::Relaxed);
    }

    /// Forgets the picture, as there is none to draw.
    pub(crate) fn clear_video(&self) {
        self.set_next_video_due(None);
        self.drop_payload();
        self.picture.store(NOTHING, Ordering::Relaxed);
    }

    /// Notes that playback goes on without drawing.
    pub(crate) fn pass_over_video(&self) {
        // A page that already waits for a picture goes on waiting. Any other finds no old one, but asks for the one of then.
        if self.picture.fetch_max(STALE, Ordering::Relaxed) < STALE {
            self.drop_payload();
        }
    }

    fn drop_payload(&self) {
        if let Ok(mut pic) = self.video.lock() {
            pic.payload = Vec::new();
        }
    }

    /// Keeps the page waiting for a picture that is about to be drawn.
    pub(crate) fn expect_video(&self) {
        self.picture.store(ASKED, Ordering::Relaxed);
    }

    pub(crate) fn is_drawing_video(&self) -> bool {
        self.picture.load(Ordering::Relaxed) == ASKED
    }

    /// Whether the picture must be drawn for `query`, which found none: playback went on without drawing, the canvas lost its picture, or, with nothing to come while paused, it changed its size or its format.
    pub(crate) fn needs_video(&self, query: &FrameQuery, playing: bool) -> bool {
        let changed = || {
            let view = self.video.lock().ok().and_then(|pic| pic.view);
            view.is_some_and(|v| v != self.view(v.shape, v.source))
        };
        let needed = query.show_video
            && match self.picture.load(Ordering::Relaxed) {
                STALE => true,
                SHOWN => query.repaint || !playing && changed(),
                _ => false,
            };
        if needed {
            self.expect_video();
        }
        needed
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
            .set_layer(Layer::new(key, order, visualizer, ()));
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
        if query.screen_height > 0 {
            self.set_screen_height(query.screen_height);
        }
        self.wants_video.store(query.show_video, Ordering::Relaxed);
        if !query.show_video {
            return self.visuals_payload(query, playing, tap);
        }
        if query.width > 0 && query.height > 0 {
            self.target_w.store(query.width, Ordering::Relaxed);
            self.target_h.store(query.height, Ordering::Relaxed);
        }
        self.prefer_yuv.store(query.prefer_yuv, Ordering::Relaxed);
        self.due_us.store(NOT_DUE, Ordering::Relaxed);
        let wait = if playing { self.video_wait_ms() } else { 0 };
        (self.video_payload(), wait)
    }

    /// Takes the picture for the page, once.
    fn video_payload(&self) -> Option<Vec<u8>> {
        let mut pic = self.video.lock().ok()?;
        Some(std::mem::take(&mut pic.payload)).filter(|payload| !payload.is_empty())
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
        if query.repaint {
            state.stage.repaint();
            state.last_tick = None;
        }
        if !playing {
            state.paused_at = Some(tap.written());
        } else if state.paused_at.is_some_and(|at| at != tap.written()) {
            state.paused_at = None;
        }
        // The device starts a little after playback does. Drawn before, the last sound would show again.
        let playing = playing && state.paused_at.is_none();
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
        for (i, layer) in stage.layers.iter_mut().enumerate() {
            let blend = if i > 0 { Blend::Overlay } else { Blend::Opaque };
            let update = layer.update(blend);
            if update.is_empty() {
                continue;
            }
            if layer_count == 0 {
                payload.extend_from_slice(&[FRAME_KIND_VISUALS, 0]);
            }
            layer_count += 1;
            let order = layer.order as u8;
            if layer.draws_bars() {
                pack_bars_layer(
                    &mut payload,
                    order,
                    layer.size(),
                    update.clear,
                    blend,
                    &layer.bars,
                );
                continue;
            }
            pack_rects_layer(
                &mut payload,
                order,
                update.clear,
                blend,
                &layer.frame,
                &update.rects,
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
