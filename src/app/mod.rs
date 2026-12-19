mod idle;
#[cfg(feature = "web")]
mod web;

#[cfg(feature = "desktop")]
use dioxus::html::HasFileData;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use dioxus::web::WebEventExt;
#[cfg(feature = "web")]
use wasm_bindgen::JsCast;

use crate::bar::{AddMenu, Bar, TopBar, UrlDialog};
use crate::hooks::use_activity_wake;
#[cfg(feature = "web")]
use crate::hooks::use_fullscreen_tracking;
#[cfg(feature = "desktop")]
use crate::hooks::use_window_state_tracking;
use crate::i18n::t;
use crate::icons::{Icon, Svg};
use crate::overlay::{Alerts, Captions};
#[cfg(feature = "web")]
use crate::overlay::{LockButtons, Picker, accept_all};
use crate::panel::PlaylistPanel;
#[cfg(feature = "web")]
use crate::player::Pick;
use crate::player::{Menu, Player};
use crate::visual::{Group, Visual};
use crate::widgets::{MenuAnchor, keep_focus};
use crate::{awake, stats};
#[cfg(feature = "desktop")]
use crate::{crash, desktop};
#[cfg(feature = "web")]
use crate::{files, page, session};

#[cfg(feature = "web")]
const STYLE_PLAYER: Asset = asset!("/assets/css/player.css");
#[cfg(feature = "web")]
const STYLE_CONTROLS: Asset = asset!("/assets/css/controls.css");
#[cfg(feature = "web")]
const STYLE_MENUS: Asset = asset!("/assets/css/menus.css");
#[cfg(feature = "web")]
const STYLE_PANEL: Asset = asset!("/assets/css/panel.css");
#[cfg(feature = "web")]
const STYLE_OVERLAYS: Asset = asset!("/assets/css/overlays.css");

#[component]
pub(crate) fn App() -> Element {
    // `dioxus` sets its own hook while it starts, so this one goes after and calls it.
    #[cfg(feature = "web")]
    use_hook(web::show_panics);
    #[cfg(feature = "desktop")]
    use_hook(crash::record_panics);
    #[allow(unused_mut)]
    let mut player = use_context_provider(Player::new);
    #[cfg(feature = "web")]
    use_hook(move || web::start_webapp(player));
    #[cfg(feature = "desktop")]
    {
        desktop::use_frame_handler(player);
        use_future(move || player.poll_engine());
        use_hook(move || {
            if let Some(text) = crash::last_crash() {
                player.warn(text);
            }
            if let Some(launch) = desktop::take_launch() {
                player.open_cli(launch);
            }
        });
    }
    awake::use_keep_awake(player);
    let mut dragging = use_signal(|| false);
    #[cfg(feature = "web")]
    use_fullscreen_tracking(player.fullscreen);
    #[cfg(feature = "desktop")]
    use_window_state_tracking(player.fullscreen, player.maximized);
    #[cfg(feature = "web")]
    let _session = use_hook(|| std::rc::Rc::new(session::install(player)));

    let (mut idle, mut last_activity, mut wake) = idle::use_idle(player, dragging);
    use_activity_wake(wake);

    #[cfg(feature = "desktop")]
    desktop::use_desktop_bridge(player, wake);

    #[cfg(feature = "web")]
    web::use_page_effects(player, idle, last_activity, wake);

    let loaded = player.loaded();
    // The last frame stays once the playlist has played to its end, which the stage then fades like an old color print.
    let finished = player.playlist.read().finished();
    let menu = (player.menu)();
    let visuals = player.shown_visuals();
    let picture_shown = player.picture_shown();

    rsx! {
        {
            #[cfg(feature = "web")]
            rsx! {
                document::Stylesheet { href: STYLE_PLAYER }
                document::Stylesheet { href: STYLE_CONTROLS }
                document::Stylesheet { href: STYLE_MENUS }
                document::Stylesheet { href: STYLE_PANEL }
                document::Stylesheet { href: STYLE_OVERLAYS }
            }
            #[cfg(feature = "desktop")]
            rsx! {}
        }
        div {
            class: "player",
            class: if idle() { "idle" },
            class: if dragging() { "dragging" },
            class: if (player.locked)() { "locked" },
            class: if (player.paused)() { "paused" },
            onmounted: move |_event| {
                #[cfg(feature = "web")]
                player.root.set(Some(_event.as_web_event()));
            },
            onmouseleave: move |_| last_activity.set(0.0),
            ondragover: move |event| {
                if player.dragged_row.peek().is_none() {
                    event.prevent_default();
                    dragging.set(true);
                }
            },
            ondragleave: move |_| dragging.set(false),
            ondrop: move |event| {
                dragging.set(false);
                if player.dragged_row.peek().is_some() {
                    return;
                }
                event.prevent_default();
                #[cfg(feature = "web")]
                {
                    // Folders come only as entries, which must be taken before the handler ends.
                    let entries = event
                        .as_web_event()
                        .data_transfer()
                        .map(|transfer| files::dropped_entries(&transfer))
                        .unwrap_or_default();
                    let links = event
                        .as_web_event()
                        .data_transfer()
                        .and_then(|transfer| transfer.get_data("text/uri-list").ok())
                        .unwrap_or_default();
                    if entries.is_empty() && !links.is_empty() {
                        // A link dragged from a page; the list puts each on its own line.
                        for link in links.lines().filter(|l| !l.starts_with('#')) {
                            player.add_url(link);
                        }
                    } else if entries.is_empty() {
                        player.add_files(event.data_transfer().files());
                    } else {
                        player.add_dropped(entries);
                    }
                }
                #[cfg(feature = "desktop")]
                {
                    let files = event.files();
                    if !files.is_empty() {
                        player.add_files(files);
                    } else if let Some(links) = event.data_transfer().get_data("text/uri-list") {
                        for link in links.lines().filter(|l| !l.starts_with('#')) {
                            player.add_url(link);
                        }
                    }
                }
            },

            div {
                class: if finished { "stage finished" } else { "stage" },
                onclick: move |_| {
                    if *player.locked.peek() {
                        if *idle.peek() {
                            wake();
                        } else {
                            last_activity.set(0.0);
                            idle.set(true);
                        }
                    } else if player.menu.peek().is_some() {
                        player.close_menu();
                    } else {
                        player.toggle_pause();
                    }
                },
                {
                    #[cfg(feature = "web")]
                    rsx! {
                        video {
                            class: "picture",
                            hidden: !picture_shown,
                            onmounted: move |event| {
                                player.video.set(event.as_web_event().dyn_into().ok());
                                page::call("watchFrames", &[]);
                                let volume = *player.volume.peek();
                                player.set_volume(volume);
                            },
                            onloadedmetadata: move |_| player.on_metadata(),
                            ondurationchange: move |_| {
                                if let Some(media) = player.video.peek().as_ref() {
                                    player.duration.set(media.duration());
                                }
                            },
                            ontimeupdate: move |_| {
                                if let Some(media) = player.video.peek().as_ref() {
                                    player.position.set(media.current_time());
                                }
                            },
                            onvolumechange: move |_| {
                                if let Some(media) = player.video.peek().as_ref() {
                                    player.muted.set(media.muted());
                                    player.volume.set(media.volume());
                                }
                            },
                            onplaying: move |_| player.on_playing(),
                            onplay: move |_| player.paused.set(false),
                            onpause: move |_| player.paused.set(true),
                            onended: move |_| player.on_ended(),
                            onerror: move |_| player.on_error(),
                            for track in player.subtitles.read().iter() {
                                track {
                                    key: "{track.label}",
                                    kind: "subtitles",
                                    label: "{track.label}",
                                    src: "{track.source.url()}",
                                    // Its cues exist only now, to move by the subtitle delay.
                                    onload: move |_| player.apply_subtitle_delay(),
                                }
                            }
                        }
                    }
                    #[cfg(feature = "desktop")]
                    rsx! {
                        canvas { id: "ffplayx-picture", class: "picture", hidden: !picture_shown }
                    }
                }
                // One canvas per group of visuals, the group in place blended over the group over time, over a black background.
                div { class: "visuals", hidden: picture_shown,
                    {
                        Group::ALL
                            .into_iter()
                            .map(|group| {
                                let shown = visuals.iter().copied().find(|v| v.group() == group);
                                let name = shown.map_or("", Visual::key);
                                // On desktop, the page draws some visuals with WebGL and others in 2D, and a canvas keeps the first kind of context it gets, so another visual of the group takes a new canvas.
                                let key = if cfg!(feature = "desktop") {
                                    format!("{}-{name}", group.key())
                                } else {
                                    group.key().to_string()
                                };
                                rsx! {
                                    canvas {
                                        key: "{key}",
                                        id: "ffplayx-layer-{group.index()}",
                                        class: "layer {group.key()} {name}",
                                        hidden: shown.is_none(),
                                        onmounted: move |_event| {
                                            #[cfg(feature = "web")]
                                            {
                                                if let Some(slot) = player.canvases.write().get_mut(group.index()) {
                                                    *slot = _event.as_web_event().dyn_into().ok();
                                                }
                                            }
                                        },
                                    }
                                }
                            })
                    }
                    if loaded && visuals.contains(&Visual::Stereo) {
                        div { class: "axis-labels balance-labels", "aria-hidden": "true",
                            span { "L" }
                            span { "C" }
                            span { "R" }
                        }
                    }
                    if loaded && visuals.contains(&Visual::Chroma) {
                        div { class: "axis-labels pitch-labels", "aria-hidden": "true",
                            for note in ["B", "A♯", "A", "G♯", "G", "F♯", "F", "E", "D♯", "D", "C♯", "C"] {
                                span { "{note}" }
                            }
                        }
                    }
                }
                // On web, hidden videos show captions here; on desktop, all captions draw here.
                if cfg!(feature = "desktop") || !picture_shown {
                    Captions {}
                }
                if !loaded {
                    div { class: "hint",
                        // Touch screens show the second line instead: nothing drops there.
                        p { class: "drop",
                            {t!("Drop audio or video files, folders, subtitles, a playlist, or a link here.")}
                        }
                        p { class: "touch",
                            {t!("Open audio or video files, subtitles, or a playlist.")}
                        }
                        MenuAnchor { menu: Menu::Open,
                            button {
                                class: "text-button",
                                "aria-haspopup": "true",
                                "aria-expanded": "{menu == Some(Menu::Open)}",
                                onmousedown: keep_focus,
                                onclick: move |event| {
                                    event.stop_propagation();
                                    player.click_menu(Menu::Open);
                                },
                                Svg { icon: Icon::Plus }
                                span { {t!("Open")} }
                            }
                            if menu == Some(Menu::Open) {
                                AddMenu { down: true }
                            }
                        }
                    }
                }
                // While the picture-in-picture window shows the picture, the stage is black.
                if (player.pip)() {
                    div { class: "pip-cover" }
                }
            }
            {
                #[cfg(feature = "web")]
                rsx! {
                    Picker { pick: Pick::Files, accept: accept_all() }
                    Picker { pick: Pick::Folder, directory: true }
                }
                #[cfg(feature = "desktop")]
                rsx! {}
            }
            TopBar {}
            Bar {}
            PlaylistSlot {}
            {
                #[cfg(feature = "web")]
                if loaded {
                    rsx! {
                        LockButtons {}
                    }
                } else {
                    rsx! {}
                }
                #[cfg(feature = "desktop")]
                rsx! {}
            }
            if menu == Some(Menu::Url) {
                UrlDialog {}
            }
            if (player.show_stats)() {
                stats::Stats {}
            }
            Alerts {}
            {
                #[cfg(feature = "desktop")]
                rsx! {
                    desktop::WindowEdges {}
                }
                #[cfg(feature = "web")]
                rsx! {}
            }
        }
    }
}

/// Mounts [`PlaylistPanel`] in its own scope so toggling it never re-renders [`App`].
#[component]
fn PlaylistSlot() -> Element {
    let player = use_context::<Player>();
    if (player.show_playlist)() {
        rsx! {
            PlaylistPanel {}
        }
    } else {
        rsx! {}
    }
}
