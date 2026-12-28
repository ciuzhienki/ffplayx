//! Browser glue that taps a media element's audio and draws [`Visualizer`]s on canvases.
//!
//! It depends on `web-sys` only, so both the player page and a future content script can attach it to any `<audio>` or `<video>` element.

mod joint;
mod layer;
mod schedule;
use schedule::NextPlan;
mod tap;
mod volume;

use std::cell::RefCell;
use std::rc::Rc;

use crate::noted::OrNote;
use crate::viz::{Blend, DrawStats, FrameClock, Stage, Visualizer, draw_until_ms};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    Event, EventTarget, HtmlCanvasElement, HtmlMediaElement, HtmlVideoElement, ResizeObserver,
};

use joint::Joint;
use layer::{Canvas, Layer, Mix, context_2d};
use schedule::{FrameCallback, Pending, schedule, schedule_immediate, schedule_video_frame};
use tap::{MAX_WINDOW, Tap};
use volume::Volumes;

type EventListener = Closure<dyn FnMut(Event)>;

/// Draws visualizers for a media element while it plays, until dropped.
///
/// Each visualizer is a layer with its own canvas, and all layers share one audio tap. The page stacks the canvases in layer order. The bottom layer is opaque; every layer above it turns each pixel's brightness into its opacity, so black is transparent and plain alpha compositing blends the stack much like `screen`, without a costly blend mode.
///
/// Drawing follows the columns of the visualizers, which lock to the frames of the display near the 20 ms of FFplay, or the frames of a picture alone, and stops while the media is paused, so a high-refresh display does not draw in vain.
///
/// Create one per media element and keep it for the element's lifetime: the browser lets an element feed only one Web Audio graph, and dropping the scope silences the element.
pub struct Scope {
    draws: Rc<Draws>,
    listeners: Vec<(EventTarget, &'static str, EventListener)>,
    /// Watches the layer canvases, whose size the layout may change while the loop waits for the media to play.
    resized: (ResizeObserver, FrameCallback),
}

/// The drawing loop, which its own callbacks share.
struct Draws {
    state: RefCell<State>,
    /// Draws, and requests the next call.
    tick: RefCell<Option<FrameCallback>>,
    /// Requests the frame to draw on, once the wait for it is over.
    arm: RefCell<Option<FrameCallback>>,
    request: RefCell<Option<Pending>>,
}

impl Draws {
    fn tick(&self) {
        *self.request.borrow_mut() = None;
        let plan = {
            let mut state = self.state.borrow_mut();
            let time = now();
            if !state.drawing(time) {
                return;
            }
            state.tick(time);
            state.next_schedule()
        };
        let (tick, arm) = (self.tick.borrow(), self.arm.borrow());
        if let (Some(plan), Some(tick), Some(arm)) = (plan, tick.as_ref(), arm.as_ref()) {
            self.keep(match plan {
                NextPlan::VideoFrame(video, preferred) => schedule_video_frame(&video, tick)
                    .map_or_else(|| schedule_immediate(tick, preferred.as_ref()), Ok),
                NextPlan::Visuals(preferred, wait_ms) => {
                    schedule(tick, arm, preferred.as_ref(), wait_ms)
                }
            });
        }
    }

    /// Requests a call as soon as there is a frame to draw on.
    fn draw_soon(&self) {
        let preferred = self.state.borrow().mix_window();
        if let Some(tick) = self.tick.borrow().as_ref() {
            self.keep(schedule_immediate(tick, preferred.as_ref()));
        }
    }

    fn keep(&self, next: Result<Pending, JsValue>) {
        match next {
            Ok(pending) => *self.request.borrow_mut() = Some(pending),
            Err(err) => self
                .state
                .borrow_mut()
                .fail("schedule visualizer frame", &err),
        }
    }

    fn cancel(&self) {
        if let Some(pending) = self.request.borrow_mut().take() {
            pending.cancel();
        }
    }

    /// Draws on the next frame. With `force`, a call that comes on a frame already is requested anew, as the window that should drive it may be another now, and a closed window would never call it.
    fn wake(&self, force: bool) {
        if !self.state.borrow_mut().can_schedule() {
            self.cancel();
            return;
        }
        if !force
            && self
                .request
                .borrow()
                .as_ref()
                .is_some_and(Pending::is_immediate)
        {
            return;
        }
        self.cancel();
        self.draw_soon();
    }
}

impl Scope {
    pub fn new(media: &HtmlMediaElement) -> Result<Self, JsValue> {
        let draws = Rc::new(Draws {
            state: RefCell::new(State {
                tap: Tap::new(media)?,
                media: media.clone(),
                volumes: Volumes::default(),
                joint: Joint::default(),
                stage: Stage::default(),
                last_time: None,
                hidden_until: None,
                clock: FrameClock::default(),
                mix: None,
                on_error: None,
                reported: Vec::new(),
                draw_ms: 0.0,
            }),
            tick: RefCell::default(),
            arm: RefCell::default(),
            request: RefCell::default(),
        });
        let tick: FrameCallback = {
            let draws = draws.clone();
            Closure::new(move || draws.tick())
        };
        *draws.tick.borrow_mut() = Some(tick);
        let arm: FrameCallback = {
            let draws = draws.clone();
            Closure::new(move || draws.draw_soon())
        };
        *draws.arm.borrow_mut() = Some(arm);

        let mut listeners = Vec::new();
        let mut listen = |target: &EventTarget, name: &'static str, force: bool| {
            let draws = draws.clone();
            let handler: EventListener = Closure::new(move |_| draws.wake(force));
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
            let draws = draws.clone();
            Closure::new(move || draws.wake(false))
        };
        let observer = ResizeObserver::new(on_resize.as_ref().unchecked_ref())?;

        Ok(Self {
            draws,
            listeners,
            resized: (observer, on_resize),
        })
    }

    /// Calls `handler` with a description the first time each kind of drawing failure happens; failures are also logged to the console.
    pub fn on_error(&self, handler: impl Fn(String) + 'static) {
        self.draws.state.borrow_mut().on_error = Some(Box::new(handler));
    }

    /// Draws on the next animation frame, such as after the canvas of the mix resizes.
    pub fn wake(&self) {
        self.draws.wake(true);
    }

    /// Draws `visualizer` on `canvas` as the layer named `key` at position `order` from the bottom, replacing a layer of that name. Other layers keep their pictures.
    pub fn set_layer(
        &self,
        key: &str,
        order: usize,
        canvas: HtmlCanvasElement,
        visualizer: Box<dyn Visualizer + Send>,
    ) -> Result<(), JsValue> {
        let context = context_2d(&canvas)?;
        let layer = Layer::new(key, order, visualizer, Canvas::new(canvas, context));
        self.resized.0.observe(&layer.target.canvas);
        let new = layer.target.canvas.clone();
        let old = self.draws.state.borrow_mut().stage.set_layer(layer);
        if let Some(old) = old
            && old.target.canvas != new
        {
            self.resized.0.unobserve(&old.target.canvas);
        }
        self.wake();
        Ok(())
    }

    /// Draws the spectrum of every layer for `rate`; `None` uses the rate of the audio.
    pub fn set_reference_rate(&self, rate: Option<f32>) {
        self.draws.state.borrow_mut().stage.set_reference_rate(rate);
    }

    pub fn remove_layer(&self, key: &str) {
        let removed = self.draws.state.borrow_mut().stage.remove_layer(key);
        if let Some(layer) = removed {
            self.resized.0.unobserve(&layer.target.canvas);
            layer.target.canvas.set_width(0);
            layer.target.canvas.set_height(0);
        }
        self.wake();
    }

    pub fn stats(&self) -> DrawStats {
        let state = self.draws.state.borrow();
        let sample_rate = state.tap.sample_rate();
        DrawStats {
            sample_rate,
            layers: state.stage.layer_stats(sample_rate),
            draw_ms: state.draw_ms,
            column: (state.stage.cadence.period(), state.stage.cadence.frames()),
        }
    }

    pub fn has_layer(&self, key: &str) -> bool {
        self.draws.state.borrow().stage.has_layer(key)
    }

    /// Resumes audio processing; call it from a user gesture such as a click or a drop.
    pub fn resume(&self) {
        self.draws.state.borrow().tap.resume();
        self.wake();
    }

    /// Returns whether audio flows; until a user gesture resumes it, the media is silent.
    pub fn audio_running(&self) -> bool {
        self.draws.state.borrow().tap.running()
    }

    pub fn restart(&self) {
        {
            let mut state = self.draws.state.borrow_mut();
            state.stage.restart();
            state.joint.reset();
            state.last_time = None;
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
            let mut state = self.draws.state.borrow_mut();
            state.mix = Some(mix);
            state.compose()?;
        }
        self.wake();
        Ok(())
    }

    pub fn set_mix_picture(&self, picture: Option<HtmlVideoElement>) {
        let mut state = self.draws.state.borrow_mut();
        let Some(mix) = state.mix.as_mut() else {
            return;
        };
        mix.picture = picture;
        drop(state);
        self.wake();
    }

    /// Stops drawing into the canvas that [`Scope::mix_into`] got, and draws on the page's own frames again.
    pub fn stop_mix(&self) {
        self.draws.state.borrow_mut().mix = None;
        self.wake();
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.draws.cancel();
        for (target, name, listener) in &self.listeners {
            target
                .remove_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
                .or_note("stop listening for scope events");
        }
        self.resized.0.disconnect();
        // The closures hold references to their own cells; taking them breaks the cycles.
        self.draws.tick.borrow_mut().take();
        self.draws.arm.borrow_mut().take();
    }
}

fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// Reads the newest `len` samples or more as they were before the volume, without the silence of a pause.
fn listen(
    tap: &Tap,
    volumes: &Volumes,
    joint: &mut Joint,
    now: f64,
    len: usize,
    [left, right]: [&mut Vec<f32>; 2],
) {
    tap.read(len, left, right);
    for channel in [&mut *left, &mut *right] {
        volumes.undo(now, tap.sample_rate(), channel);
    }
    joint.join(tap.frame(), left, right);
}

struct State {
    tap: Tap,
    media: HtmlMediaElement,
    volumes: Volumes,
    joint: Joint,
    stage: Stage<Canvas>,
    last_time: Option<f64>,
    /// Set once when the last visible window hides, even across track changes.
    hidden_until: Option<u64>,
    /// The frame of the display, from the time between ticks, which come on animation frames, which columns lock to.
    clock: FrameClock,
    mix: Option<Mix>,
    on_error: Option<Box<dyn Fn(String)>>,
    /// The kinds of failure already reported, so a failure that repeats every frame is reported once.
    reported: Vec<&'static str>,
    draw_ms: f64,
}

impl State {
    fn drawing(&self, time: f64) -> bool {
        self.hidden_until.is_none_or(|end| (time as u64) < end)
    }

    /// Recheck both windows on a wake. A playing event for the next track must not restart a hidden canvas.
    fn can_schedule(&mut self) -> bool {
        let visible = self.mix_window().as_ref().is_some_and(schedule::is_visible)
            || web_sys::window().as_ref().is_some_and(schedule::is_visible);
        let time = now();
        if visible {
            if !self.drawing(time) {
                self.stage.repaint();
                self.last_time = None;
                self.clock.clear();
            }
            self.hidden_until = None;
        } else if self.hidden_until.is_none() {
            self.hidden_until = Some(draw_until_ms(time as u64, self.media.duration()));
        }
        self.drawing(time) && (!self.stage.layers.is_empty() || self.mix.is_some())
    }

    fn tick(&mut self, now: f64) {
        let playing = !self.media.paused() && !self.media.ended();
        let volume = self.media.volume() as f32;
        self.volumes.note(now, volume);
        // The picture waits for the sound after a pause, and then catches up with what came before this frame.
        let resumed = self.pass_pause(now, playing);
        let elapsed = if playing && !self.joint.is_waiting() && !self.stage.layers.is_empty() {
            self.last_time
                .replace(now)
                .map_or(0.0, |last| (now - last).max(0.0) / 1000.0)
        } else {
            self.last_time = None;
            self.stage.cadence.reset();
            0.0
        };
        self.clock.push(elapsed);
        self.stage.lock(self.clock.frame());
        self.stage.fit(layer::fit);
        self.stage.set_volume(volume);
        // FFplay freezes the picture while paused; skip audio reads between columns.
        if playing && !self.joint.is_waiting() {
            let sample_rate = self.tap.sample_rate();
            let (tap, volumes, joint) = (&self.tap, &self.volumes, &mut self.joint);
            self.stage
                .step(elapsed + resumed, sample_rate, |len, left, right| {
                    listen(tap, volumes, joint, now, len, [left, right]);
                });
        }
        let mut failure = None;
        for (i, layer) in self.stage.layers.iter_mut().enumerate() {
            let blend = if i > 0 { Blend::Overlay } else { Blend::Opaque };
            if let Err(err) = layer::present(layer, blend) {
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

    /// Keeps the sound at a pause, and looks for the first after it. Returns the seconds of it that came before this frame.
    fn pass_pause(&mut self, now: f64, playing: bool) -> f64 {
        let due = if playing {
            self.joint.is_waiting()
        } else {
            !self.joint.is_waiting() || self.joint.is_ending()
        };
        if self.stage.layers.is_empty() || !due {
            return 0.0;
        }
        let (mut left, mut right) = (Vec::new(), Vec::new());
        let (tap, volumes, joint) = (&self.tap, &self.volumes, &mut self.joint);
        listen(
            tap,
            volumes,
            joint,
            now,
            MAX_WINDOW,
            [&mut left, &mut right],
        );
        if !playing {
            joint.pause(&left, &right);
            return 0.0;
        }
        let heard = joint.hear(tap.frame(), self.media.current_time(), &left, &right);
        heard.unwrap_or(0) as f64 / f64::from(tap.sample_rate())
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
            Some(mix) => mix.compose(&self.stage.layers),
            None => Ok(()),
        }
    }
}
