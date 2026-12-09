//! Parts of the page around the stage and the bars: the lock buttons, notices and errors, subtitles over the visuals, and the hidden file pickers.

use dioxus::prelude::*;
#[cfg(feature = "web")]
use dioxus::web::WebEventExt;
#[cfg(feature = "web")]
use wasm_bindgen::JsCast;
#[cfg(feature = "web")]
use web_sys::HtmlInputElement;

#[cfg(feature = "web")]
use crate::hooks::sleep;
use crate::i18n::t;
#[cfg(feature = "web")]
use crate::icons::{Icon, Svg};
use crate::keys;
#[cfg(feature = "web")]
use crate::pip;
use crate::player::Player;
#[cfg(feature = "web")]
use crate::player::{Pick, Side};
#[cfg(feature = "web")]
use crate::widgets::keep_focus;

#[cfg(feature = "web")]
pub fn accept_all() -> String {
    use crate::media_types::{Kind, accept};
    accept(&[Kind::Audio, Kind::Video, Kind::Playlist, Kind::Subtitle])
}

/// Symmetrical buttons on the left and right that lock the screen, so touches neither pause nor reach the panels, and unlock it; they are the only controls that show while locked.
#[cfg(feature = "web")]
#[component]
pub fn LockButtons() -> Element {
    rsx! {
        LockButton { side: Side::Left }
        LockButton { side: Side::Right }
    }
}

#[cfg(feature = "web")]
#[component]
fn LockButton(side: Side) -> Element {
    let player = use_context::<Player>();
    let locked = (player.locked)();
    rsx! {
        button {
            class: "icon-button lock",
            class: if side == Side::Left { "left" } else { "right" },
            "aria-label": if locked { t!("Unlock the screen") } else { t!("Lock the screen") },
            "aria-pressed": "{locked}",
            onmousedown: keep_focus,
            onclick: move |event| {
                event.stop_propagation();
                player.toggle_lock();
            },
            Svg { icon: if locked { Icon::Lock } else { Icon::LockOpen } }
        }
    }
}

#[component]
pub fn Alerts() -> Element {
    let player = use_context::<Player>();
    let finished = player.playlist.read().finished();
    rsx! {
        div { class: "alerts", role: "status", "aria-live": "polite",
            // The faded picture and the top bar show the end of the playlist; a screen reader says it.
            if finished {
                span { class: "announce", {t!("The playlist has played to its end")} }
            }
            if let Some(message) = (player.message)() {
                div {
                    class: "message error",
                    role: "alert",
                    "aria-keyshortcuts": keys::CLOSE.aria,
                    onclick: move |_| player.dismiss_message(),
                    "{message.text}"
                }
            }
            if let Some(notice) = (player.notice)() {
                div {
                    key: "{notice.id}",
                    class: "notice",
                    class: if notice.warning { "warning" },
                    "{notice.text}"
                }
            }
        }
    }
}

#[component]
pub fn Captions() -> Element {
    let player = use_context::<Player>();
    #[cfg(feature = "web")]
    let text = {
        let mut text = use_signal(String::new);
        // The video tells when its cues change only per track, and tracks come and go, so the text is polled, as the picture-in-picture window does.
        use_future(move || async move {
            loop {
                let shown = pip::shown_captions(player);
                if *text.peek() != shown {
                    text.set(shown);
                }
                sleep(pip::CAPTION_POLL_MS).await;
            }
        });
        text()
    };
    #[cfg(feature = "desktop")]
    let text = player.current_caption();
    rsx! {
        div { class: "captions", hidden: text.is_empty(), "{text}" }
    }
}

#[cfg(feature = "web")]
#[component]
pub fn Picker(
    pick: Pick,
    #[props(default)] accept: Option<String>,
    #[props(default)] directory: bool,
) -> Element {
    let player = use_context::<Player>();
    let mut slot = match pick {
        Pick::Files => player.pick_files,
        Pick::Folder => player.pick_folder,
    };
    rsx! {
        input {
            r#type: "file",
            multiple: true,
            directory,
            accept,
            onmounted: move |event| slot.set(event.as_web_event().dyn_into::<HtmlInputElement>().ok()),
            onchange: move |event| {
                player.add_files(event.files());
                // Picking the same files again must fire another change.
                if let Some(input) = slot.peek().as_ref() {
                    input.set_value("");
                }
            },
        }
    }
}
