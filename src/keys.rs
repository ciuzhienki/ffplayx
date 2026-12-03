//! Keyboard shortcuts: the list that the help panel and the buttons' accessible
//! descriptions (`aria-keyshortcuts`) show, and the handler that acts on them.
//!
//! Keys follow common web players (YouTube, `Bilibili`) where they agree, and `mpv` otherwise.

use dioxus::prelude::*;
#[cfg(feature = "web")]
use wasm_bindgen::JsCast;
#[cfg(feature = "web")]
use web_sys::{HtmlInputElement, KeyboardEvent};

use crate::i18n::n;
use crate::player::{Menu, Pick, Player, SEEK_LONG, SEEK_SHORT, Step};

/// A shortcut as people read it and as assistive technology names it.
pub struct Shortcut {
    /// The keys as the help panel shows them, separated by spaces.
    pub keys: &'static str,
    /// The keys in `aria-keyshortcuts` syntax; alternatives are separated by spaces.
    pub aria: &'static str,
    /// What the keys do, in English; `i18n::text` translates it.
    pub action: &'static str,
}

const fn key(keys: &'static str, aria: &'static str, action: &'static str) -> Shortcut {
    Shortcut { keys, aria, action }
}

pub const PLAY: Shortcut = key("Space", "Space", n!("Play or pause"));
pub const SEEK: Shortcut = key("← →", "ArrowLeft ArrowRight", n!("Back or forward 5 s"));
pub const SEEK_LONG_KEYS: Shortcut = key(
    "Shift+← Shift+→",
    "Shift+ArrowLeft Shift+ArrowRight",
    n!("Back or forward 1 min"),
);
pub const ENDS: Shortcut = key("Home End", "Home End", n!("Start or end of the track"));
pub const JUMP: Shortcut = key(
    "0 … 9",
    "0 1 2 3 4 5 6 7 8 9",
    n!("Jump to 0% … 90% of the track"),
);
pub const AB_LOOP: Shortcut = key("b", "B", n!("A-B loop: mark A, mark B, off"));
pub const TRACKS: Shortcut = key("PgUp PgDn", "PageUp PageDown", n!("Previous or next track"));
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub const CHAPTERS: Shortcut = key(
    "Shift+PgUp Shift+PgDn",
    "Shift+PageUp Shift+PageDown",
    n!("Previous or next chapter"),
);
pub const FRAMES: Shortcut = key(", .", ", .", n!("Pause, and back or forward one frame"));
pub const VOLUME: Shortcut = key("↑ ↓", "ArrowUp ArrowDown", n!("Volume up or down"));
pub const MUTE: Shortcut = key("m", "M", n!("Mute"));
pub const SPEED: Shortcut = key("[ ]", "[ ]", n!("Slower or faster"));
pub const SPEED_RESET: Shortcut = key("Backspace", "Backspace", n!("Normal speed"));
pub const REPEAT: Shortcut = key("r", "R", n!("Repeat: off, all, one"));
pub const SHUFFLE: Shortcut = key("s", "S", n!("Shuffle"));
pub const SUBTITLES: Shortcut = key("c", "C", n!("Next subtitle track"));
pub const SUBTITLE_DELAY: Shortcut = key("z x", "Z X", n!("Subtitles 0.1 s earlier or later"));
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub const AUDIO: Shortcut = key("a", "A", n!("Next audio track"));
pub const SNAPSHOT: Shortcut = key("Shift+S", "Shift+S", n!("Save a picture of the screen"));
pub const PLAYLIST: Shortcut = key("l", "L", n!("Show or hide the playlist"));
pub const OPEN: Shortcut = key("o", "O", n!("Open files"));
pub const OPEN_FOLDER: Shortcut = key("Shift+O", "Shift+O", n!("Open a folder"));
pub const OPEN_URL: Shortcut = key("u", "U", n!("Open a web address"));
pub const INFO: Shortcut = key("i", "I", n!("File details"));
pub const FULL_SCREEN: Shortcut = key("f", "F", n!("Full screen"));
#[cfg_attr(not(feature = "web"), allow(dead_code))]
pub const PIP: Shortcut = key("p", "P", n!("Picture-in-picture"));
pub const STATS: Shortcut = key("`", "`", n!("Playback statistics"));
pub const HELP: Shortcut = key("h ?", "H Shift+?", n!("This help"));
pub const CLOSE: Shortcut = key(
    "Esc",
    "Escape",
    n!("Dismiss a message, or close a menu, the statistics, delete mode, or the playlist"),
);

/// Every shortcut active in this build, in the order the help panel lists them.
pub const ALL: &[&Shortcut] = &[
    &PLAY,
    &SEEK,
    &SEEK_LONG_KEYS,
    &ENDS,
    &JUMP,
    &AB_LOOP,
    &TRACKS,
    #[cfg(feature = "desktop")]
    &CHAPTERS,
    &FRAMES,
    &VOLUME,
    &MUTE,
    &SPEED,
    &SPEED_RESET,
    &REPEAT,
    &SHUFFLE,
    &SUBTITLES,
    &SUBTITLE_DELAY,
    #[cfg(feature = "desktop")]
    &AUDIO,
    &PLAYLIST,
    &OPEN,
    &OPEN_FOLDER,
    &OPEN_URL,
    &INFO,
    &FULL_SCREEN,
    &SNAPSHOT,
    #[cfg(feature = "web")]
    &PIP,
    &STATS,
    &HELP,
    &CLOSE,
];

/// Returns the keys of [`ALL`] as `KeyboardEvent.key` gives them, with letters in lower
/// case: the desktop bridge keeps the web view from acting on these, as it cannot wait for
/// [`handle`] to say whether it took a key.
#[cfg(feature = "desktop")]
pub fn bound_keys() -> Vec<String> {
    let mut keys: Vec<String> = ALL
        .iter()
        .flat_map(|shortcut| shortcut.aria.split(' '))
        .map(|key| match key.strip_prefix("Shift+").unwrap_or(key) {
            "Space" => " ".to_string(),
            key if key.chars().count() == 1 => key.to_lowercase(),
            key => key.to_string(),
        })
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// A normalized key press shared by the web and desktop event bridges.
#[cfg_attr(feature = "desktop", derive(serde::Deserialize))]
pub struct KeyPress {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    pub shift: bool,
    pub typing: bool,
}

#[cfg(feature = "web")]
impl KeyPress {
    pub fn from_web(event: &KeyboardEvent) -> Option<Self> {
        if event.default_prevented() {
            return None;
        }
        let typing = event
            .target()
            .and_then(|target| target.dyn_into::<HtmlInputElement>().ok())
            .is_some_and(|input| !matches!(input.type_().as_str(), "range" | "checkbox" | "file"));
        Some(Self {
            key: event.key(),
            ctrl: event.ctrl_key(),
            alt: event.alt_key(),
            meta: event.meta_key(),
            shift: event.shift_key(),
            typing,
        })
    }
}

/// Acts on a key press and returns whether it was a shortcut; keys with Ctrl, Alt, or
/// Meta belong to the host.
pub fn handle(player: Player, event: &KeyPress) -> bool {
    if event.ctrl || event.alt || event.meta || event.typing {
        return false;
    }
    let long = event.shift;
    match event.key.as_str() {
        " " => player.toggle_pause(),
        "ArrowLeft" => player.seek(-if long { SEEK_LONG } else { SEEK_SHORT }),
        "ArrowRight" => player.seek(if long { SEEK_LONG } else { SEEK_SHORT }),
        "Home" => player.seek_fraction(0.0),
        "End" => player.seek_fraction(1.0),
        #[cfg(feature = "desktop")]
        "PageUp" if long => player.step_chapter(false),
        #[cfg(feature = "desktop")]
        "PageDown" if long => player.step_chapter(true),
        "PageUp" => player.go(Step::Previous),
        "PageDown" => player.go(Step::Next),
        "," => player.step_frame(false),
        "." => player.step_frame(true),
        "S" if long => player.snapshot(),
        "O" if long => player.pick(Pick::Folder),
        "ArrowUp" => player.step_volume(true),
        "ArrowDown" => player.step_volume(false),
        "[" => player.step_speed(false),
        "]" => player.step_speed(true),
        "Backspace" => player.set_speed(1.0),
        "?" => player.toggle_menu(Menu::Help),
        "`" => player.toggle_stats(),
        "Escape" => {
            if player.message.peek().is_some() {
                player.dismiss_message();
            } else if player.menu.peek().is_some() {
                player.close_menu();
            } else if *player.show_stats.peek() {
                player.toggle_stats();
            } else if player.selection.peek().is_some() {
                player.stop_deleting();
            } else if *player.show_playlist.peek() {
                player.toggle_playlist();
            } else {
                #[cfg(feature = "desktop")]
                if *player.fullscreen.peek()
                    || dioxus::desktop::window().window.fullscreen().is_some()
                {
                    player.exit_fullscreen();
                    return true;
                }
                return false;
            }
        }
        digit @ ("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") => {
            let tenths = digit.parse::<u8>().unwrap_or_default();
            player.seek_fraction(f64::from(tenths) / 10.0);
        }
        key => match key.to_ascii_lowercase().as_str() {
            "m" => player.toggle_mute(),
            "b" => player.cycle_ab_loop(),
            "r" => player.cycle_repeat(),
            "s" => player.toggle_shuffle(),
            "c" => player.cycle_caption(),
            "z" => player.shift_subtitles(false),
            "x" => player.shift_subtitles(true),
            #[cfg(feature = "desktop")]
            "a" => player.cycle_audio(),
            "l" => player.toggle_playlist(),
            "o" => player.pick(Pick::Files),
            "u" => player.toggle_menu(Menu::Url),
            "i" if player.loaded() => player.toggle_menu(Menu::Info),
            "f" => player.toggle_fullscreen(),
            #[cfg(feature = "web")]
            "p" => player.toggle_pip(),
            "h" => player.toggle_menu(Menu::Help),
            _ => return false,
        },
    }
    true
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn bound_keys_are_the_keys_that_handle_matches() {
        // Space, and the keys that the desktop bridge listed before it took them from `ALL`.
        let mut expected: Vec<String> = "ArrowLeft ArrowRight Home End PageUp PageDown ArrowUp \
             ArrowDown [ ] Backspace ? Escape 0 1 2 3 4 5 6 7 8 9 m b r s c l o i f h \
             , . z x a u `"
            .split_whitespace()
            .map(String::from)
            .chain([" ".to_string()])
            .collect();
        expected.sort();
        assert_eq!(bound_keys(), expected);
    }
}
