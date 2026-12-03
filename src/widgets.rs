//! Controls the bars, the playlist, and the rest of the page share: icon buttons, the
//! wrapper that opens a menu on hover, popups that stay inside the window, scrolling titles,
//! and file buttons.

use std::sync::atomic::{AtomicU64, Ordering};

use dioxus::html::FileData;
use dioxus::prelude::*;

use crate::icons::{Icon, Svg};
use crate::page;
use crate::player::{Menu, Player};

/// The least room a popup keeps from the window edges, in CSS pixels.
const POPUP_MARGIN: f64 = 8.0;

/// Scroll speed of a long title in CSS pixels per second.
const MARQUEE_SPEED: f64 = 40.0;

/// Gap between repetitions of a continuously scrolling title, matching `controls.css`.
const MARQUEE_GAP: f64 = 48.0;

fn next_dom_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Stops a click from moving focus to a button, so keys keep going to the player and
/// Space never presses the button that was clicked last.
pub fn keep_focus(event: MouseEvent) {
    event.prevent_default();
}

/// Returns the style that fills a slider's track up to `fraction` (0 to 1).
pub fn fill(fraction: f64) -> String {
    let percent = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0) * 100.0
    } else {
        0.0
    };
    format!("--fill: {percent:.3}%")
}

/// A square button that shows only an icon; `label` is its accessible name and `keys` its
/// shortcut, and `menu` is the menu it opens.
#[component]
pub fn IconButton(
    icon: Icon,
    label: String,
    onclick: EventHandler<MouseEvent>,
    #[props(default)] class: Option<String>,
    #[props(default)] keys: Option<String>,
    #[props(default)] menu: Option<Menu>,
    #[props(default)] disabled: bool,
    // Whether a toggle is on, for `aria-pressed`; none for a button that is no toggle.
    #[props(default)] pressed: Option<bool>,
    // Whether to show it on for a state that the label tells, as the mode of Repeat does;
    // `aria-pressed` would say it twice.
    #[props(default)] lit: bool,
) -> Element {
    let player = use_context::<Player>();
    let expanded = menu.map(|m| (player.menu)() == Some(m));
    let extra = class.unwrap_or_default();
    rsx! {
        button {
            class: "icon-button {extra}",
            disabled,
            "aria-pressed": pressed.map(|p| p.to_string()),
            "data-lit": lit.then_some("true"),
            "aria-label": "{label}",
            "aria-keyshortcuts": keys,
            "aria-haspopup": menu.map(|_| "true"),
            "aria-expanded": expanded.map(|e| e.to_string()),
            onmousedown: keep_focus,
            onclick: move |event| onclick.call(event),
            Svg { icon }
        }
    }
}

/// Wraps a button and the menu it opens, so the menu opens while the mouse is on either.
#[component]
pub fn MenuAnchor(menu: Menu, children: Element) -> Element {
    let player = use_context::<Player>();
    rsx! {
        div {
            class: "anchor",
            onmouseenter: move |_| player.hover_menu(menu),
            onmouseleave: move |_| player.leave_menu(menu),
            {children}
        }
    }
}

/// A menu or panel centered on the button it belongs to, moved in as far as needed to stay
/// inside the window. It opens upward, or `down`.
#[component]
pub fn Popup(
    #[props(default)] class: String,
    #[props(default)] down: bool,
    #[props(default = "menu".to_string())] role: String,
    #[props(default)] label: Option<String>,
    /// Whether the content may be taller than the window, so that the keyboard can focus
    /// the popup to scroll it.
    #[props(default)]
    scrolls: bool,
    children: Element,
) -> Element {
    let dom_id = use_hook(next_dom_id);
    rsx! {
        div {
            id: "ffplayx-popup-{dom_id}",
            class: "popup measuring {class}",
            class: if down { "down" },
            role,
            "aria-label": label,
            tabindex: if scrolls { "0" },
            onmounted: move |_| {
                // Measure and apply `--nudge` in one DOM turn and track resizes via
                // `ResizeObserver` on both web and desktop.
                page::call(
                    "nudgePopup",
                    &[format!("ffplayx-popup-{dom_id}").into(), POPUP_MARGIN.into()],
                );
            },
            {children}
        }
    }
}

/// One line of text that scrolls continuously in one direction when wider than its container.
#[component]
pub fn Marquee(#[props(default)] class: String, text: String) -> Element {
    let dom_id = use_hook(next_dom_id);
    rsx! {
        div {
            id: "ffplayx-marquee-{dom_id}",
            class: "marquee {class}",
            onmounted: move |_| {
                // Observe size changes directly in the DOM so toggling scroll never lags behind
                // window resizing or resets an already-running scroll animation.
                page::call(
                    "watchMarquee",
                    &[
                        format!("ffplayx-marquee-{dom_id}").into(),
                        MARQUEE_GAP.into(),
                        MARQUEE_SPEED.into(),
                    ],
                );
            },
            span { class: "marquee-track", "data-text": "{text}",
                span { class: "marquee-item", "{text}" }
            }
        }
    }
}

/// A button with an icon and text that opens a file picker.
#[component]
pub fn FileButton(
    icon: Icon,
    text: String,
    onfiles: EventHandler<Vec<FileData>>,
    #[props(default)] accept: Option<String>,
    #[props(default)] directory: bool,
) -> Element {
    rsx! {
        label { class: "text-button", onmousedown: keep_focus,
            Svg { icon }
            span { "{text}" }
            input {
                r#type: "file",
                multiple: true,
                directory,
                accept,
                onchange: move |event| onfiles.call(event.files()),
            }
        }
    }
}
