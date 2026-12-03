//! Browser glue that taps a media element's audio and draws [`Visualizer`]s on canvases.
//!
//! It depends on `web-sys` only, so both the player page and a future content script can
//! attach it to any `<audio>` or `<video>` element.

mod layer;
mod tap;

use std::cell::RefCell;
use std::rc::Rc;

use crate::noted::OrNote;
use crate::viz::{CatchUp, DrawStats, Frame, LayerStats, Samples, Visualizer};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlMediaElement, HtmlVideoElement, Window,
};

use layer::{Blend, Layer};
use tap::Tap;

type FrameCallback = Closure<dyn FnMut()>;

/// Drawing interval while the page is hidden, which matches the 20 ms columns of FFplay.
const BACKGROUND_INTERVAL_MS: i32 = 20;

/// A scheduled call of the drawing callback, and the window that scheduled it.
enum Pending {
    Frame(Window, i32),
    Timer(Window, i32),
}

impl Pending {
    fn cancel(self) {
        match self {
            Self::Frame(window, id) => {
                window
                    .cancel_animation_frame(id)
                    .or_note("cancel an animation frame");
            }
            Self::Timer(window, id) => window.clear_timeout_with_handle(id),
        }
    }
}

/// Draws visualizers for a media element on every animation frame until dropped.
///
/// Each visualizer is a layer with its own canvas, and all layers share one audio tap. The
/// page stacks the canvases in layer order. The bottom layer is opaque; every layer above
/// it turns each pixel's brightness into its opacity, so black is transparent and plain
/// alpha compositing blends the stack much like `screen`, without a costly blend mode.
///
/// Create one per media element and keep it for the element's lifetime: the browser lets
/// an element feed only one Web Audio graph, and dropping the scope silences the element.
pub struct Scope {
    state: Rc<RefCell<State>>,
    callback: Rc<RefCell<Option<FrameCallback>>>,
    request: Rc<RefCell<Option<Pending>>>,
}

impl Scope {
    /// Taps the audio of `media` and starts the drawing loop, with no layers yet.
    pub fn new(media: &HtmlMediaElement) -> Result<Self, JsValue> {
        let state = Rc::new(RefCell::new(State {
            tap: Tap::new(media)?,
            media: media.clone(),
            layers: Vec::new(),
            left: Vec::new(),
            right: Vec::new(),
            last_time: None,
            mix: None,
            on_error: None,
            reported: Vec::new(),
            draw_ms: 0.0,
        }));

        let callback = Rc::new(RefCell::new(None::<FrameCallback>));
        let request = Rc::new(RefCell::new(None));
        let tick = {
            let (state, callback, request) = (state.clone(), callback.clone(), request.clone());
            Closure::new(move || {
                state.borrow_mut().tick(now());
                let preferred = state.borrow().mix_window();
                if let Some(callback) = callback.borrow().as_ref() {
                    match schedule(callback, preferred.as_ref()) {
                        Ok(pending) => *request.borrow_mut() = Some(pending),
                        Err(err) => {
                            *request.borrow_mut() = None;
                            state.borrow_mut().fail("schedule visualizer frame", &err);
                        }
                    }
                }
            })
        };
        *request.borrow_mut() = Some(schedule(&tick, None)?);
        *callback.borrow_mut() = Some(tick);

        Ok(Self {
            state,
            callback,
            request,
        })
    }

    /// Calls `handler` with a description the first time each kind of drawing failure
    /// happens; failures are also logged to the console.
    pub fn on_error(&self, handler: impl Fn(String) + 'static) {
        self.state.borrow_mut().on_error = Some(Box::new(handler));
    }

    /// Draws `visualizer` on `canvas` as the layer named `key` at position `order` from the
    /// bottom, replacing a layer of that name. Other layers keep their pictures.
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
        let mut state = self.state.borrow_mut();
        match state.layers.iter_mut().find(|l| l.key == key) {
            Some(existing) => *existing = layer,
            None => state.layers.push(layer),
        }
        state.layers.sort_by_key(|l| l.order);
        Ok(())
    }

    /// Draws the spectrum of every layer for `rate`; `None` uses the rate of the audio.
    pub fn set_reference_rate(&self, rate: Option<f32>) {
        for layer in &mut self.state.borrow_mut().layers {
            layer.visualizer.set_reference_rate(rate);
        }
    }

    /// Stops drawing the layer named `key` and clears its canvas.
    pub fn remove_layer(&self, key: &str) {
        let mut state = self.state.borrow_mut();
        if let Some(i) = state.layers.iter().position(|l| l.key == key) {
            let layer = state.layers.remove(i);
            layer.canvas.set_width(0);
            layer.canvas.set_height(0);
        }
    }

    /// Returns what the layers draw and how long the latest drawing took.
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

    /// Returns whether a layer named `key` is drawn.
    pub fn has_layer(&self, key: &str) -> bool {
        self.state.borrow().layers.iter().any(|l| l.key == key)
    }

    /// Resumes audio processing; call it from a user gesture such as a click or a drop.
    pub fn resume(&self) {
        self.state.borrow().tap.resume();
    }

    /// Returns whether audio flows; until a user gesture resumes it, the media is silent.
    pub fn audio_running(&self) -> bool {
        self.state.borrow().tap.running()
    }

    /// Clears every layer and restarts its visualizer, for example when a new track starts.
    pub fn restart(&self) {
        for layer in &mut self.state.borrow_mut().layers {
            layer.restart();
        }
    }

    /// Draws `picture` (if any) or else every layer into `canvas` on every frame until
    /// [`Scope::stop_mix`], as the page shows them, at the canvas's own size.
    ///
    /// The canvas may belong to another window of this page, such as a picture-in-picture
    /// window. Drawing then follows that window's animation frames: the window stays in view
    /// while the page is hidden, and a hidden page's timers may be throttled.
    pub fn mix_into(
        &self,
        canvas: HtmlCanvasElement,
        picture: Option<HtmlVideoElement>,
    ) -> Result<(), JsValue> {
        let context = context_2d(&canvas)?;
        let window = canvas
            .owner_document()
            .and_then(|d| d.default_view())
            .map(|w| w.unchecked_into::<Window>());
        {
            let mut state = self.state.borrow_mut();
            state.mix = Some(Mix {
                canvas,
                context,
                picture,
                window,
            });
            state.compose()?;
        }
        self.reschedule()
    }

    /// Sets the picture the mix shows, or none to show the layers.
    pub fn set_mix_picture(&self, picture: Option<HtmlVideoElement>) {
        if let Some(mix) = self.state.borrow_mut().mix.as_mut() {
            mix.picture = picture;
        }
    }

    /// Stops drawing into the canvas that [`Scope::mix_into`] got, and draws on the page's
    /// own frames again.
    pub fn stop_mix(&self) -> Result<(), JsValue> {
        self.state.borrow_mut().mix = None;
        self.reschedule()
    }

    /// Replaces the scheduled drawing call with one from the window that should drive it
    /// now; a closed window would never call it.
    fn reschedule(&self) -> Result<(), JsValue> {
        if let Some(pending) = self.request.borrow_mut().take() {
            pending.cancel();
        }
        let preferred = self.state.borrow().mix_window();
        let callback = self.callback.borrow();
        if let Some(callback) = callback.as_ref() {
            *self.request.borrow_mut() = Some(schedule(callback, preferred.as_ref())?);
        }
        Ok(())
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if let Some(pending) = self.request.borrow_mut().take() {
            pending.cancel();
        }
        // The callback holds a reference to its own cell; taking it breaks the cycle.
        self.callback.borrow_mut().take();
    }
}

/// Returns the 2D context of `canvas`.
///
/// A canvas of another window fails `instanceof` checks against this window's classes, so
/// the context is not checked.
fn context_2d(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, JsValue> {
    Ok(canvas
        .get_context("2d")?
        .ok_or_else(|| JsValue::from_str("canvas has no 2d context"))?
        .unchecked_into())
}

/// Schedules the next drawing call: on the next animation frame of `preferred` or else of
/// the page, or on a timer while both are hidden.
///
/// Hidden pages get no animation frames, yet the visuals may still be needed, for example
/// by a picture-in-picture window. Browsers do not throttle timers of pages that play audio.
fn schedule(callback: &FrameCallback, preferred: Option<&Window>) -> Result<Pending, JsValue> {
    let function = callback.as_ref().unchecked_ref();
    let visible = |w: &Window| w.document().is_some_and(|d| !d.hidden());
    if let Some(window) = preferred.filter(|w| visible(w)) {
        return window
            .request_animation_frame(function)
            .map(|id| Pending::Frame(window.clone(), id));
    }
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    if visible(&window) {
        window
            .request_animation_frame(function)
            .map(|id| Pending::Frame(window, id))
    } else {
        window
            .set_timeout_with_callback_and_timeout_and_arguments_0(function, BACKGROUND_INTERVAL_MS)
            .map(|id| Pending::Timer(window, id))
    }
}

/// Returns the time in milliseconds from the page clock.
fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// A canvas that receives a picture and all layers blended over it.
struct Mix {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
    picture: Option<HtmlVideoElement>,
    /// The window that shows the canvas.
    window: Option<Window>,
}

struct State {
    tap: Tap,
    media: HtmlMediaElement,
    layers: Vec<Layer>,
    left: Vec<f32>,
    right: Vec<f32>,
    last_time: Option<f64>,
    mix: Option<Mix>,
    on_error: Option<Box<dyn Fn(String)>>,
    /// The kinds of failure already reported, so a failure that repeats every frame is
    /// reported once.
    reported: Vec<&'static str>,
    /// How long the latest [`State::tick`] took, in milliseconds.
    draw_ms: f64,
}

impl State {
    fn tick(&mut self, now: f64) {
        let elapsed = self
            .last_time
            .replace(now)
            .map_or(0.0, |last| (now - last).max(0.0) / 1000.0);
        for layer in &mut self.layers {
            layer.fit();
        }
        // FFplay freezes the picture while paused.
        if !self.media.paused() && !self.media.ended() && !self.layers.is_empty() {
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
            let plan = CatchUp::new(elapsed, sample_rate);
            self.tap
                .read(plan.read_len(longest), &mut self.left, &mut self.right);
            for (end, advance) in plan.steps(self.left.len()) {
                for (layer, &len) in self.layers.iter_mut().zip(&lens) {
                    // Each layer gets the samples it asked for, up to the step's end.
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
        // A picture under the layers changes on every frame, and the window showing the
        // mix may have been resized, so the mix is drawn every time.
        if let Err(err) = self.compose() {
            self.fail("draw picture-in-picture", &err);
        }
        self.draw_ms = crate::scope::now() - now;
    }

    /// Returns the window that shows the mix, which then drives the drawing.
    fn mix_window(&self) -> Option<Window> {
        self.mix.as_ref().and_then(|m| m.window.clone())
    }

    /// Logs a failure and reports its kind once.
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

    /// Draws the picture, scaled to fit, or else the layers into the mix canvas.
    fn compose(&self) -> Result<(), JsValue> {
        let Some(mix) = &self.mix else {
            return Ok(());
        };
        let (w, h) = (
            f64::from(mix.canvas.width()),
            f64::from(mix.canvas.height()),
        );
        mix.context.set_fill_style_str("#000");
        mix.context.fill_rect(0.0, 0.0, w, h);
        if let Some(video) = &mix.picture {
            let (vw, vh) = (
                f64::from(video.video_width()),
                f64::from(video.video_height()),
            );
            if vw > 0.0 && vh > 0.0 {
                let scale = (w / vw).min(h / vh);
                let (dw, dh) = (vw * scale, vh * scale);
                mix.context
                    .draw_image_with_html_video_element_and_dw_and_dh(
                        video,
                        (w - dw) / 2.0,
                        (h - dh) / 2.0,
                        dw,
                        dh,
                    )?;
            }
            return Ok(());
        }
        for layer in self.layers.iter().filter(|l| l.frame.width() > 0) {
            mix.context
                .draw_image_with_html_canvas_element_and_dw_and_dh(&layer.canvas, 0.0, 0.0, w, h)?;
        }
        Ok(())
    }
}
