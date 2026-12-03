//! The panels over the stage: the title bar on top and the control bar at the bottom,
//! with their menus.
//!
//! Buttons show no tooltips; each has an accessible name and names its shortcut with
//! `aria-keyshortcuts`, and the help panel lists every shortcut. A button that opens a menu
//! opens it on hover or on a click; a click pins it open.

mod add;
mod menus;
mod top;

use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use dioxus::web::WebEventExt;
#[cfg(feature = "web")]
use wasm_bindgen::JsCast;

use crate::i18n::t;
use crate::icons::Icon;
use crate::page;
#[cfg(feature = "web")]
use crate::pip;
use crate::player::{Menu, Player, Step, format_time};
use crate::playlist::Repeat;
use crate::widgets::{IconButton, MenuAnchor, fill, keep_focus};
use crate::{keys, speed};
use menus::{CaptionMenu, SpeedPopup, VisualMenu};

pub use add::{AddMenu, UrlDialog};
pub use top::TopBar;

#[component]
pub fn Bar() -> Element {
    let player = use_context::<Player>();
    #[cfg(feature = "web")]
    let pip_supported = use_hook(pip::supported);
    // iPhone browsers let pages take the full screen only for a video's own player.
    #[cfg(feature = "web")]
    let fullscreen_supported = use_hook(|| {
        web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| d.fullscreen_enabled())
    });
    #[cfg(feature = "desktop")]
    let fullscreen_supported = true;

    let loaded = player.loaded();
    let (shuffle, repeat) = {
        let list = player.playlist.read();
        (list.shuffle(), list.repeat())
    };
    let volume = if (player.muted)() {
        0.0
    } else {
        (player.volume)()
    };
    let menu = (player.menu)();

    rsx! {
        div {
            class: "bar",
            onmounted: move |_| {
                // Delegate thumb proximity and active-drag highlight for every `.slider-box`
                // (timeline, volume, and speed popup) without Rust roundtrips on `pointermove`.
                page::call("watchSliders", &[]);
            },
            Timeline {}
            div { class: "controls",
                div { class: "group",
                    IconButton {
                        icon: Icon::SkipBack,
                        label: t!("Previous"),
                        keys: "PageUp",
                        disabled: !loaded,
                        onclick: move |_| player.go(Step::Previous),
                    }
                    IconButton {
                        icon: if (player.paused)() { Icon::Play } else { Icon::Pause },
                        label: if (player.paused)() { t!("Play") } else { t!("Pause") },
                        keys: keys::PLAY.aria,
                        disabled: !loaded,
                        onclick: move |_| player.toggle_pause(),
                    }
                    IconButton {
                        icon: Icon::SkipForward,
                        label: t!("Next"),
                        keys: "PageDown",
                        disabled: !loaded,
                        onclick: move |_| player.go(Step::Next),
                    }
                    div { class: "volume",
                        IconButton {
                            icon: if volume == 0.0 { Icon::VolumeOff } else { Icon::Volume },
                            label: t!("Mute"),
                            keys: keys::MUTE.aria,
                            pressed: (player.muted)(),
                            onclick: move |_| player.toggle_mute(),
                        }
                        div { class: "slider-box volume-slider",
                            input {
                                class: "slider",
                                r#type: "range",
                                min: 0,
                                max: 1,
                                step: "any",
                                value: volume,
                                style: fill(volume),
                                "aria-label": t!("Volume"),
                                "aria-keyshortcuts": keys::VOLUME.aria,
                                oninput: move |event| {
                                    if let Ok(volume) = event.value().parse::<f64>() {
                                        player.set_volume(volume);
                                    }
                                },
                            }
                            div {
                                class: "slider-thumb",
                                style: format!("--pos: {:.3}%", volume.clamp(0.0, 1.0) * 100.0),
                                "aria-hidden": "true",
                            }
                        }
                    }
                    TimeReadout {}
                }
                div { class: "group",
                    IconButton {
                        icon: Icon::Shuffle,
                        label: t!("Shuffle"),
                        keys: keys::SHUFFLE.aria,
                        pressed: shuffle,
                        disabled: !loaded,
                        onclick: move |_| player.toggle_shuffle(),
                    }
                    IconButton {
                        icon: if repeat == Repeat::One { Icon::Repeat1 } else { Icon::Repeat },
                        label: match repeat {
                            Repeat::Off => t!("Repeat: off"),
                            Repeat::All => t!("Repeat: loop all"),
                            Repeat::One => t!("Repeat: one track"),
                        },
                        keys: keys::REPEAT.aria,
                        lit: repeat != Repeat::Off,
                        disabled: !loaded,
                        onclick: move |_| player.set_repeat(repeat.cycle()),
                    }
                    MenuAnchor { menu: Menu::Speed,
                        button {
                            class: "icon-button speed",
                            // The name holds the speed that the button shows (WCAG 2.5.3).
                            "aria-label": t!("Speed: {rate}", rate = speed::label((player.speed)())),
                            "aria-keyshortcuts": "{keys::SPEED.aria} {keys::SPEED_RESET.aria}",
                            "aria-haspopup": "true",
                            "aria-expanded": "{menu == Some(Menu::Speed)}",
                            onmousedown: keep_focus,
                            onclick: move |_| player.click_menu(Menu::Speed),
                            "{speed::label((player.speed)())}"
                        }
                        if menu == Some(Menu::Speed) {
                            SpeedPopup {}
                        }
                    }
                    MenuAnchor { menu: Menu::Captions,
                        IconButton {
                            icon: if (player.caption)().is_some() { Icon::Captions } else { Icon::CaptionsOff },
                            label: t!("Subtitles"),
                            keys: keys::SUBTITLES.aria,
                            menu: Menu::Captions,
                            disabled: !loaded,
                            onclick: move |_| player.click_menu(Menu::Captions),
                        }
                        if menu == Some(Menu::Captions) {
                            CaptionMenu {}
                        }
                    }
                    MenuAnchor { menu: Menu::Visuals,
                        IconButton {
                            icon: Icon::AudioWaveform,
                            label: t!("Visuals"),
                            menu: Menu::Visuals,
                            onclick: move |_| player.click_menu(Menu::Visuals),
                        }
                        if menu == Some(Menu::Visuals) {
                            VisualMenu {}
                        }
                    }
                    // Browsers without Document Picture-in-Picture get no button.
                    {
                        #[cfg(feature = "web")]
                        {
                            if pip_supported {
                                rsx! {
                                    IconButton {
                                        icon: Icon::PictureInPicture,
                                        label: t!("Picture-in-picture"),
                                        keys: keys::PIP.aria,
                                        pressed: (player.pip)(),
                                        disabled: !loaded,
                                        onclick: move |_| player.toggle_pip(),
                                    }
                                }
                            } else {
                                rsx! {}
                            }
                        }
                        #[cfg(feature = "desktop")]
                        rsx! {}
                    }
                    if fullscreen_supported {
                        IconButton {
                            icon: if (player.fullscreen)() { Icon::Minimize } else { Icon::Maximize },
                            label: t!("Full screen"),
                            keys: keys::FULL_SCREEN.aria,
                            pressed: (player.fullscreen)(),
                            onclick: move |_| player.toggle_fullscreen(),
                        }
                    }
                }
            }
        }
    }
}

/// The playback timeline slider, isolated so position ticks never re-render the rest of [`Bar`].
#[component]
fn Timeline() -> Element {
    let mut player = use_context::<Player>();
    let mut dragging_bar = use_signal(|| false);
    let mut scrub_cancelled = use_signal(|| false);
    #[cfg(feature = "web")]
    let mut preview_video = use_signal(|| None::<web_sys::HtmlVideoElement>);

    #[cfg(feature = "web")]
    use_effect(move || {
        let target = (player.scrubbing)();
        let has_pic = (player.has_picture)();
        if let (Some(target), true, Some(preview)) =
            (target, has_pic, preview_video.peek().as_ref())
        {
            if let Some(main) = player.video.peek().as_ref() {
                let src = main.current_src();
                if !src.is_empty() && preview.get_attribute("src").as_deref() != Some(&src) {
                    preview.set_src(&src);
                }
            }
            if (preview.current_time() - target).abs() > 0.15 {
                preview.set_current_time(target);
            }
        }
    });

    // Shared drag-cancel (right-click) and release-commit bridge across web and desktop.
    use_future(move || async move {
        let mut messages = page::listen("watchScrub", &[]);
        while let Some(msg) = messages.next().await {
            match msg.as_str() {
                "cancel" => {
                    scrub_cancelled.set(true);
                    dragging_bar.set(false);
                    player.scrubbing.set(None);
                }
                "commit" => {
                    let target = player.scrubbing.take();
                    let was_cancelled = *scrub_cancelled.peek();
                    dragging_bar.set(false);
                    if !was_cancelled && let Some(t) = target {
                        player.seek_to(t);
                    }
                }
                _ => {}
            }
        }
    });

    let duration = (player.duration)();
    let scrub_target = (player.scrubbing)();
    let shown_position = scrub_target.unwrap_or_else(|| (player.position)());
    let has_picture = (player.has_picture)();

    // The A-B loop as a share of the track: from A to B, or a mark at A until B is set.
    let ab_loop = (player.ab_loop)()
        .filter(|_| duration.is_finite() && duration > 0.0)
        .map(|l| {
            let start = l.start / duration * 100.0;
            let width = l.end.map_or(0.0, |end| (end - l.start) / duration * 100.0);
            format!("left: {start:.3}%; width: {width:.3}%")
        });

    let scrub_preview = scrub_target.filter(|_| duration.is_finite() && duration > 0.0);
    let has_duration = duration.is_finite() && duration > 0.0;
    let fill_pct = if has_duration {
        (shown_position / duration).clamp(0.0, 1.0) * 100.0
    } else {
        0.0
    };

    rsx! {
        div {
            class: "timeline slider-box",
            class: if scrub_target.is_some() { "scrubbing" },
            if let Some(target) = scrub_preview {
                {
                    let pct = (target / duration).clamp(0.0, 1.0) * 100.0;
                    #[cfg(feature = "desktop")]
                    let preview_src = {
                        let seq = player.active_seq();
                        let bucket_ms = ((target * 5.0).round() as u64) * 200;
                        format!("/ffplayx/preview?seq={seq}&t={bucket_ms}")
                    };
                    rsx! {
                        div {
                            class: "scrub-preview",
                            class: if has_picture { "with-video" },
                            style: "--pos: {pct:.3}%",
                            if has_picture {
                                {
                                    #[cfg(feature = "desktop")]
                                    rsx! {
                                        img { class: "scrub-frame", src: "{preview_src}", alt: "" }
                                    }
                                    #[cfg(feature = "web")]
                                    rsx! {
                                        video {
                                            class: "scrub-frame",
                                            muted: true,
                                            preload: "auto",
                                            onmounted: move |event| {
                                                preview_video.set(event.as_web_event().dyn_into().ok());
                                            },
                                        }
                                    }
                                }
                            }
                            span { class: "scrub-time", "{format_time(target)}" }
                        }
                    }
                }
            }
            if let Some(style) = ab_loop {
                div { class: "ab-loop", style, "aria-hidden": "true" }
            }
            input {
                class: "progress slider",
                r#type: "range",
                min: 0,
                max: if duration.is_finite() { duration } else { 0.0 },
                step: "any",
                value: shown_position,
                style: fill(shown_position / duration),
                disabled: !duration.is_finite(),
                "aria-label": t!("Position"),
                "aria-keyshortcuts": "{keys::SEEK.aria} {keys::SEEK_LONG_KEYS.aria} {keys::ENDS.aria} {keys::JUMP.aria} {keys::AB_LOOP.aria}",
                onpointerdown: move |event| {
                    match event.trigger_button() {
                        Some(MouseButton::Primary) => {
                            scrub_cancelled.set(false);
                            dragging_bar.set(true);
                            player.scrubbing.set(Some(*player.position.peek()));
                        }
                        Some(MouseButton::Secondary) if *dragging_bar.peek() => {
                            event.prevent_default();
                            event.stop_propagation();
                            scrub_cancelled.set(true);
                            dragging_bar.set(false);
                            player.scrubbing.set(None);
                        }
                        _ => {}
                    }
                },
                oncontextmenu: move |event| {
                    if *dragging_bar.peek() || *scrub_cancelled.peek() {
                        event.prevent_default();
                        event.stop_propagation();
                        scrub_cancelled.set(true);
                        dragging_bar.set(false);
                        player.scrubbing.set(None);
                    }
                },
                onkeydown: move |_| {
                    scrub_cancelled.set(false);
                },
                oninput: move |event| {
                    if *scrub_cancelled.peek() {
                        return;
                    }
                    if let Ok(target) = event.value().parse::<f64>() {
                        if *dragging_bar.peek() {
                            player.scrubbing.set(Some(target));
                        } else {
                            player.seek_to(target);
                        }
                    }
                },
                onchange: move |_| {
                    let was_cancelled = *scrub_cancelled.peek();
                    dragging_bar.set(false);
                    if was_cancelled {
                        player.scrubbing.set(None);
                        return;
                    }
                    if let Some(target) = player.scrubbing.take() {
                        player.seek_to(target);
                    }
                },
            }
            if has_duration {
                div {
                    class: "slider-thumb",
                    style: "--pos: {fill_pct:.3}%",
                    "aria-hidden": "true",
                }
            }
        }
    }
}

/// The current position and track duration readout, isolated from the rest of [`Bar`].
#[component]
fn TimeReadout() -> Element {
    let player = use_context::<Player>();
    let duration = (player.duration)();
    let shown_position = (player.scrubbing)().unwrap_or_else(|| (player.position)());
    rsx! {
        span { class: "time", "{format_time(shown_position)} / {format_time(duration)}" }
    }
}
