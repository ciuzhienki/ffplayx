#[cfg(feature = "web")]
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use js_sys::{Function, Promise, Reflect};
#[cfg(feature = "web")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;

#[cfg(feature = "web")]
use super::describe_js;
use super::{AbLoop, Player, format_time};
#[cfg(feature = "web")]
use crate::hooks::sleep;
use crate::i18n::t;
use crate::speed;

const VOLUME_STEP: f64 = 0.05;

/// Seek steps in seconds: ←/→ move 5 s, as in YouTube, `Bilibili`, and `mpv`, and with Shift 1 min, the long step of FFplay.
pub const SEEK_SHORT: f64 = 5.0;
pub const SEEK_LONG: f64 = 60.0;

/// The shortest A-B loop, in seconds.
const AB_LOOP_MIN: f64 = 0.5;

/// How often the A-B loop checks whether playback passed B, in milliseconds.
pub(super) const AB_LOOP_CHECK: i32 = 20;

impl Player {
    /// Moves `delta` seconds from where playback is. The desktop player starts at a key frame near there, as `mpv` and FFplay do for the arrow keys, which is quick in a video whose key frames are far apart; the browser goes there exactly.
    pub fn seek(self, delta: f64) {
        self.resume_ended();
        #[cfg(feature = "web")]
        {
            let Some(media) = self.video.peek().clone() else {
                return;
            };
            let mut target = (media.current_time() + delta).max(0.0);
            if media.duration().is_finite() {
                target = target.min(media.duration());
            }
            media.set_current_time(target);
        }
        #[cfg(feature = "desktop")]
        {
            let duration = *self.duration.peek();
            let mut target = (self.live_position() + delta).max(0.0);
            if duration.is_finite() {
                target = target.min(duration);
            }
            self.seek_engine(target, true);
        }
    }

    /// Moves playback to `target` exactly.
    pub fn seek_to(self, target: f64) {
        self.resume_ended();
        #[cfg(feature = "web")]
        if let Some(media) = self.video.peek().as_ref() {
            media.set_current_time(target);
            let mut position = self.position;
            position.set(target);
        }
        #[cfg(feature = "desktop")]
        self.seek_engine(target, false);
    }

    #[cfg(feature = "desktop")]
    fn seek_engine(mut self, target: f64, fast: bool) {
        if let Some(engine) = self.engine.peek().as_ref() {
            if fast {
                engine.seek_fast(target);
            } else {
                engine.seek(target);
            }
            self.position.set(target);
            self.wake_poll();
            self.wake_draw();
        }
    }

    /// Jumps to `fraction` (0 to 1) of the track; 1 is its end, which moves on.
    pub fn seek_fraction(self, fraction: f64) {
        #[cfg(feature = "web")]
        let duration = self
            .video
            .peek()
            .as_ref()
            .map_or(f64::NAN, |m| m.duration());
        #[cfg(feature = "desktop")]
        let duration = *self.duration.peek();
        if duration.is_finite() {
            self.seek_to(duration * fraction.clamp(0.0, 1.0));
        } else {
            self.warn(t!("this media has no known length to jump in"));
        }
    }

    /// Steps the A-B loop, as the `b` key does: the first press marks A at the current time, the second marks B and starts looping, and the third turns it off.
    pub fn cycle_ab_loop(mut self) {
        #[cfg(feature = "web")]
        let now = {
            let Some(media) = self.video.peek().clone() else {
                return;
            };
            media.current_time()
        };
        #[cfg(feature = "desktop")]
        let now = self.live_position();
        if !self.loaded() {
            self.say(t!("open something to play first"));
            return;
        }
        let current = *self.ab_loop.peek();
        match current {
            None => {
                self.ab_loop.set(Some(AbLoop {
                    start: now,
                    end: None,
                }));
                self.say(t!(
                    "A at {time}: press b again where the loop ends",
                    time = format_time(now)
                ));
            }
            Some(AbLoop { start, end: None }) => {
                let (start, end) = (start.min(now), start.max(now));
                if end - start < AB_LOOP_MIN {
                    self.warn(t!(
                        "an A-B loop needs at least {seconds} s: press b later",
                        seconds = AB_LOOP_MIN
                    ));
                    return;
                }
                self.ab_loop.set(Some(AbLoop {
                    start,
                    end: Some(end),
                }));
                self.seek_to(start);
                self.say(t!(
                    "looping {start} – {end}",
                    start = format_time(start),
                    end = format_time(end)
                ));
                #[cfg(feature = "web")]
                self.watch_ab_loop();
            }
            Some(_) => {
                self.ab_loop.set(None);
                self.say(t!("A-B loop off"));
            }
        }
    }

    /// Jumps back to A whenever playback passes B, until the loop changes.
    ///
    /// `timeupdate` comes only four times a second, which would overshoot B audibly.
    #[cfg(feature = "web")]
    fn watch_ab_loop(self) {
        let watched = *self.ab_loop.peek();
        spawn_forever(async move {
            loop {
                sleep(AB_LOOP_CHECK).await;
                let current = *self.ab_loop.peek();
                if current != watched {
                    return;
                }
                let Some(AbLoop {
                    start,
                    end: Some(end),
                }) = current
                else {
                    return;
                };
                if let Some(media) = self.video.peek().as_ref()
                    && media.current_time() >= end
                {
                    media.set_current_time(start);
                }
            }
        });
    }

    pub fn set_speed(self, rate: f64) {
        self.apply_speed(rate);
        self.say(t!("speed {rate}", rate = speed::label(*self.speed.peek())));
    }

    /// Sets the speed without a notice, for the slider, which shows the value itself.
    pub fn apply_speed(mut self, rate: f64) {
        let rate = rate.clamp(speed::MIN, speed::MAX);
        self.speed.set(rate);
        self.sync_speed();
    }

    #[cfg(feature = "web")]
    pub(super) fn sync_speed(mut self) {
        let Some(media) = self.video.peek().clone() else {
            return;
        };
        let rate = *self.speed.peek();
        // Browsers throw for rates they do not support, which web-sys setters cannot catch.
        for property in ["defaultPlaybackRate", "playbackRate"] {
            let current = Reflect::get(&media, &property.into())
                .ok()
                .and_then(|v| v.as_f64());
            if current.is_some_and(|c| speed::same(c, rate)) {
                continue;
            }
            if let Err(err) = Reflect::set(&media, &property.into(), &rate.into()) {
                self.warn(t!(
                    "this browser cannot play at {rate}: {reason}",
                    rate = speed::label(rate),
                    reason = describe_js(&err)
                ));
                self.speed.set(media.playback_rate());
                return;
            }
        }
    }

    #[cfg(feature = "desktop")]
    pub(super) fn sync_speed(self) {
        if let Some(engine) = self.engine.peek().as_ref() {
            engine.set_speed(*self.speed.peek());
        }
    }

    pub fn step_speed(self, up: bool) {
        // Copy the speed first: a guard in the condition would live through the body.
        let current = *self.speed.peek();
        if let Some(rate) = speed::step(current, up) {
            self.set_speed(rate);
        }
    }

    pub fn toggle_mute(mut self) {
        #[cfg(feature = "web")]
        if let Some(media) = self.video.peek().as_ref() {
            let muted = !media.muted();
            media.set_muted(muted);
            self.muted.set(muted);
        }
        #[cfg(feature = "desktop")]
        {
            let muted = !*self.muted.peek();
            self.muted.set(muted);
            if let Some(engine) = self.engine.peek().as_ref() {
                engine.set_muted(muted);
            }
        }
    }

    pub fn set_volume(mut self, volume: f64) {
        let volume = volume.clamp(0.0, 1.0);
        #[cfg(feature = "web")]
        if let Some(media) = self.video.peek().as_ref() {
            media.set_volume(volume);
            if volume > 0.0 && media.muted() {
                media.set_muted(false);
                self.muted.set(false);
            }
        }
        #[cfg(feature = "desktop")]
        {
            if volume > 0.0 && *self.muted.peek() {
                self.muted.set(false);
                if let Some(engine) = self.engine.peek().as_ref() {
                    engine.set_muted(false);
                }
            }
            if let Some(engine) = self.engine.peek().as_ref() {
                engine.set_volume(volume);
            }
        }
        self.volume.set(volume);
    }

    pub fn step_volume(self, up: bool) {
        // Copy the volume first: a guard in the argument would live through the call, which sets the volume.
        let current = if *self.muted.peek() {
            0.0
        } else {
            *self.volume.peek()
        };
        let next = current + if up { VOLUME_STEP } else { -VOLUME_STEP };
        self.set_volume(next);
        let shown = (*self.volume.peek() * 100.0).round();
        self.say(t!("volume {level}%", level = shown));
    }

    #[cfg(feature = "web")]
    pub fn toggle_fullscreen(self) {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let (target, method): (JsValue, &str) = if document.fullscreen_element().is_some() {
            (document.into(), "exitFullscreen")
        } else if let Some(root) = self.root.peek().as_ref() {
            (root.clone().into(), "requestFullscreen")
        } else {
            return;
        };
        // web-sys drops the promise, so a refusal would go unseen.
        let result = Reflect::get(&target, &method.into())
            .and_then(|f| f.dyn_into::<Function>())
            .and_then(|f| f.call0(&target))
            .and_then(|p| p.dyn_into::<Promise>());
        match result {
            Ok(done) => {
                spawn_forever(async move {
                    if let Err(err) = JsFuture::from(done).await {
                        self.warn(t!("full screen: {reason}", reason = describe_js(&err)));
                    }
                });
            }
            Err(err) => self.warn(t!("full screen: {reason}", reason = describe_js(&err))),
        }
    }

    #[cfg(feature = "desktop")]
    pub fn toggle_fullscreen(mut self) {
        let win = dioxus::desktop::window();
        let next = !(*self.fullscreen.peek() || win.window.fullscreen().is_some());
        set_window_fullscreen(next);
        self.fullscreen.set(next);
    }

    #[cfg(feature = "desktop")]
    pub fn exit_fullscreen(mut self) {
        set_window_fullscreen(false);
        self.fullscreen.set(false);
    }

    #[cfg(feature = "desktop")]
    /// Returns where playback is: where the engine says, unless a seek it has yet to handle put it elsewhere.
    pub(super) fn live_position(self) -> f64 {
        self.engine
            .peek()
            .as_ref()
            .and_then(|e| e.read_snapshot(|s| (s.ready && e.caught_up(s)).then_some(s.position)))
            .unwrap_or_else(|| *self.position.peek())
    }

    /// Returns the time of the frame that shows, unless a seek or a load that the engine has yet to handle changes it.
    #[cfg(feature = "desktop")]
    pub(super) fn shown_frame(self) -> Option<f64> {
        let engine = self.engine.peek();
        let engine = engine.as_ref()?;
        engine.read_snapshot(|s| s.shown.filter(|_| s.ready && engine.caught_up(s)))
    }
}

/// Whether the window was maximized when it entered full screen, as it is again once it leaves. On Windows, `tao` before 0.37.2, which `dioxus-desktop` 0.7 uses, keeps the client area of a maximized window without decorations off the taskbar even in full screen, so that the bar of controls stays where it was above a strip that nothing paints (tauri-apps/tao#1353); the window enters full screen restored instead.
#[cfg(all(feature = "desktop", windows))]
static MAXIMIZED_BEFORE_FULLSCREEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Puts the window in full screen on its monitor, or takes it out.
#[cfg(feature = "desktop")]
fn set_window_fullscreen(on: bool) {
    let win = dioxus::desktop::window();
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        if on && win.window.fullscreen().is_none() {
            let maximized = win.window.is_maximized();
            MAXIMIZED_BEFORE_FULLSCREEN.store(maximized, Relaxed);
            if maximized {
                win.window.set_maximized(false);
            }
        }
        win.set_fullscreen(on);
        if !on && MAXIMIZED_BEFORE_FULLSCREEN.swap(false, Relaxed) {
            win.window.set_maximized(true);
        }
    }
    #[cfg(not(windows))]
    win.set_fullscreen(on);
}
