//! The control bar's menus: the visuals, the speed, and the subtitles.

use dioxus::prelude::*;

use crate::i18n::t;
use crate::icons::{Icon, Svg};
use crate::player::Player;
use crate::speed;
use crate::visual::{Visual, scale_name};
use crate::viz::Scale;
use crate::widgets::{FileButton, Popup, fill, keep_focus};

/// One row of the visual menu.
struct VisualRow {
    visual: Visual,
    on: bool,
    /// The name, with the scale of the bars while they are on, for screen readers.
    label: String,
    /// The scale the bars use, for the row of the bars.
    steps: Option<Option<Scale>>,
}

/// The visuals, which stay open so several can be chosen: a click turns the spectrogram on
/// or off and steps the bars from off to linear to log. Below them, a switch makes videos
/// show the visuals instead of their picture.
#[component]
pub(super) fn VisualMenu() -> Element {
    let player = use_context::<Player>();
    let visuals = (player.visuals)();
    let on_videos = (player.visuals_on_videos)();
    // A video that shows its picture shows none of the visuals.
    let unused = (player.has_picture)() && !on_videos;
    let rows: Vec<VisualRow> = Visual::ALL
        .into_iter()
        .map(|visual| {
            let on = visuals.shown.contains(&visual);
            let scale = (visual == Visual::Bars && on).then_some(visuals.bars_scale);
            VisualRow {
                visual,
                on,
                label: match scale {
                    Some(scale) => t!(
                        "{visual}, {scale}",
                        visual = visual.name(),
                        scale = scale_name(scale)
                    ),
                    None => visual.name().to_string(),
                },
                steps: (visual == Visual::Bars).then_some(scale),
            }
        })
        .collect();
    rsx! {
        Popup { class: "visual-menu",
            for row in rows {
                button {
                    class: "item",
                    class: if unused { "unused" },
                    role: "menuitemcheckbox",
                    "aria-checked": row.on,
                    "aria-label": "{row.label}",
                    onmousedown: keep_focus,
                    onclick: move |_| player.click_visual(row.visual),
                    span { class: "tick",
                        if row.on {
                            Svg { icon: Icon::Check }
                        }
                    }
                    span { class: "label", "{row.visual.name()}" }
                    if let Some(scale) = row.steps {
                        span { class: "steps", "aria-hidden": "true",
                            for (option , name) in [(Scale::Linear, t!("Lin")), (Scale::Log, t!("Log"))] {
                                span {
                                    class: "step",
                                    class: if scale == Some(option) { "lit" },
                                    "{name}"
                                }
                            }
                        }
                    }
                }
            }
            button {
                class: "item videos",
                role: "menuitemcheckbox",
                "aria-checked": on_videos,
                onmousedown: keep_focus,
                onclick: move |_| player.toggle_visuals_on_videos(),
                span { class: "tick",
                    if on_videos {
                        Svg { icon: Icon::Check }
                    }
                }
                span { class: "label", {t!("Hide video")} }
            }
        }
    }
}

/// A slider from 0.1x to 16x with evenly spaced marks, and buttons for common speeds.
#[component]
pub(super) fn SpeedPopup() -> Element {
    let player = use_context::<Player>();
    let current = (player.speed)();
    let position = speed::position(current);
    let last = (speed::MARKS.len() - 1) as f64;
    rsx! {
        Popup {
            class: "speed-popup",
            role: "dialog",
            label: t!("Speed").to_string(),
            div { class: "speed-value", "{speed::label(current)}" }
            div { class: "slider-box speed-slider",
                input {
                    class: "slider",
                    r#type: "range",
                    min: 0,
                    max: 1,
                    step: "any",
                    value: position,
                    style: fill(position),
                    "aria-label": t!("Speed"),
                    "aria-valuetext": "{speed::label(current)}",
                    oninput: move |event| {
                        if let Ok(position) = event.value().parse::<f64>() {
                            player.apply_speed(speed::at(position));
                        }
                    },
                }
                div {
                    class: "slider-thumb",
                    style: format!("--pos: {:.3}%", position.clamp(0.0, 1.0) * 100.0),
                    "aria-hidden": "true",
                }
            }
            div { class: "marks",
                for (i , mark) in speed::MARKS.iter().copied().enumerate() {
                    span { style: "left: {i as f64 / last * 100.0}%", "{speed::label(mark)}" }
                }
            }
            div { class: "presets",
                for rate in speed::PRESETS.iter().copied() {
                    button {
                        class: "preset",
                        "aria-pressed": "{speed::same(rate, current)}",
                        onmousedown: keep_focus,
                        onclick: move |_| player.apply_speed(rate),
                        "{speed::label(rate)}"
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn CaptionMenu() -> Element {
    let player = use_context::<Player>();
    let selected = (player.caption)();
    let labels: Vec<String> = player
        .subtitles
        .read()
        .iter()
        .map(|t| t.label.clone())
        .collect();
    rsx! {
        Popup {
            button {
                class: "item",
                role: "menuitemradio",
                "aria-checked": selected.is_none(),
                onmousedown: keep_focus,
                onclick: move |_| {
                    player.select_caption(None);
                    player.close_menu();
                },
                {t!("Off")}
            }
            for (i , label) in labels.into_iter().enumerate() {
                button {
                    class: "item",
                    role: "menuitemradio",
                    "aria-checked": selected == Some(i),
                    onmousedown: keep_focus,
                    onclick: move |_| {
                        player.select_caption(Some(i));
                        player.close_menu();
                    },
                    "{label}"
                }
            }
            FileButton {
                icon: Icon::FilePlus,
                text: t!("Load subtitles"),
                accept: ".srt,.vtt",
                onfiles: move |files| {
                    player.load_subtitles(files);
                    player.close_menu();
                },
            }
        }
    }
}
