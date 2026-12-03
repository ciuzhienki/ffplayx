//! Small helpers for the UI: waiting, monotonic time, random numbers for shuffling,
//! fullscreen tracking, and checking whether the pointer is over a panel.

use dioxus::prelude::*;

use crate::page;
#[cfg(feature = "web")]
use ffplayx::noted::OrNote;
#[cfg(feature = "web")]
use wasm_bindgen::JsCast;
#[cfg(feature = "web")]
use wasm_bindgen::prelude::Closure;
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;

/// Returns whether the mouse is over a panel.
///
/// It asks the page each time: a panel that closes under the mouse never gets a
/// `mouseleave` event, so a flag set by events could stay on.
pub async fn hovering_panel() -> bool {
    const HOVERED: &str =
        ".top:hover, .bar:hover, .panel:hover, .panel[data-dragging=\"1\"], .lock:hover";
    #[cfg(feature = "web")]
    {
        web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.query_selector(HOVERED).ok().flatten())
            .is_some()
    }
    #[cfg(feature = "desktop")]
    {
        document::eval(&format!("return !!document.querySelector({HOVERED:?})"))
            .join::<bool>()
            .await
            .unwrap_or(false)
    }
}

/// Calls `wake` when the pointer moves, throttled to avoid flooding high-rate `mousemove` events
/// while still waking immediately when the player is idle.
pub fn use_activity_wake(mut wake: impl FnMut() + Copy + 'static) {
    use_future(move || async move {
        let mut moves = page::listen("watchActivity", &[]);
        while moves.next().await.is_some() {
            wake();
        }
    });
}

/// Waits `ms` milliseconds.
#[cfg(feature = "web")]
pub async fn sleep(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            window
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
                .or_note("set a timer");
        }
    });
    JsFuture::from(promise).await.or_note("wait for a timer");
}

/// Waits `ms` milliseconds.
#[cfg(feature = "desktop")]
pub async fn sleep(ms: i32) {
    tokio::time::sleep(std::time::Duration::from_millis(ms.max(0) as u64)).await;
}

/// Returns a monotonic timestamp in milliseconds for idle tracking.
#[cfg(feature = "web")]
pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// Returns a monotonic timestamp in milliseconds for idle tracking.
#[cfg(feature = "desktop")]
pub fn now_ms() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// Returns a pseudo-random number in `[0, 1)` for playlist shuffling.
#[cfg(feature = "web")]
pub fn random() -> f64 {
    js_sys::Math::random()
}

/// Returns a pseudo-random number in `[0, 1)` for playlist shuffling.
#[cfg(feature = "desktop")]
pub fn random() -> f64 {
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};
    thread_local! {
        static STATE: Cell<u64> = Cell::new({
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0x9e37_79b9_7f4a_7c15, |d| d.as_nanos() as u64);
            nanos | 1
        });
    }
    let next = STATE.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        x
    });
    // Use the upper 53 bits to match IEEE-754 double precision in [0, 1).
    ((next >> 11) as f64) / ((1u64 << 53) as f64)
}

/// Keeps `fullscreen` in step with the document, which also leaves full screen on Esc.
#[cfg(feature = "web")]
pub fn use_fullscreen_tracking(mut fullscreen: Signal<bool>) {
    use_document_listener("fullscreenchange", false, move |_: web_sys::Event| {
        let document = web_sys::window().and_then(|w| w.document());
        fullscreen.set(document.is_some_and(|d| d.fullscreen_element().is_some()));
    });
}

/// Keeps `fullscreen` and `maximized` in step with the native window state.
#[cfg(feature = "desktop")]
pub fn use_window_state_tracking(fullscreen: Signal<bool>, maximized: Signal<bool>) {
    use dioxus::desktop::tao::event::{Event, WindowEvent};
    use dioxus::desktop::use_wry_event_handler;

    fn sync(mut fullscreen: Signal<bool>, mut maximized: Signal<bool>) {
        let win = dioxus::desktop::window();
        let fs = win.window.fullscreen().is_some();
        if *fullscreen.peek() != fs {
            fullscreen.set(fs);
        }
        let max = win.window.is_maximized();
        if *maximized.peek() != max {
            maximized.set(max);
        }
    }

    use_hook(move || sync(fullscreen, maximized));

    use_wry_event_handler(move |event, _| {
        if matches!(
            event,
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::Moved(_) | WindowEvent::Focused(_),
                ..
            }
        ) {
            sync(fullscreen, maximized);
        }
    });
}

/// Calls `handler` for each `name` event on the document while the component lives; the
/// handler of the first render is kept. With `capture`, it runs before every handler of the
/// page, and can stop the event from reaching them.
#[cfg(feature = "web")]
pub fn use_document_listener<E: JsCast + 'static>(
    name: &'static str,
    capture: bool,
    handler: impl FnMut(E) + 'static,
) {
    let document = || web_sys::window().and_then(|w| w.document());
    let listener = use_hook(move || {
        let mut handler = handler;
        let closure = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            handler(event.unchecked_into());
        });
        if let Some(document) = document() {
            document
                .add_event_listener_with_callback_and_bool(
                    name,
                    closure.as_ref().unchecked_ref(),
                    capture,
                )
                .or_note("listen to the document");
        }
        std::rc::Rc::new(closure)
    });
    use_drop(move || {
        if let Some(document) = document() {
            document
                .remove_event_listener_with_callback_and_bool(
                    name,
                    listener.as_ref().as_ref().unchecked_ref(),
                    capture,
                )
                .or_note("stop listening to the document");
        }
    });
}
