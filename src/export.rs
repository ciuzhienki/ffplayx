//! Saves the playlist as an M3U8 file whose paths players can follow.
//!
//! On the web, browsers hide disk paths, so the playlist goes into a picked folder via the
//! File System Access API or downloads with paths relative to the shared folder. On desktop,
//! a native save dialog writes the file directly with paths relative to its folder.

#[cfg(feature = "desktop")]
use std::path::{Component, Path, PathBuf};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use js_sys::{Function, Object, Promise, Reflect};
#[cfg(feature = "web")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::{
    Blob, BlobPropertyBag, File, FileSystemDirectoryHandle, FileSystemFileHandle,
    FileSystemGetFileOptions, FileSystemWritableFileStream, HtmlAnchorElement,
};

use crate::files::LocalFile;
use crate::i18n::t;
#[cfg(feature = "web")]
use crate::player::ObjectUrl;
use crate::player::{Media, Player, subtitle_file};
use crate::playlist::format::{self, Item};
#[cfg(feature = "web")]
use ffplayx::noted::OrNote;

const FILE_NAME: &str = "playlist";

/// An entry to export: its item, the file it plays when it is a local file, and its own
/// subtitle files with where they were picked from.
struct Row {
    item: Item,
    file: Option<LocalFile>,
    subtitles: Vec<(String, LocalFile)>,
}

impl Player {
    /// Saves the playlist; call it from a click, since the picker needs one on the web.
    pub fn export(self) {
        let picked = self.picked.peek();
        let rows: Vec<Row> = self
            .playlist
            .peek()
            .items()
            .map(|e| Row {
                item: Item {
                    location: e.path.clone(),
                    title: Some(e.name()),
                    duration: e.duration,
                    subtitles: Vec::new(),
                },
                file: match &e.media {
                    Media::File(file) => Some(file.clone()),
                    _ => None,
                },
                subtitles: e
                    .subtitles
                    .iter()
                    .filter_map(subtitle_file)
                    .map(|file| {
                        let location = picked
                            .iter()
                            .find(|p| p.file == *file)
                            .map_or_else(|| file_name(file), |p| p.path.clone());
                        (location, file.clone())
                    })
                    .collect(),
            })
            .collect();
        drop(picked);
        if rows.is_empty() {
            self.say(t!("nothing to export"));
            return;
        }
        #[cfg(feature = "web")]
        match pick_folder() {
            Some(Ok(picked)) => {
                spawn_forever(async move {
                    match JsFuture::from(picked).await {
                        Ok(folder) => self.save_into(folder.unchecked_into(), rows).await,
                        // Closing the picker rejects with an AbortError; that needs no notice.
                        Err(err) if is_abort(&err) => {}
                        Err(err) => {
                            self.warn(t!("cannot export: {reason}", reason = describe(&err)))
                        }
                    }
                });
            }
            Some(Err(err)) => self.warn(t!("cannot export: {reason}", reason = describe(&err))),
            None => self.download(rows),
        }
        #[cfg(feature = "desktop")]
        spawn_forever(async move {
            let Some(handle) = rfd::AsyncFileDialog::new()
                .set_file_name(format!("{FILE_NAME}.m3u8"))
                .add_filter("M3U8", &["m3u8"])
                .save_file()
                .await
            else {
                return;
            };
            let dest = handle.path().to_path_buf();
            let base = dest.parent().unwrap_or(Path::new("."));
            let items: Vec<Item> = rows
                .into_iter()
                .map(|mut row| {
                    if let Some(path) = &row.file {
                        row.item.location = relative_path(base, path);
                    }
                    row.item.subtitles = row
                        .subtitles
                        .iter()
                        .map(|(_, path)| relative_path(base, path))
                        .collect();
                    row.item
                })
                .collect();
            let count = items.len();
            let text = format::write_m3u8(&items);
            match std::fs::write(&dest, text) {
                Ok(()) => self.say(t!(
                    "saved {place}; entries: {count}",
                    place = dest.display(),
                    count
                )),
                Err(err) => self.warn(t!("cannot export: {reason}", reason = err)),
            }
        });
    }

    /// Writes the playlist into `folder` with each track's path inside it.
    #[cfg(feature = "web")]
    async fn save_into(self, folder: FileSystemDirectoryHandle, mut rows: Vec<Row>) {
        let mut outside = 0;
        for row in &mut rows {
            let Some(file) = &row.file else {
                continue;
            };
            match locate(&folder, &row.item.location, file.size()).await {
                Some(path) => row.item.location = path,
                None => outside += 1,
            }
            // A subtitle outside the folder is left out, as no player would find it.
            for (location, file) in &row.subtitles {
                if let Some(path) = locate(&folder, location, file.size()).await {
                    row.item.subtitles.push(path);
                }
            }
        }
        let items: Vec<Item> = rows.into_iter().map(|r| r.item).collect();
        let text = format::write_m3u8(&items);
        match write_new_file(&folder, &text).await {
            Ok(name) => {
                let place = format!("{}/{name}", folder.name());
                if outside == 0 {
                    self.say(t!(
                        "saved {place}; entries: {count}",
                        place,
                        count = items.len()
                    ));
                } else {
                    self.warn(t!(
                        "saved {place}, but these files are not inside {folder}, so players will miss them: {outside} of {total}",
                        place,
                        folder = folder.name(),
                        outside,
                        total = items.len()
                    ));
                }
            }
            Err(err) => self.warn(t!("cannot export: {reason}", reason = describe(&err))),
        }
    }

    /// Downloads the playlist with paths relative to the folder all tracks share.
    #[cfg(feature = "web")]
    fn download(mut self, rows: Vec<Row>) {
        let paths: Vec<Vec<String>> = rows
            .iter()
            .filter(|r| r.file.is_some())
            .map(|r| format::components(&r.item.location))
            .collect();
        let shared = shared_folder(&paths);
        let items: Vec<Item> = rows
            .into_iter()
            .map(|mut r| {
                let inside = |location: &str| {
                    let parts = format::components(location);
                    parts
                        .strip_prefix(shared.as_slice())
                        .unwrap_or(&parts)
                        .join("/")
                };
                if r.file.is_some() {
                    r.item.location = inside(&r.item.location);
                }
                r.item.subtitles = r.subtitles.iter().map(|(l, _)| inside(l)).collect();
                r.item
            })
            .collect();
        let text = format::write_m3u8(&items);
        let options = BlobPropertyBag::new();
        options.set_type("audio/x-mpegurl");
        let parts = js_sys::Array::of1(&text.into());
        let url = Blob::new_with_str_sequence_and_options(&parts, &options)
            .map_err(|err| describe(&err))
            .and_then(|blob| ObjectUrl::new(&blob));
        let link = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.create_element("a").ok())
            .and_then(|a| a.dyn_into::<HtmlAnchorElement>().ok());
        match (url, link) {
            (Ok(url), Some(link)) => {
                link.set_href(url.url());
                link.set_download(&format!("{FILE_NAME}.m3u8"));
                link.click();
                // Keep the URL alive until the next export so the download can finish.
                self.export.set(Some(url));
                let file = format!("{FILE_NAME}.m3u8");
                self.say(match shared.last() {
                    Some(folder) => t!(
                        "downloaded {file}: move it into the {folder} folder so players find the tracks",
                        file,
                        folder
                    ),
                    None => t!(
                        "downloaded {file}: move it next to the tracks so players find them",
                        file
                    ),
                });
            }
            (Err(err), _) => self.warn(t!("cannot export: {reason}", reason = err)),
            (_, None) => self.warn(t!("cannot export: {reason}", reason = "no document")),
        }
    }
}

/// Returns the name of `file`, for a subtitle whose picked path is gone.
fn file_name(file: &LocalFile) -> String {
    #[cfg(feature = "web")]
    {
        file.name()
    }
    #[cfg(feature = "desktop")]
    {
        file.to_string_lossy().into_owned()
    }
}

/// Returns `target` relative to `base` using forward slashes, or `target` as-is if roots differ.
#[cfg(feature = "desktop")]
fn relative_path(base: &Path, target: &Path) -> String {
    let base = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let target = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let base_parts: Vec<Component<'_>> = base.components().collect();
    let target_parts: Vec<Component<'_>> = target.components().collect();
    let shared = base_parts
        .iter()
        .zip(&target_parts)
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        return target.to_string_lossy().replace('\\', "/");
    }
    let mut rel = PathBuf::new();
    for _ in shared..base_parts.len() {
        rel.push("..");
    }
    for part in target_parts.iter().skip(shared) {
        rel.push(part.as_os_str());
    }
    rel.to_string_lossy().replace('\\', "/")
}

/// Opens Chromium's folder picker for writing; `None` where browsers have none.
#[cfg(feature = "web")]
fn pick_folder() -> Option<Result<Promise, JsValue>> {
    let window = web_sys::window()?;
    let picker = Reflect::get(&window, &"showDirectoryPicker".into())
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let options = Object::new();
    // The picker remembers the folder chosen last time under this id.
    Reflect::set(&options, &"id".into(), &"ffplayx-playlist".into()).or_note("set the picker's id");
    Reflect::set(&options, &"mode".into(), &"readwrite".into()).or_note("set the picker's mode");
    Some(
        picker
            .call1(&window, &options)
            .and_then(|p| p.dyn_into::<Promise>()),
    )
}

/// Returns the path inside `folder` of the picked file at `location` with `size` bytes.
#[cfg(feature = "web")]
async fn locate(folder: &FileSystemDirectoryHandle, location: &str, size: f64) -> Option<String> {
    let parts = format::components(location);
    for skip in 0..parts.len() {
        let Some(tail) = parts.get(skip..) else {
            break;
        };
        if let Some(file) = open(folder, tail).await
            && file.size() == size
        {
            return Some(tail.join("/"));
        }
    }
    None
}

/// Opens the file at `path` inside `folder`, if there is one.
#[cfg(feature = "web")]
async fn open(folder: &FileSystemDirectoryHandle, path: &[String]) -> Option<File> {
    let (name, dirs) = path.split_last()?;
    let mut dir = folder.clone();
    for part in dirs {
        dir = JsFuture::from(dir.get_directory_handle(part))
            .await
            .ok()?
            .unchecked_into();
    }
    let handle: FileSystemFileHandle = JsFuture::from(dir.get_file_handle(name))
        .await
        .ok()?
        .unchecked_into();
    JsFuture::from(handle.get_file())
        .await
        .ok()?
        .dyn_into()
        .ok()
}

/// Writes `text` into a new file in `folder` and returns its name; an existing playlist
/// is never replaced.
#[cfg(feature = "web")]
async fn write_new_file(folder: &FileSystemDirectoryHandle, text: &str) -> Result<String, JsValue> {
    let mut n = 1;
    let name = loop {
        let name = if n == 1 {
            format!("{FILE_NAME}.m3u8")
        } else {
            format!("{FILE_NAME}-{n}.m3u8")
        };
        if JsFuture::from(folder.get_file_handle(&name)).await.is_err() {
            break name;
        }
        n += 1;
    };
    let options = FileSystemGetFileOptions::new();
    options.set_create(true);
    let handle: FileSystemFileHandle =
        JsFuture::from(folder.get_file_handle_with_options(&name, &options))
            .await?
            .unchecked_into();
    let stream: FileSystemWritableFileStream = JsFuture::from(handle.create_writable())
        .await?
        .unchecked_into();
    JsFuture::from(stream.write_with_str(text)?).await?;
    JsFuture::from(stream.close()).await?;
    Ok(name)
}

/// Returns the leading folders that all `paths` share.
#[cfg(any(feature = "web", test))]
fn shared_folder(paths: &[Vec<String>]) -> Vec<String> {
    let Some(first) = paths.first() else {
        return Vec::new();
    };
    // The last part of a path is the file, never a folder.
    let folders = |path: &[String]| {
        let mut parts = path.to_vec();
        parts.pop();
        parts
    };
    let mut shared = folders(first);
    for path in paths.iter().skip(1) {
        let folders = folders(path);
        let same = shared
            .iter()
            .zip(&folders)
            .take_while(|(a, b)| a == b)
            .count();
        shared.truncate(same);
    }
    shared
}

#[cfg(feature = "web")]
fn is_abort(err: &JsValue) -> bool {
    Reflect::get(err, &"name".into())
        .ok()
        .and_then(|n| n.as_string())
        .is_some_and(|n| n == "AbortError")
}

/// Returns a short description of a JavaScript error.
#[cfg(feature = "web")]
fn describe(err: &JsValue) -> String {
    Reflect::get(err, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("{err:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<Vec<String>> {
        list.iter().map(|p| format::components(p)).collect()
    }

    #[test]
    fn shared_folder_is_the_common_leading_folders() {
        assert_eq!(
            shared_folder(&paths(&["Music/a/1.flac", "Music/a/2.flac"])),
            ["Music", "a"]
        );
        assert_eq!(
            shared_folder(&paths(&["Music/a/1.flac", "Music/b/2.flac"])),
            ["Music"]
        );
        assert!(shared_folder(&paths(&["1.flac", "Music/2.flac"])).is_empty());
        assert!(shared_folder(&[]).is_empty());
    }
}
