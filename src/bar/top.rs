//! The title bar on top. On desktop, the window also drags from empty space here
//! and places compact window controls on the far right.

use dioxus::prelude::*;

use crate::i18n::t;
use crate::icons::Icon;
use crate::info::{Help, TrackInfo};
use crate::keys;
use crate::player::{Menu, Player};
use crate::widgets::{IconButton, Marquee, MenuAnchor, Popup};

/// The playlist button and the title of the current track on the left; on the right its
/// place in the playlist, its details, help, and (on desktop) window controls.
#[component]
pub fn TopBar() -> Element {
    let player = use_context::<Player>();
    let loaded = player.loaded();
    let menu = (player.menu)();
    let current = {
        let list = player.playlist.read();
        loaded.then(|| match list.current() {
            Some(entry) => (
                entry.name(),
                format!("{} / {}", list.position() + 1, list.len()),
            ),
            None => (t!("Finished").to_string(), format!("– / {}", list.len())),
        })
    };
    let entry = player.playlist.read().current().cloned();
    #[cfg(feature = "desktop")]
    let mut player_win = player;
    #[cfg(feature = "desktop")]
    let mut last_press = use_hook(|| CopyValue::new(None::<(f64, f64, f64)>));
    rsx! {
        header {
            class: "top",
            onmousedown: move |_event| {
                #[cfg(feature = "desktop")]
                if _event.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary)
                    && !*player.fullscreen.peek()
                {
                    let now = crate::hooks::now_ms();
                    let pos = _event.client_coordinates();
                    let is_double = last_press().is_some_and(|(t, x, y)| {
                        now - t <= 380.0 && (pos.x - x).abs() <= 6.0 && (pos.y - y).abs() <= 6.0
                    });
                    if is_double {
                        last_press.set(None);
                        let win = dioxus::desktop::window();
                        let next = !win.window.is_maximized();
                        win.window.set_maximized(next);
                        player_win.maximized.set(next);
                    } else {
                        last_press.set(Some((now, pos.x, pos.y)));
                        dioxus::desktop::window().drag();
                    }
                }
            },
            div {
                class: "group",
                onmousedown: move |event| event.stop_propagation(),
                IconButton {
                    icon: Icon::ListMusic,
                    label: t!("Playlist"),
                    keys: keys::PLAYLIST.aria,
                    pressed: (player.show_playlist)(),
                    onclick: move |_| player.toggle_playlist(),
                }
            }
            if let Some((title, _)) = &current {
                Marquee { key: "{title}", class: "title", text: title.clone() }
            }
            div {
                class: "group end",
                onmousedown: move |event| event.stop_propagation(),
                if let Some((_, count)) = &current {
                    span { class: "count", "{count}" }
                }
                if let Some(entry) = entry {
                    MenuAnchor { menu: Menu::Info,
                        IconButton {
                            icon: Icon::Info,
                            label: t!("Track details"),
                            keys: keys::INFO.aria,
                            menu: Menu::Info,
                            onclick: move |_| player.click_menu(Menu::Info),
                        }
                        if menu == Some(Menu::Info) {
                            Popup {
                                class: "info-panel",
                                down: true,
                                role: "dialog",
                                label: t!("Track details").to_string(),
                                TrackInfo { entry }
                            }
                        }
                    }
                }
                MenuAnchor { menu: Menu::Help,
                    IconButton {
                        icon: Icon::CircleHelp,
                        label: t!("Help"),
                        keys: keys::HELP.aria,
                        menu: Menu::Help,
                        onclick: move |_| player.click_menu(Menu::Help),
                    }
                    if menu == Some(Menu::Help) {
                        Popup {
                            class: "help-panel",
                            down: true,
                            role: "dialog",
                            scrolls: true,
                            label: t!("Help").to_string(),
                            Help {}
                        }
                    }
                }
                {
                    #[cfg(feature = "desktop")]
                    {
                        if !(player.fullscreen)() {
                            let is_max = (player.maximized)();
                            rsx! {
                                span { class: "win-sep", "aria-hidden": "true" }
                                IconButton {
                                    icon: Icon::WindowMinimize,
                                    class: "win-btn",
                                    label: t!("Minimize"),
                                    onclick: move |_| {
                                        dioxus::desktop::window().window.set_minimized(true);
                                    },
                                }
                                IconButton {
                                    icon: if is_max {
                                        Icon::WindowRestore
                                    } else {
                                        Icon::WindowMaximize
                                    },
                                    class: "win-btn",
                                    label: if is_max { t!("Restore") } else { t!("Maximize") },
                                    onclick: move |_| {
                                        let win = dioxus::desktop::window();
                                        let next = !win.window.is_maximized();
                                        win.window.set_maximized(next);
                                        player_win.maximized.set(next);
                                    },
                                }
                                IconButton {
                                    icon: Icon::Close,
                                    class: "win-btn win-close",
                                    label: t!("Close"),
                                    onclick: move |_| dioxus::desktop::window().close(),
                                }
                            }
                        } else {
                            rsx! {}
                        }
                    }
                    #[cfg(feature = "web")]
                    rsx! {}
                }
            }
        }
    }
}
