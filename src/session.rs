//! Media Session glue, so headset buttons, media keys, and the browser's media controls
//! drive the player.
//!
//! Without explicit handlers a browser may pause the media element itself but fail to
//! resume it: the audio plays through Web Audio, so the browser does not always treat the
//! element as the page's active media.

use js_sys::{Function, Object, Reflect};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::player::{Player, SEEK_SHORT, Step};
use ffplayx::noted::OrNote;

#[wasm_bindgen]
extern "C" {
    /// `navigator.mediaSession`; web-sys has it only behind its unstable-API flag.
    type MediaSession;

    #[wasm_bindgen(method, catch, js_name = setActionHandler)]
    fn set_action_handler(
        this: &MediaSession,
        action: &str,
        handler: Option<&Function>,
    ) -> Result<(), JsValue>;

    #[wasm_bindgen(method, setter = playbackState)]
    fn set_playback_state(this: &MediaSession, state: &str);

    #[wasm_bindgen(method, setter = metadata)]
    fn set_metadata(this: &MediaSession, metadata: &JsValue);

    #[wasm_bindgen(method, catch, js_name = setPositionState)]
    fn set_position_state(this: &MediaSession, state: &JsValue) -> Result<(), JsValue>;

    type MediaMetadata;

    #[wasm_bindgen(constructor, catch)]
    fn new(init: &JsValue) -> Result<MediaMetadata, JsValue>;
}

fn session() -> Option<MediaSession> {
    let navigator = web_sys::window()?.navigator();
    let session = Reflect::get(&navigator, &"mediaSession".into()).ok()?;
    (!session.is_undefined() && !session.is_null()).then(|| session.unchecked_into())
}

type Action = dyn FnMut(JsValue);

/// Action handlers; they stay registered while this value lives.
pub struct Handlers(#[allow(dead_code)] Vec<Closure<Action>>);

/// Registers the player's actions with the browser, or returns `None` when the browser has
/// no Media Session.
pub fn install(player: Player) -> Option<Handlers> {
    let session = session()?;
    let seek_offset = |details: &JsValue| {
        Reflect::get(details, &"seekOffset".into())
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(SEEK_SHORT)
    };
    let actions: Vec<(&str, Box<Action>)> = vec![
        ("play", Box::new(move |_| player.play())),
        ("pause", Box::new(move |_| player.pause())),
        // Stop keeps the playlist; only delete mode removes entries.
        ("stop", Box::new(move |_| player.pause())),
        (
            "previoustrack",
            Box::new(move |_| player.go(Step::Previous)),
        ),
        ("nexttrack", Box::new(move |_| player.go(Step::Next))),
        (
            "seekbackward",
            Box::new(move |details| player.seek(-seek_offset(&details))),
        ),
        (
            "seekforward",
            Box::new(move |details| player.seek(seek_offset(&details))),
        ),
        (
            "seekto",
            Box::new(move |details| {
                if let Some(time) = Reflect::get(&details, &"seekTime".into())
                    .ok()
                    .and_then(|v| v.as_f64())
                {
                    player.seek_to(time);
                }
            }),
        ),
    ];
    let mut closures = Vec::new();
    for (action, handler) in actions {
        let closure = Closure::wrap(handler);
        // Browsers throw for actions they do not know.
        if let Err(err) = session.set_action_handler(action, Some(closure.as_ref().unchecked_ref()))
        {
            web_sys::console::warn_2(&format!("W set media action {action}:").into(), &err);
        }
        closures.push(closure);
    }
    Some(Handlers(closures))
}

/// What the browser's media controls show of a track.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// The URL of the cover image.
    pub artwork: Option<String>,
}

/// Shows the track playing in the browser's media controls, or clears them with `None`.
pub fn show_track(track: Option<&Track>, paused: bool) {
    let Some(session) = session() else {
        return;
    };
    let Some(track) = track else {
        session.set_metadata(&JsValue::NULL);
        session.set_playback_state("none");
        return;
    };
    let init = Object::new();
    Reflect::set(&init, &"title".into(), &track.title.as_str().into())
        .or_note("set the session title");
    if let Some(artist) = &track.artist {
        Reflect::set(&init, &"artist".into(), &artist.as_str().into())
            .or_note("set the session artist");
    }
    let album = track.album.as_deref().unwrap_or("FFplayx");
    Reflect::set(&init, &"album".into(), &album.into()).or_note("set the session album");
    if let Some(src) = &track.artwork {
        let image = Object::new();
        Reflect::set(&image, &"src".into(), &src.as_str().into())
            .or_note("set the artwork address");
        Reflect::set(&init, &"artwork".into(), &js_sys::Array::of1(&image))
            .or_note("set the session artwork");
    }
    if let Ok(metadata) = MediaMetadata::new(&init) {
        session.set_metadata(&metadata);
    }
    session.set_playback_state(if paused { "paused" } else { "playing" });
}

/// Updates the position the browser shows, or clears it while the duration is unknown.
pub fn show_position(duration: f64, position: f64, rate: f64) {
    let Some(session) = session() else {
        return;
    };
    if !duration.is_finite() || duration <= 0.0 || !position.is_finite() || rate <= 0.0 {
        session
            .set_position_state(&JsValue::UNDEFINED)
            .or_note("clear the position state");
        return;
    }
    let state = Object::new();
    Reflect::set(&state, &"duration".into(), &duration.into()).or_note("set the session duration");
    Reflect::set(
        &state,
        &"position".into(),
        &position.clamp(0.0, duration).into(),
    )
    .or_note("set the session position");
    Reflect::set(&state, &"playbackRate".into(), &rate.into()).or_note("set the session rate");
    session
        .set_position_state(&state)
        .or_note("set the position state");
}
