//! What only the page in the browser does: the media session, the picture-in-picture window,
//! the presses and keys of the whole document, the installed app, and the panic banner.

use dioxus::prelude::*;
use ffplayx::noted::OrNote;
use wasm_bindgen::JsCast;

use crate::hooks::use_document_listener;
use crate::i18n::t;
use crate::player::{self, Player};
use crate::{LANGUAGE_FAILURE, POLICY_FAILURE, address, keys, session, webapp};

/// Keeps the captions, the media session, and the picture-in-picture window in step with the
/// player, and handles the presses and keys of the whole document.
pub(super) fn use_page_effects(
    player: Player,
    mut idle: Signal<bool>,
    mut last_activity: CopyValue<f64>,
    mut wake: impl FnMut() + Copy + 'static,
) {
    // Text tracks exist only after their <track> elements render, so the selection is
    // applied after each render that changes them.
    use_effect(move || {
        let _ = player.subtitles.read().len();
        let _ = player.caption.read();
        player.apply_caption();
    });
    use_effect(move || {
        let artwork = player
            .cover
            .read()
            .as_ref()
            .map(|(_, url)| url.url().to_string());
        let track = {
            let list = player.playlist.read();
            // A finished playlist stays a paused session, since play starts it over.
            match list.current() {
                Some(entry) => {
                    let meta = entry.meta();
                    Some(session::Track {
                        title: meta
                            .and_then(|m| m.title.clone())
                            .unwrap_or_else(|| entry.name()),
                        artist: meta.and_then(|m| m.artist.clone()),
                        album: meta.and_then(|m| m.album.clone()),
                        artwork,
                    })
                }
                None if !list.is_empty() => Some(session::Track {
                    title: t!("Finished").into(),
                    ..session::Track::default()
                }),
                None => None,
            }
        };
        session::show_track(track.as_ref(), (player.paused)());
    });
    use_effect(move || {
        session::show_position((player.duration)(), (player.position)(), (player.speed)());
    });
    use_effect(move || {
        let _ = (
            (player.paused)(),
            (player.speed)(),
            (player.pip)(),
            (player.notice)(),
            (player.message)(),
        );
        player.update_pip();
    });

    let mut press = use_hook(|| CopyValue::new(Press::default()));
    use_document_listener("pointerdown", true, move |event: web_sys::PointerEvent| {
        press.set(Press {
            touch: event.pointer_type() == "touch",
            while_idle: *idle.peek(),
        });
    });
    use_document_listener("click", true, move |event: web_sys::MouseEvent| {
        // Clicks from the keyboard (detail 0) come from no press.
        let pressed = event.detail() > 0;
        let on_lock = event
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|e| e.closest(".lock").ok().flatten())
            .is_some();
        if on_lock {
            return;
        }
        if *player.locked.peek() {
            event.stop_propagation();
            event.prevent_default();
            // A press shows the lock buttons, or hides them again.
            if pressed && press().while_idle {
                wake();
            } else if pressed {
                last_activity.set(0.0);
                idle.set(true);
            }
        } else if pressed && press().touch && press().while_idle {
            event.stop_propagation();
            event.prevent_default();
            wake();
        }
    });

    use_document_listener("keydown", false, move |event: web_sys::KeyboardEvent| {
        if let Some(press) = keys::KeyPress::from_web(&event)
            && keys::handle(player, &press)
        {
            wake();
            event.prevent_default();
        }
    });
}

/// What the last press was; see the click listener in [`use_page_effects`].
#[derive(Clone, Copy, Default)]
struct Press {
    touch: bool,
    /// Whether the panels were hidden when it started.
    while_idle: bool,
}

/// Reports a policy that could not be set, registers the service worker, and opens files
/// that the system opens with the installed app.
pub(super) fn start_webapp(player: Player) {
    if let Some(reason) = POLICY_FAILURE.get() {
        player.fail(t!(
            "the page could not lock itself off the network: {reason}",
            reason
        ));
    }
    if let Some(reason) = LANGUAGE_FAILURE.get() {
        player.warn(format!("cannot load the page's language: {reason}"));
    }
    spawn(async move {
        if let Err(err) = webapp::register_worker().await {
            player.warn(t!(
                "cannot keep the player for offline use: {reason}",
                reason = player::describe_js(&err)
            ));
        }
    });
    if let Err(err) = webapp::on_launch(move |files| player.open_launched(files)) {
        player.warn(t!(
            "cannot take files opened with the app: {reason}",
            reason = player::describe_js(&err)
        ));
    }
    let shared = webapp::on_shared(move |files| {
        if files.is_empty() {
            player.warn(t!("the shared files are gone; share them again"));
        } else {
            player.open_launched(files);
        }
    });
    if let Err(err) = shared {
        player.warn(t!(
            "cannot take shared files: {reason}",
            reason = player::describe_js(&err)
        ));
    }
    player.open_requested(address::Requested::read());
}

/// Shows a panic at the top of the page and logs it, in release builds too: the player may
/// stop working after one, and the message is what a report needs.
pub(super) fn show_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let text = format!("FFplayx stopped working: {info}");
        web_sys::console::error_1(&format!("E {text}").into());
        // The player's state may be broken, so the page is changed directly.
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        // In full screen, only the full-screen element shows.
        let parent = document
            .fullscreen_element()
            .or_else(|| document.body().map(Into::into));
        if let (Ok(banner), Some(parent)) = (document.create_element("div"), parent) {
            banner.set_class_name("crash");
            banner.set_text_content(Some(&t!(
                "{text}. Reload the page to go on, and include this text in a report.",
                text
            )));
            parent
                .append_child(&banner)
                .or_note("show the crash banner");
        }
    }));
}
