//! Picture-in-picture in a window of the player's own (the Document Picture-in-Picture API,
//! in Chromium and in recent Firefox), with its own controls: speed, play or pause, and full
//! screen.
//!
//! The window shows a canvas that the scope fills on every frame with the video's picture
//! or the visuals, as the page shows them; the page's stage turns black meanwhile.
//! The media element stays in the page: `dioxus` handles its events from the page's
//! document, and moving the element into another document would cut them off.
//!
//! Browsers without the API get no button; the browser's own picture-in-picture for videos
//! has the browser's controls.

use std::cell::RefCell;
use std::rc::Rc;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use js_sys::{Function, Object, Promise, Reflect};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Document, Element, Event, EventTarget, HtmlCanvasElement, KeyboardEvent, TextTrackMode, Window,
};

use crate::i18n::{self, t};
use crate::icons::Icon;
use crate::player::{Message, Player, describe_js};
use crate::{keys, speed};
use ffplayx::noted::OrNote;

/// The width the window asks for, in CSS pixels; the height follows the picture.
const WIDTH: f64 = 480.0;

/// The window's style sheet; the page's own does not reach its document.
const STYLE: &str = include_str!("pip.css");

/// How often the window, or the page over its visuals, copies the subtitle text that shows,
/// in milliseconds.
pub const CAPTION_POLL_MS: i32 = 200;

type Listener = Closure<dyn FnMut(Event)>;

/// An open picture-in-picture window and the parts the player updates.
pub struct PipWindow {
    window: Window,
    root: Element,
    canvas: HtmlCanvasElement,
    play: Element,
    speed: Element,
    alert: Element,
    /// The notice id and the error that `alert` shows, so an update that changes neither
    /// does not restart the notice's fade.
    shown: RefCell<Option<(Option<u32>, Option<Message>)>>,
    listeners: Vec<(EventTarget, &'static str, Listener)>,
    captions: (i32, Closure<dyn FnMut()>),
}

impl PipWindow {
    /// Closes the window; its `pagehide` handler then puts the page back.
    pub fn close(&self) {
        self.window
            .close()
            .or_note("close the picture-in-picture window");
    }
}

impl Drop for PipWindow {
    fn drop(&mut self) {
        for (target, name, listener) in &self.listeners {
            target
                .remove_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
                .or_note("stop listening in the picture-in-picture window");
        }
        self.window.clear_interval_with_handle(self.captions.0);
    }
}

/// Returns `documentPictureInPicture` where the browser has it.
fn api() -> Option<JsValue> {
    let window: JsValue = web_sys::window()?.into();
    let api = Reflect::get(&window, &"documentPictureInPicture".into()).ok()?;
    (!api.is_undefined() && !api.is_null()).then_some(api)
}

/// Returns whether the browser can open a picture-in-picture window with the player's own
/// controls.
pub fn supported() -> bool {
    api().is_some()
}

/// Runs `task` from a zero-delay timer, outside the event handler that asked for it.
///
/// Opening or closing a window makes Firefox dispatch other events to the page at once. If
/// that happens inside a `dioxus` handler, `dioxus` handles them inside it and may re-render
/// the button whose handler is still running, which panics with "RefCell already
/// borrowed". The user activation that opening a window needs outlasts the delay.
fn defer(task: impl FnOnce() + 'static) -> Result<(), JsValue> {
    let callback = Closure::once_into_js(task);
    web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window"))?
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 0)
        .map(drop)
}

impl Player {
    /// Opens the picture-in-picture window, or closes it; call it from a click or a key.
    pub fn toggle_pip(self) {
        if let Err(err) = defer(move || self.toggle_pip_now()) {
            self.warn(t!(
                "picture-in-picture: {reason}",
                reason = describe_js(&err)
            ));
        }
    }

    fn toggle_pip_now(mut self) {
        // Bound first: closing may run the handler that forgets the window at once.
        let open = self.pip_window.peek().clone();
        if let Some(open) = open {
            open.close();
            return;
        }
        // Asking again while a window opens would close it as the next one opens, and the
        // first one's close would then be taken for the second's.
        if *self.pip_opening.peek() {
            return;
        }
        let Some(api) = api() else {
            self.warn(t!(
                "this browser cannot open picture-in-picture windows for pages"
            ));
            return;
        };
        if !self.loaded() {
            self.say(t!("open something to play first"));
            return;
        }
        let (width, height) = self
            .video
            .peek()
            .as_ref()
            .filter(|v| *self.has_picture.peek() && v.video_width() > 0)
            .map_or((16.0, 9.0), |v| {
                (f64::from(v.video_width()), f64::from(v.video_height()))
            });
        let options = Object::new();
        Reflect::set(&options, &"width".into(), &WIDTH.into()).or_note("set the window's width");
        Reflect::set(
            &options,
            &"height".into(),
            &(WIDTH * height / width).round().clamp(120.0, 720.0).into(),
        )
        .or_note("set the window's height");
        let opening = Reflect::get(&api, &"requestWindow".into())
            .and_then(|f| f.dyn_into::<Function>())
            .and_then(|f| f.call1(&api, &options))
            .and_then(|p| p.dyn_into::<Promise>());
        match opening {
            Ok(opening) => {
                self.pip_opening.set(true);
                spawn_forever(async move {
                    let opened = JsFuture::from(opening).await;
                    self.pip_opening.set(false);
                    match opened {
                        // The window belongs to another realm, so it fails `instanceof`.
                        Ok(window) => self.open_pip(window.unchecked_into()),
                        Err(err) => self.warn(t!(
                            "picture-in-picture: {reason}",
                            reason = describe_js(&err)
                        )),
                    }
                });
            }
            Err(err) => self.warn(t!(
                "picture-in-picture: {reason}",
                reason = describe_js(&err)
            )),
        }
    }

    fn open_pip(mut self, window: Window) {
        let opened = build(self, &window).and_then(|pip| {
            self.mix_into(pip.canvas.clone())
                .map_err(|err| JsValue::from_str(&err))?;
            Ok(pip)
        });
        match opened {
            Ok(pip) => {
                self.pip_window.set(Some(Rc::new(pip)));
                self.pip.set(true);
                self.update_pip();
            }
            Err(err) => {
                window
                    .close()
                    .or_note("close the picture-in-picture window");
                self.warn(t!(
                    "picture-in-picture: {reason}",
                    reason = describe_js(&err)
                ));
            }
        }
    }

    /// Puts the page back after `window` closed, if it is the open one.
    fn closed_pip(mut self, window: &Window) {
        let open = self
            .pip_window
            .peek()
            .as_ref()
            .is_some_and(|pip| pip.window == *window);
        if !open {
            return;
        }
        self.stop_mix();
        self.pip.set(false);
        // This runs in one of the window's listeners, which must not be dropped while it
        // runs, so the window is dropped afterwards.
        spawn_forever(async move {
            self.pip_window.set(None);
        });
    }

    /// Shows the play state and the speed in the window.
    pub fn update_pip(self) {
        let Some(pip) = self.pip_window.peek().clone() else {
            return;
        };
        let paused = *self.paused.peek();
        let (icon, label) = if paused {
            (Icon::Play, t!("Play"))
        } else {
            (Icon::Pause, t!("Pause"))
        };
        pip.play.set_inner_html(&icon.svg());
        pip.play
            .set_attribute("aria-label", label)
            .or_note("label the play button");
        let rate = speed::label(*self.speed.peek());
        pip.speed.set_text_content(Some(&rate));
        pip.speed
            .set_attribute("aria-label", &t!("Speed: {rate}", rate))
            .or_note("label the speed button");
        pip.root
            .set_class_name(if paused { "pip paused" } else { "pip" });

        // The page is out of sight, so the window shows its notices and errors too.
        let notice = self.notice.peek().clone();
        let message = self.message.peek().clone();
        let shown = (notice.as_ref().map(|n| n.id), message.clone());
        if pip.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        *pip.shown.borrow_mut() = Some(shown);
        pip.alert.set_inner_html("");
        let Some(document) = pip.window.document() else {
            return;
        };
        let lines = [
            message.map(|m| (if m.error { "message error" } else { "message" }, m.text)),
            notice.map(|n| (if n.warning { "warning" } else { "notice" }, n.text)),
        ];
        for (class, text) in lines.into_iter().flatten() {
            if let Ok(line) = document.create_element("div") {
                line.set_class_name(class);
                line.set_text_content(Some(&text));
                pip.alert
                    .append_child(&line)
                    .or_note("show an alert in the picture-in-picture window");
            }
        }
    }
}

/// Returns the text of the subtitle cues that show now, one per line, without markup.
pub fn shown_captions(player: Player) -> String {
    let Some(tracks) = player.video.peek().as_ref().and_then(|v| v.text_tracks()) else {
        return String::new();
    };
    let mut lines = Vec::new();
    for track in (0..tracks.length()).filter_map(|i| tracks.get(i)) {
        if track.mode() != TextTrackMode::Showing {
            continue;
        }
        // web-sys has the cue list only behind more features; the fields are plain.
        let Ok(cues) = Reflect::get(&track, &"activeCues".into()) else {
            continue;
        };
        let count = Reflect::get(&cues, &"length".into())
            .ok()
            .and_then(|n| n.as_f64())
            .unwrap_or(0.0) as u32;
        for i in 0..count {
            let text = Reflect::get_u32(&cues, i)
                .and_then(|cue| Reflect::get(&cue, &"text".into()))
                .ok()
                .and_then(|t| t.as_string());
            if let Some(text) = text {
                lines.push(strip_markup(&text));
            }
        }
    }
    lines.join("\n")
}

/// Removes WebVTT tags such as `<i>` and decodes the entities that cues use.
fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

/// Fills the new window with the canvas and the controls.
fn build(player: Player, window: &Window) -> Result<PipWindow, JsValue> {
    let document: Document = window
        .document()
        .ok_or_else(|| JsValue::from_str("the window has no document"))?;
    document.set_title("FFplayx");
    if let Some(root) = document.document_element() {
        root.set_attribute("lang", i18n::lang())?;
    }
    let style = document.create_element("style")?;
    style.set_text_content(Some(STYLE));
    document
        .head()
        .ok_or_else(|| JsValue::from_str("the window has no head"))?
        .append_child(&style)?;

    let element = |tag: &str, class: &str| -> Result<Element, JsValue> {
        let element = document.create_element(tag)?;
        element.set_class_name(class);
        Ok(element)
    };
    let root = element("div", "pip paused")?;
    // Elements of another window fail `instanceof` against this window's classes.
    let canvas: HtmlCanvasElement = element("canvas", "")?.unchecked_into();
    let controls = element("div", "controls")?;
    let speed = element("button", "speed")?;
    let play = element("button", "play")?;
    let full = element("button", "full")?;
    full.set_inner_html(&Icon::Maximize.svg());
    full.set_attribute("aria-label", t!("Back to the player in full screen"))
        .or_note("label the full-screen button");
    for button in [&speed, &play, &full] {
        controls.append_child(button)?;
    }
    let caption = element("div", "caption")?;
    let alert = element("div", "alert")?;
    alert
        .set_attribute("role", "status")
        .or_note("make the alert a status");
    for part in [&canvas.clone().into(), &caption, &controls, &alert] {
        root.append_child(part)?;
    }
    document
        .body()
        .ok_or_else(|| JsValue::from_str("the window has no body"))?
        .append_child(&root)?;
    fit(window, &canvas);

    let mut listeners: Vec<(EventTarget, &'static str, Listener)> = Vec::new();
    let mut listen = |target: &EventTarget,
                      name: &'static str,
                      handler: Box<dyn FnMut(Event)>|
     -> Result<(), JsValue> {
        let listener = Closure::wrap(handler);
        target.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())?;
        listeners.push((target.clone(), name, listener));
        Ok(())
    };
    listen(&canvas, "click", Box::new(move |_| player.toggle_pause()))?;
    // Only the line that stays takes clicks; the others let them through.
    listen(&alert, "click", Box::new(move |_| player.dismiss_message()))?;
    listen(&play, "click", Box::new(move |_| player.toggle_pause()))?;
    listen(
        &speed,
        "click",
        Box::new(move |_| {
            let current = *player.speed.peek();
            player.apply_speed(speed::next_preset(current));
        }),
    )?;
    listen(
        &full,
        "click",
        Box::new(move |_| {
            // A click in this window counts as one in the page, which may then focus its
            // tab and enter full screen; this window itself cannot.
            if let Some(page) = web_sys::window() {
                page.focus().or_note("focus the page");
            }
            if !*player.fullscreen.peek() {
                player.toggle_fullscreen();
            }
            let pip = player.pip_window.peek().clone();
            if let Some(pip) = pip
                && defer(move || pip.close()).is_err()
            {
                player.warn(t!("cannot close the picture-in-picture window"));
            }
        }),
    )?;
    listen(
        &document,
        "keydown",
        Box::new(move |event| {
            let event: KeyboardEvent = event.unchecked_into();
            if let Some(press) = keys::KeyPress::from_web(&event)
                && keys::handle(player, &press)
            {
                event.prevent_default();
            }
        }),
    )?;
    let (resized_window, resized_canvas) = (window.clone(), canvas.clone());
    listen(
        window,
        "resize",
        Box::new(move |_| fit(&resized_window, &resized_canvas)),
    )?;
    let closed = window.clone();
    listen(
        window,
        "pagehide",
        Box::new(move |_| player.closed_pip(&closed)),
    )?;

    // Text tracks report cue changes only per track, and tracks come and go with each file,
    // so the window looks at what shows a few times a second; that costs next to nothing.
    let copy_captions = Closure::<dyn FnMut()>::new(move || {
        let text = shown_captions(player);
        if caption.text_content().unwrap_or_default() != text {
            caption.set_text_content(Some(&text));
        }
    });
    let interval = window.set_interval_with_callback_and_timeout_and_arguments_0(
        copy_captions.as_ref().unchecked_ref(),
        CAPTION_POLL_MS,
    )?;

    Ok(PipWindow {
        window: window.clone(),
        root,
        canvas,
        play,
        speed,
        alert,
        shown: RefCell::new(None),
        listeners,
        captions: (interval, copy_captions),
    })
}

/// Sizes the canvas to the window in device pixels, so the picture stays sharp.
fn fit(window: &Window, canvas: &HtmlCanvasElement) {
    let scale = window.device_pixel_ratio();
    let size = |value: Result<JsValue, JsValue>| {
        let css = value.ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
        (css * scale).round().max(1.0) as u32
    };
    canvas.set_width(size(window.inner_width()));
    canvas.set_height(size(window.inner_height()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_lose_their_markup() {
        assert_eq!(
            strip_markup("<i>Hello</i> <c.yellow>world</c> &lt;3 &amp; more"),
            "Hello world <3 & more"
        );
        assert_eq!(strip_markup("a > b"), "a > b");
    }
}
