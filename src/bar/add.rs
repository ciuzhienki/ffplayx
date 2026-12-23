use dioxus::prelude::*;
#[cfg(feature = "web")]
use dioxus::web::WebEventExt;
#[cfg(feature = "web")]
use wasm_bindgen::JsCast;
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::HtmlInputElement;

use crate::i18n::t;
use crate::icons::{Icon, Svg};
use crate::keys;
use crate::page;
#[cfg(feature = "web")]
use crate::player::web_address;
use crate::player::{Menu, Pick, Player};
use crate::widgets::{Popup, keep_focus};

/// The id of the field that takes a web address, by which the page focuses it.
const ADDRESS_ID: &str = "ffplayx-address";

#[component]
pub fn AddMenu(#[props(default)] down: bool) -> Element {
    let player = use_context::<Player>();
    let items = [
        (
            Pick::Files,
            Icon::FilePlus,
            t!("Files"),
            t!("Media, subtitles, or playlists"),
            Some(keys::OPEN.aria),
        ),
        (
            Pick::Folder,
            Icon::FolderOpen,
            t!("Folder"),
            t!("Every media file in a folder"),
            None,
        ),
    ];
    rsx! {
        Popup { down,
            for (pick , icon , text , description , shortcut) in items {
                button {
                    class: "item",
                    role: "menuitem",
                    "aria-description": description,
                    "aria-keyshortcuts": shortcut,
                    onmousedown: keep_focus,
                    onclick: move |_| {
                        player.pick(pick);
                        player.close_menu();
                    },
                    Svg { icon }
                    span { "{text}" }
                }
            }
            button {
                class: "item",
                role: "menuitem",
                "aria-haspopup": "dialog",
                "aria-description": t!("Media at a web address, such as a stream"),
                onmousedown: keep_focus,
                onclick: move |event| {
                    // The start screen's menu sits on the stage, whose click closes menus.
                    event.stop_propagation();
                    player.open_menu(Menu::Url);
                },
                Svg { icon: Icon::Link }
                span { {t!("URL")} }
            }
        }
    }
}

/// The dialog that takes a web address. In Chromium it starts with the clipboard's text when that is one; see [`clipboard_text`].
#[component]
pub fn UrlDialog() -> Element {
    let player = use_context::<Player>();
    let mut address = use_signal(String::new);
    let submit = move || {
        if player.add_url(&address.peek()) {
            player.close_menu();
        }
    };
    rsx! {
        div { class: "backdrop", onclick: move |_| player.close_menu(),
            div {
                class: "dialog",
                role: "dialog",
                "aria-label": t!("Add a URL"),
                onclick: move |event| event.stop_propagation(),
                h2 { {t!("Add a URL")} }
                div { class: "url-entry",
                    input {
                        id: ADDRESS_ID,
                        r#type: "url",
                        placeholder: "https://example.com/song.mp3",
                        "aria-label": t!("Web address"),
                        value: "{address}",
                        onmounted: move |_event| async move {
                            // The `set_focus` of `dioxus-desktop` 0.7 always fails: it waits for an answer that its script never gives.
                            page::call("focusField", &[ADDRESS_ID.into()]);
                            #[cfg(feature = "web")]
                            {
                                let Some(text) = clipboard_text().await else {
                                    return;
                                };
                                if !address.peek().is_empty() || web_address(&text).is_err() {
                                    return;
                                }
                                let text = text.trim().to_string();
                                // Selected, so typing replaces it.
                                if let Ok(input) = _event.as_web_event().dyn_into::<HtmlInputElement>()
                                {
                                    input.set_value(&text);
                                    input.select();
                                }
                                address.set(text);
                            }
                        },
                        oninput: move |event| address.set(event.value()),
                        onkeydown: move |event| match event.key() {
                            Key::Enter => submit(),
                            Key::Escape => player.close_menu(),
                            _ => {}
                        },
                    }
                    button {
                        class: "text-button",
                        onmousedown: keep_focus,
                        onclick: move |_| submit(),
                        {t!("Add")}
                    }
                }
            }
        }
    }
}

/// Returns the text on the clipboard, or `None` when the browser has no clipboard for the page, refuses to share it, or would ask on every read.
///
/// Only browsers that let the user allow reading once, through the `clipboard-read` permission (Chromium), are asked. Firefox and Safari know no such permission and show a Paste button on every read, which would be a click more, not less.
#[cfg(feature = "web")]
async fn clipboard_text() -> Option<String> {
    use js_sys::{Function, Object, Promise, Reflect};
    let navigator = web_sys::window()?.navigator();
    let permissions = Reflect::get(&navigator, &"permissions".into()).ok()?;
    let query: Function = Reflect::get(&permissions, &"query".into())
        .ok()?
        .dyn_into()
        .ok()?;
    let descriptor = Object::new();
    Reflect::set(&descriptor, &"name".into(), &"clipboard-read".into()).ok()?;
    let asked: Promise = query
        .call1(&permissions, &descriptor)
        .ok()?
        .dyn_into()
        .ok()?;
    let status = JsFuture::from(asked).await.ok()?;
    let state = Reflect::get(&status, &"state".into()).ok()?.as_string()?;
    if state == "denied" {
        return None;
    }
    // Pages outside a secure context have no clipboard.
    let clipboard = Reflect::get(&navigator, &"clipboard".into()).ok()?;
    if clipboard.is_undefined() {
        return None;
    }
    let text = JsFuture::from(navigator.clipboard().read_text())
        .await
        .ok()?;
    text.as_string()
}
