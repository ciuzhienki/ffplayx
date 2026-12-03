//! Browser glue that taps a media element's audio and draws [`Visualizer`]s on canvases.
//!
//! It depends on `web-sys` only, so both the player page and a future content script can attach it to any `<audio>` or `<video>` element.

mod layer;
mod schedule;
mod tap;

use std::cell::RefCell;
use std::rc::Rc;

use crate::noted::OrNote;
use crate::viz::{Cadence, CatchUp, DrawStats, Frame, LayerStats, Samples, Visualizer};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    Event, EventTarget, HtmlCanvasElement, HtmlMediaElement, HtmlVideoElement, ResizeObserver,
    Window,
};

use layer::{Blend, Layer, Mix, context_2d};
use schedule::{FrameCallback, Pending, schedule, schedule_immediate, schedule_video_frame};
use tap::Tap;

type EventListener = Closure<dyn FnMut(Event)>;

/// Draws visualizers for a media element while it plays, until dropped.
///
/// Each visualizer is a layer with its own canvas, and all layers share one audio tap. The page stacks the canvases in layer order. The bottom layer is opaque; every layer above it turns each pixel's brightness into its opacity, so black is transparent and plain alpha compositing blends the stack much like `screen`, without a costly blend mode.
///
/// Drawing follows the 20 ms period of the visualizers, or the frames of a picture alone, and stops while the media is paused, so a high-refresh display does not draw in vain.
///
/// Create one per media element and keep it for the element's lifetime: the browser lets an element feed only one Web Audio graph, and dropping the scope silences the element.
pub struct Scope {
    state: Rc<RefCell<State>>,
    callback: Rc<RefCell<Option<FrameCallback>>>,
    arm_raf: Rc<RefCell<Option<FrameCallback>>>,
    request: Rc<RefCell<Option<Pending>>>,
    listeners: Vec<(EventTarget, &'static str, EventListener)>,
    /// Watches the layer canvases, whose size the layout may change while the loop waits for the media to play.
    resized: (ResizeObserver, FrameCallback),
}

impl Scope {
    pub fn new(media: &HtmlMediaElement) -> Result<Self, JsValue> {
        let state = Rc::new(RefCell::new(State {
            tap: Tap::new(media)?,
            media: media.clone(),
            layers: Vec::new(),
            left: Vec::new(),
            right: Vec::new(),
            last_time: None,
            cadence: Cadence::default(),
            mix: None,
            on_error: None,
            reported: Vec::new(),
            draw_ms: 0.0,
        }));

        let callback = Rc::new(RefCell::new(None::<FrameCallback>));
        let arm_raf = Rc::new(RefCell::new(None::<FrameCallback>));
        let request = Rc::new(RefCell::new(None::<Pending>));

        let arm = {
            let (state, callback, request) = (state.clone(), callback.clone(), request.clone());
            Closure::new(move || {
                *request.borrow_mut() = None;
                let preferred = state.borrow().mix_window();
                if let Some(cb) = callback.borrow().as_ref() {
                    match schedule_immediate(cb, preferred.as_ref()) {
                        Ok(pending) => *request.borrow_mut() = Some(pending),
                        Err(err) => state.borrow_mut().fail("schedule visualizer frame", &err),
                    }
                }
            })
        };
        *arm_raf.borrow_mut() = Some(arm);

        let tick = {
            let (state, callback, arm_raf, request) = (
                state.clone(),
                callback.clone(),
                arm_raf.clone(),
                request.clone(),
            );
            Closure::new(move || {
                *request.borrow_mut() = None;
                let plan = {
                    let mut st = state.borrow_mut();
                    st.tick(now());
                    st.next_schedule()
                };
                let Some(plan) = plan else {
                    return;
                };
                let cb = callback.borrow();
                let arm = arm_raf.borrow();
                if let (Some(cb), Some(arm)) = (cb.as_ref(), arm.as_ref()) {
                    let next = match plan {
                        NextPlan::VideoFrame(video, preferred) => schedule_video_frame(&video, cb)
                            .map_or_else(|| schedule_immediate(cb, preferred.as_ref()), Ok),
                        NextPlan::Visuals(preferred, wait_ms) => {
                            schedule(cb, arm, preferred.as_ref(), wait_ms)
                        }
                    };
                    match next {
                        Ok(pending) => *request.borrow_mut() = Some(pending),
                        Err(err) => state.borrow_mut().fail("schedule visualizer frame", &err),
                    }
                }
            })
        };
        *callback.borrow_mut() = Some(tick);

        let mut listeners = Vec::new();
        let mut listen = |target: &EventTarget, name: &'static str, force: bool| {
            let (state, callback, request) = (state.clone(), callback.clone(), request.clone());
            let handler: EventListener = Closure::new(move |_| {
                wake_loop(&state, &callback, &request, force);
            });
            target.add_event_listener_with_callback(name, handler.as_ref().unchecked_ref())?;
            listeners.push((target.clone(), name, handler));
            Ok::<(), JsValue>(())
        };
        let media_target: &EventTarget = media.as_ref();
        for event in ["play", "playing", "seeked", "loadeddata"] {
            listen(media_target, event, false)?;
        }
        if let Some(window) = web_sys::window() {
            // A hidden page never calls a pending `requestVideoFrameCallback`.
            if let Some(document) = window.document() {
                listen(document.as_ref(), "visibilitychange", true)?;
            }
        }

        let on_resize: FrameCallback = {
            let (state, callback, request) = (state.clone(), callback.clone(), request.clone());
            Closure::new(move || wake_loop(&state, &callback, &request, false))
        };
        let observer = ResizeObserver::new(on_resize.as_ref().unchecked_ref())?;

        Ok(Self {
            state,
            callback,
            arm_raf,
            request,
            listeners,
            resized: (observer, on_resize),
        })
    }

    /// Calls `handler` with a description the first time each kind of drawing failure happens; failures are also logged to the console.
    pub fn on_error(&self, handler: impl Fn(String) + 'static) {
        self.state.borrow_mut().on_error = Some(Box::new(handler));
    }

    /// Draws on the next animation frame, such as after the canvas of the mix resizes.
    pub fn wake(&self) {
        wake_loop(&self.state, &self.callback, &self.request, true);
    }

    /// Draws `visualizer` on `canvas` as the layer named `key` at position `order` from the bottom, replacing a layer of that name. Other layers keep their pictures.
    pub fn set_layer(
        &self,
        key: &str,
        order: usize,
        canvas: HtmlCanvasElement,
        visualizer: Box<dyn Visualizer>,
    ) -> Result<(), JsValue> {
        let context = context_2d(&canvas)?;
        let layer = Layer {
            key: key.to_string(),
            order,
            canvas,
            context,
            visualizer,
            frame: Frame::default(),
            scratch: Vec::new(),
            blend: None,
        };
        self.resized.0.observe(&layer.canvas);
        {
            let mut state = self.state.borrow_mut();
            match state.layers.iter_mut().find(|l| l.key == key) {
                Some(existing) => {
                    let old = std::mem::replace(existing, layer);
                    if old.canvas != existing.canvas {
                        self.resized.0.unobserve(&old.canvas);
                    }
                }
                None => state.layers.push(layer),
            }
            state.layers.sort_by_key(|l| l.order);
            state.cadence.reset();
        }
        self.wake();
        Ok(())
    }

    /// Draws the spectrum of every layer for `rate`; `None` uses the rate of the audio.
    pub fn set_reference_rate(&self, rate: Option<f32>) {
        for layer in &mut self.state.borrow_mut().layers {
            layer.visualizer.set_reference_rate(rate);
        }
    }

    pub fn remove_layer(&self, key: &str) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(i) = state.layers.iter().position(|l| l.key == key) {
                let layer = state.layers.remove(i);
                self.resized.0.unobserve(&layer.canvas);
                layer.canvas.set_width(0);
                layer.canvas.set_height(0);
            }
        }
        self.wake();
    }

    pub fn stats(&self) -> DrawStats {
        let state = self.state.borrow();
        let sample_rate = state.tap.sample_rate();
        DrawStats {
            sample_rate,
            layers: state
                .layers
                .iter()
                .map(|l| LayerStats {
                    key: l.key.clone(),
                    width: l.frame.width(),
                    height: l.frame.height(),
                    window: l
                        .visualizer
                        .window_len(l.frame.width(), l.frame.height(), sample_rate),
                })
                .collect(),
            draw_ms: state.draw_ms,
        }
    }

    pub fn has_layer(&self, key: &str) -> bool {
        self.state.borrow().layers.iter().any(|l| l.key == key)
    }

    /// Resumes audio processing; call it from a user gesture such as a click or a drop.
    pub fn resume(&self) {
        self.state.borrow().tap.resume();
        self.wake();
    }

    /// Returns whether audio flows; until a user gesture resumes it, the media is silent.
    pub fn audio_running(&self) -> bool {
        self.state.borrow().tap.running()
    }

    pub fn restart(&self) {
        {
            let mut state = self.state.borrow_mut();
            for layer in &mut state.layers {
                layer.restart();
            }
            state.last_time = None;
            state.cadence.reset();
        }
        self.wake();
    }

    /// Draws `picture` (if any) or else every layer into `canvas` until [`Scope::stop_mix`], as the page shows them, at the canvas's own size.
    ///
    /// The canvas may belong to another window of this page, such as a picture-in-picture window. Drawing then follows that window's animation frames: the window stays in view while the page is hidden, and a hidden page's timers may be throttled.
    pub fn mix_into(
        &self,
        canvas: HtmlCanvasElement,
        picture: Option<HtmlVideoElement>,
    ) -> Result<(), JsValue> {
        let mix = Mix::new(canvas, picture)?;
        {
            let mut state = self.state.borrow_mut();
            state.mix = Some(mix);
            state.compose()?;
        }
        self.reschedule()
    }

    pub fn set_mix_picture(&self, picture: Option<HtmlVideoElement>) {
        let mut state = self.state.borrow_mut();
        let Some(mix) = state.mix.as_mut() else {
            return;
        };
        mix.picture = picture;
        drop(state);
        self.wake();
    }

    /// Stops drawing into the canvas that [`Scope::mix_into`] got, and draws on the page's own frames again.
    pub fn stop_mix(&self) -> Result<(), JsValue> {
        self.state.borrow_mut().mix = None;
        self.reschedule()
    }

    /// Replaces the scheduled drawing call with one from the window that should drive it now; a closed window would never call it.
    fn reschedule(&self) -> Result<(), JsValue> {
        if let Some(pending) = self.request.borrow_mut().take() {
            pending.cancel();
        }
        let state = self.state.borrow();
        if state.layers.is_empty() && state.mix.is_none() {
            return Ok(());
        }
        let preferred = state.mix_window();
        drop(state);
        if let Some(callback) = self.callback.borrow().as_ref() {
            *self.request.borrow_mut() = Some(schedule_immediate(callback, preferred.as_ref())?);
        }
        Ok(())
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if let Some(pending) = self.request.borrow_mut().take() {
            pending.cancel();
        }
        for (target, name, listener) in &self.listeners {
            target
                .remove_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
                .or_note("stop listening for scope events");
        }
        self.resized.0.disconnect();
        // The closures hold references to their own cells; taking them breaks the cycles.
        self.callback.borrow_mut().take();
        self.arm_raf.borrow_mut().take();
    }
}

fn wake_loop(
    state: &Rc<RefCell<State>>,
    callback: &Rc<RefCell<Option<FrameCallback>>>,
    request: &Rc<RefCell<Option<Pending>>>,
    force: bool,
) {
    let preferred = {
        let st = state.borrow();
        if st.layers.is_empty() && st.mix.is_none() {
            return;
        }
        st.mix_window()
    };
    if !force && request.borrow().as_ref().is_some_and(Pending::is_immediate) {
        return;
    }
    if let Some(pending) = request.borrow_mut().take() {
        pending.cancel();
    }
    if let Some(cb) = callback.borrow().as_ref() {
        match schedule_immediate(cb, preferred.as_ref()) {
            Ok(pending) => *request.borrow_mut() = Some(pending),
            Err(err) => state.borrow_mut().fail("schedule visualizer frame", &err),
        }
    }
}

fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

enum NextPlan {
    VideoFrame(HtmlVideoElement, Option<Window>),
    Visuals(Option<Window>, u32),
}

struct State {
    tap: Tap,
    media: HtmlMediaElement,
    layers: Vec<Layer>,
    left: Vec<f32>,
    right: Vec<f32>,
    last_time: Option<f64>,
    cadence: Cadence,
    mix: Option<Mix>,
    on_error: Option<Box<dyn Fn(String)>>,
    /// The kinds of failure already reported, so a failure that repeats every frame is reported once.
    reported: Vec<&'static str>,
    draw_ms: f64,
}

impl State {
    fn tick(&mut self, now: f64) {
        let playing = !self.media.paused() && !self.media.ended();
        let elapsed = if playing && !self.layers.is_empty() {
            self.last_time
                .replace(now)
                .map_or(0.0, |last| (now - last).max(0.0) / 1000.0)
        } else {
            self.last_time = None;
            self.cadence.reset();
            0.0
        };
        let mut restarted = false;
        for layer in &mut self.layers {
            restarted |= layer.fit();
        }
        // A restarted visualizer waits a whole period, and the cadence must not run ahead of it.
        if restarted {
            self.cadence.reset();
        }
        // FFplay freezes the picture while paused; skip audio reads between 20 ms columns.
        if playing
            && !self.layers.is_empty()
            && let Some(step_elapsed) = self.cadence.advance(elapsed)
        {
            let sample_rate = self.tap.sample_rate();
            let lens: Vec<usize> = self
                .layers
                .iter()
                .map(|l| {
                    l.visualizer
                        .window_len(l.frame.width(), l.frame.height(), sample_rate)
                })
                .collect();
            let longest = lens.iter().copied().max().unwrap_or(0);
            let plan = CatchUp::new(step_elapsed, sample_rate);
            self.tap
                .read(plan.read_len(longest), &mut self.left, &mut self.right);
            for (end, advance) in plan.steps(self.left.len()) {
                for (layer, &len) in self.layers.iter_mut().zip(&lens) {
                    let start = end.saturating_sub(len);
                    let (Some(left), Some(right)) =
                        (self.left.get(start..end), self.right.get(start..end))
                    else {
                        continue;
                    };
                    let samples = Samples {
                        left,
                        right,
                        sample_rate,
                    };
                    layer.visualizer.draw(samples, advance, &mut layer.frame);
                }
            }
        }
        let mut failure = None;
        for (i, layer) in self.layers.iter_mut().enumerate() {
            let blend = if i > 0 { Blend::Overlay } else { Blend::Opaque };
            if let Err(err) = layer.present(blend) {
                failure = Some(err);
            }
        }
        if let Some(err) = failure {
            self.fail("draw visuals", &err);
        }
        if let Err(err) = self.compose() {
            self.fail("draw picture-in-picture", &err);
        }
        self.draw_ms = crate::scope::now() - now;
    }

    /// Returns how to schedule the next call, or `None` to wait for an event while paused.
    fn next_schedule(&self) -> Option<NextPlan> {
        if self.media.paused() || self.media.ended() {
            return None;
        }
        let preferred = self.mix_window();
        if !self.layers.is_empty() {
            return Some(NextPlan::Visuals(preferred, self.cadence.wait_ms()));
        }
        let video = self.mix.as_ref()?.picture.clone()?;
        Some(NextPlan::VideoFrame(video, preferred))
    }

    fn mix_window(&self) -> Option<Window> {
        self.mix.as_ref().and_then(|m| m.window.clone())
    }

    fn fail(&mut self, what: &'static str, err: &JsValue) {
        web_sys::console::error_2(&format!("E {what}:").into(), err);
        if self.reported.contains(&what) {
            return;
        }
        self.reported.push(what);
        if let Some(handler) = &self.on_error {
            let detail = js_sys::Reflect::get(err, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
                .unwrap_or_else(|| format!("{err:?}"));
            handler(format!("cannot {what}: {detail}"));
        }
    }

    fn compose(&self) -> Result<(), JsValue> {
        match &self.mix {
            Some(mix) => mix.compose(&self.layers),
            None => Ok(()),
        }
    }
}
