//! Settings kept between visits: `localStorage` in the browser, or a plain-text config file
//! under `$XDG_CONFIG_HOME/ffplayx/settings` on desktop.

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "web")]
use wasm_bindgen::JsValue;

#[cfg(feature = "web")]
use super::describe_js;
use super::{Player, Side};
use crate::i18n::t;

/// Where the visuals preference is kept between visits.
pub(super) const VISUALS_KEY: &str = "ffplayx.visuals";

/// Where whether videos show the visuals instead of their picture is kept.
pub(super) const VISUALS_ON_VIDEOS_KEY: &str = "ffplayx.visuals-on-videos";

/// Where whether shuffle is on is kept. It starts off: files and folders keep their names'
/// order, which is an album's order, and playlists keep theirs.
pub(super) const SHUFFLE_KEY: &str = "ffplayx.shuffle";

/// Where the playlist side is kept between visits.
pub(super) const SIDE_KEY: &str = "ffplayx.playlist-side";

/// Returns the value an earlier visit saved under `key`; storage may be blocked.
#[cfg(feature = "web")]
pub(super) fn saved_item(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

/// Returns the value an earlier run saved under `key` from the desktop config file.
#[cfg(feature = "desktop")]
pub(super) fn saved_item(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(config_file()?).ok()?;
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
}

/// Returns `%APPDATA%\ffplayx\settings`.
#[cfg(all(feature = "desktop", windows))]
fn config_file() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(|d| std::path::PathBuf::from(d).join("ffplayx").join("settings"))
}

/// Returns `$XDG_CONFIG_HOME/ffplayx/settings`, or `~/.config/ffplayx/settings`.
#[cfg(all(feature = "desktop", not(windows)))]
fn config_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("ffplayx").join("settings"))
}

impl Player {
    /// Saves `value` under `key` for the next visit; the first time storage refuses, it
    /// says that settings will not be kept.
    pub(super) fn save_item(self, key: &str, value: &str) {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if let Err(reason) = store_item(key, value)
            && !WARNED.swap(true, Ordering::Relaxed)
        {
            #[cfg(feature = "web")]
            self.warn(t!(
                "settings will not be kept after this visit: the browser blocks storage ({reason})",
                reason
            ));
            #[cfg(feature = "desktop")]
            self.warn(t!(
                "settings will not be kept: cannot write the settings file ({reason})",
                reason
            ));
        }
    }
}

#[cfg(feature = "web")]
fn store_item(key: &str, value: &str) -> Result<(), String> {
    web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window"))
        .and_then(|w| w.local_storage())
        .and_then(|s| s.ok_or_else(|| JsValue::from_str("no storage")))
        .and_then(|s| s.set_item(key, value))
        .map_err(|err| describe_js(&err))
}

#[cfg(feature = "desktop")]
fn store_item(key: &str, value: &str) -> Result<(), String> {
    let path = config_file().ok_or_else(|| "no config directory".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut lines: Vec<(String, String)> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    match lines.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value.to_string(),
        None => lines.push((key.to_string(), value.to_string())),
    }
    let body: String = lines.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    std::fs::write(&path, body).map_err(|e| e.to_string())
}

/// Returns the playlist side saved by an earlier visit.
pub(super) fn saved_side() -> Option<Side> {
    match saved_item(SIDE_KEY)?.as_str() {
        "left" => Some(Side::Left),
        "right" => Some(Side::Right),
        _ => None,
    }
}
