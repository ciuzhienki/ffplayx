//! When [`super::Scope`] draws next: on an animation frame, a video frame, or a timer.

use crate::noted::OrNote;
use js_sys::{Function, Reflect};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlVideoElement, Window};

/// Drawing interval while the page is hidden, which matches the 20 ms columns of FFplay, as its estimate of the frame then locks to.
const BACKGROUND_INTERVAL_MS: i32 = 20;

pub(super) type FrameCallback = Closure<dyn FnMut()>;

/// How the next call comes: on the next frame of the video, or for the visuals after waiting the milliseconds given, from the window that shows them.
pub(super) enum NextPlan {
    VideoFrame(HtmlVideoElement, Option<Window>),
    Visuals(Option<Window>, u32),
}

impl super::State {
    /// Returns how to schedule the next call, or `None` to wait for an event while paused.
    pub(super) fn next_schedule(&self) -> Option<NextPlan> {
        let preferred = self.mix_window();
        if self.media.paused() || self.media.ended() {
            // The last sound may still be on its way.
            let ending = !self.stage.layers.is_empty() && self.joint.is_ending();
            return ending.then_some(NextPlan::Visuals(preferred, 0));
        }
        if !self.stage.layers.is_empty() {
            return Some(NextPlan::Visuals(preferred, self.stage.cadence.wait_ms()));
        }
        let video = self.mix.as_ref()?.picture.clone()?;
        Some(NextPlan::VideoFrame(video, preferred))
    }

    pub(super) fn mix_window(&self) -> Option<Window> {
        self.mix.as_ref().and_then(|m| m.window.clone())
    }
}

pub(super) enum Pending {
    Frame(Window, i32),
    Timer(Window, i32),
    VideoFrame(HtmlVideoElement, u32),
}

impl Pending {
    /// Returns whether the call comes on the next frame rather than after a timer.
    pub(super) fn is_immediate(&self) -> bool {
        matches!(self, Self::Frame(..) | Self::VideoFrame(..))
    }

    pub(super) fn cancel(self) {
        match self {
            Self::Frame(window, id) => {
                window
                    .cancel_animation_frame(id)
                    .or_note("cancel an animation frame");
            }
            Self::Timer(window, id) => window.clear_timeout_with_handle(id),
            Self::VideoFrame(video, id) => cancel_video_frame(&video, id),
        }
    }
}

/// Schedules `callback` like [`schedule_immediate`], but first waits `wait_ms` and then calls `arm_raf`, which requests the animation frame.
pub(super) fn schedule(
    callback: &FrameCallback,
    arm_raf: &FrameCallback,
    preferred: Option<&Window>,
    wait_ms: u32,
) -> Result<Pending, JsValue> {
    let target = target_window(preferred)?;
    if wait_ms > 0 && is_visible(&target) {
        set_timer(target, arm_raf, wait_ms as i32)
    } else {
        schedule_immediate(callback, preferred)
    }
}

/// Schedules `callback` on the next animation frame of `preferred` or else of the page, or on a timer while both are hidden.
///
/// Prefer a visible picture-in-picture window. While both windows are hidden, the scope only asks for timers until the background drawing deadline.
pub(super) fn schedule_immediate(
    callback: &FrameCallback,
    preferred: Option<&Window>,
) -> Result<Pending, JsValue> {
    let target = target_window(preferred)?;
    if is_visible(&target) {
        target
            .request_animation_frame(callback.as_ref().unchecked_ref())
            .map(|id| Pending::Frame(target, id))
    } else {
        set_timer(target, callback, BACKGROUND_INTERVAL_MS)
    }
}

fn set_timer(window: Window, callback: &FrameCallback, ms: i32) -> Result<Pending, JsValue> {
    window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            ms,
        )
        .map(|id| Pending::Timer(window, id))
}

/// Schedules `callback` for the next frame of `video`, or returns `None` if the browser lacks `requestVideoFrameCallback` or would not call it because the page is hidden.
pub(super) fn schedule_video_frame(
    video: &HtmlVideoElement,
    callback: &FrameCallback,
) -> Option<Pending> {
    if video.owner_document().is_none_or(|d| d.hidden()) {
        return None;
    }
    let func = Reflect::get(video, &"requestVideoFrameCallback".into())
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let id = func.call1(video, callback.as_ref()).ok()?.as_f64()?.round() as u32;
    Some(Pending::VideoFrame(video.clone(), id))
}

fn cancel_video_frame(video: &HtmlVideoElement, id: u32) {
    if let Ok(func) = Reflect::get(video, &"cancelVideoFrameCallback".into())
        .and_then(|v| v.dyn_into::<Function>())
    {
        func.call1(video, &JsValue::from(id))
            .or_note("cancel a video frame callback");
    }
}

pub(super) fn is_visible(window: &Window) -> bool {
    window.document().is_some_and(|d| !d.hidden())
}

fn target_window(preferred: Option<&Window>) -> Result<Window, JsValue> {
    if let Some(window) = preferred.filter(|w| is_visible(w)) {
        return Ok(window.clone());
    }
    web_sys::window().ok_or_else(|| JsValue::from_str("no window"))
}
