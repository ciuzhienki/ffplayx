//! Local files of an import: matching the entries of a playlist to the picked or dropped files
//! and to the disk, telling files apart, and reading them as text.

#[cfg(feature = "desktop")]
use std::path::{Path, PathBuf};

#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::File;

use crate::files::{LocalFile, Picked};
use crate::playlist::format;
use crate::subtitle;

#[cfg(feature = "web")]
pub(super) fn resolve_local_item(picked: &[Picked], location: &str) -> Option<LocalFile> {
    find_file(picked, location)
}

#[cfg(feature = "desktop")]
pub(super) fn resolve_local_item(
    picked: &[Picked],
    location: &str,
    base_dir: Option<&Path>,
) -> Option<LocalFile> {
    let decoded;
    let path_str = if location.starts_with("file://")
        && let Ok(url) = url::Url::parse(location)
        && let Ok(p) = url.to_file_path()
    {
        decoded = p;
        return decoded.is_file().then_some(decoded);
    } else {
        location
    };
    let direct = Path::new(path_str);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    if let Some(base) = base_dir {
        let joined = base.join(path_str);
        if joined.is_file() {
            return Some(joined);
        }
    }
    find_file(picked, location)
}

/// What tells one file on disk from another.
#[cfg(feature = "web")]
pub(super) type FileKey = (String, u64, u64);

#[cfg(feature = "desktop")]
pub(super) type FileKey = PathBuf;

#[cfg(feature = "web")]
pub(super) fn file_key(file: &File) -> FileKey {
    (
        file.name(),
        file.size().to_bits(),
        file.last_modified().to_bits(),
    )
}

#[cfg(feature = "desktop")]
pub(super) fn file_key(file: &Path) -> FileKey {
    std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf())
}

/// Returns whether the browser says `file` is audio or video.
#[cfg(feature = "web")]
pub(super) fn is_media_type(file: &File) -> bool {
    let kind = file.type_();
    kind.starts_with("audio/") || kind.starts_with("video/")
}

/// Extra container/audio extensions that FFmpeg decodes natively on desktop.
#[cfg(feature = "desktop")]
pub(super) fn is_media_type(path: &Path) -> bool {
    const EXTRA: &[&str] = &[
        "aif", "ac3", "alac", "amr", "asf", "au", "avi", "caf", "dff", "divx", "dsf", "dts",
        "eac3", "f4v", "flv", "m2a", "m2ts", "m2v", "m4b", "mp1", "mp2", "mpa", "mpc", "mpeg",
        "mpg", "mts", "mxf", "oga", "ogm", "ra", "rm", "rmvb", "snd", "spx", "tak", "ts", "tta",
        "vob", "wmv", "wtv", "wv", "3gp",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| EXTRA.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

pub(super) fn is_playlist(path: &str) -> bool {
    crate::playlist::extension(path).is_some_and(|ext| {
        ["m3u", "m3u8", "pls"]
            .iter()
            .any(|e| e.eq_ignore_ascii_case(ext))
    })
}

/// Returns the picked media file whose path best matches a playlist location.
pub(super) fn find_file(picked: &[Picked], location: &str) -> Option<LocalFile> {
    let wanted = format::components(location);
    picked
        .iter()
        .filter(|p| !subtitle::has_subtitle_extension(&p.path))
        .map(|p| {
            (
                format::match_score(&wanted, &format::components(&p.path)),
                p,
            )
        })
        .filter(|(score, _)| *score > 0)
        .max_by_key(|(score, _)| *score)
        .map(|(_, p)| p.file.clone())
}

#[cfg(feature = "web")]
pub(super) async fn read_text(file: &File) -> Result<String, String> {
    let text = JsFuture::from(file.text())
        .await
        .map_err(|err| format!("read {}: {err:?}", file.name()))?;
    text.as_string()
        .ok_or_else(|| format!("read {}: not text", file.name()))
}

#[cfg(feature = "desktop")]
pub(super) async fn read_text(path: &Path) -> Result<String, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        std::fs::read_to_string(&path).map_err(|err| format!("read {}: {err}", path.display()))
    })
    .await
    .map_err(|err| err.to_string())?
}
