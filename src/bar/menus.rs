use dioxus::prelude::*;

use crate::i18n::t;
use crate::icons::{Icon, Svg};
use crate::player::Player;
use crate::speed;
use crate::visual::{Group, Visual};
use crate::widgets::{FileButton, Popup, fill, keep_focus};

/// The visuals, which stay open so one of each group can be chosen: a click shows a visual in place of the other of its group, or hides it. Below them, a switch makes videos show the visuals instead of their picture.
#[component]
pub(super) fn VisualMenu() -> Element {
    let player = use_context::<Player>();
    let visuals = (player.visuals)();
    let on_videos = (player.visuals_on_videos)();
    // A video that shows its picture shows none of the visuals.
    let unused = (player.has_picture)() && !on_videos;
    let groups: Vec<(Group, Vec<(Visual, bool)>)> = Group::ALL
        .into_iter()
        .map(|group| {
            let rows = Visual::ALL
                .into_iter()
                .filter(|v| v.group() == group)
                .map(|v| (v, visuals.shown.contains(&v)))
                .collect();
            (group, rows)
        })
        .collect();
    rsx! {
        Popup { class: "visual-menu",
            for (group , rows) in groups {
                div {
                    class: "kind {group.key()}",
                    role: "group",
                    "aria-label": group.name(),
                    div { class: "heading", "aria-hidden": "true", {group.name()} }
                    for (visual , on) in rows {
                        button {
                            class: "item {visual.key()}",
                            class: if unused { "unused" },
                            role: "menuitemradio",
                            "aria-checked": on,
                            onmousedown: keep_focus,
                            onclick: move |_| player.click_visual(visual),
                            span { class: "tick",
                                if on {
                                    Svg { icon: Icon::Check }
                                }
                            }
                            span { class: "label", "{visual.name()}" }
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
                accept: crate::media_types::accept(&[crate::media_types::Kind::Subtitle]),
                onfiles: move |files| {
                    player.load_subtitles(files);
                    player.close_menu();
                },
            }
        }
    }
}
