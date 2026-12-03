//! Files from pickers and drops, including the contents of folders, and audio tag reading.

#[cfg(feature = "desktop")]
use std::path::{Path, PathBuf};

use dioxus::html::FileData;
#[cfg(feature = "web")]
use dioxus::web::WebFileExt;
#[cfg(feature = "web")]
use js_sys::{Array, Function, Promise};
#[cfg(feature = "web")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::{
    DataTransfer, File, FileSystemDirectoryEntry, FileSystemDirectoryReader, FileSystemEntry,
    FileSystemFileEntry,
};

#[cfg(feature = "web")]
use crate::i18n::t;
#[cfg(feature = "desktop")]
use crate::tags::Cover;
use crate::tags::Meta;
#[cfg(feature = "web")]
use crate::tags::{self, Failure, Sparse};

/// The underlying local file handle on this target: a browser `File` on web, or a disk path on desktop.
#[cfg(feature = "web")]
pub type LocalFile = File;

/// The underlying local file handle on this target: a browser `File` on web, or a disk path on desktop.
#[cfg(feature = "desktop")]
pub type LocalFile = PathBuf;

#[derive(Clone)]
pub struct Picked {
    pub path: String,
    pub file: LocalFile,
    pub from_folder: bool,
}

#[cfg(feature = "web")]
pub fn from_picker(files: Vec<FileData>) -> (Vec<Picked>, usize) {
    let mut picked = Vec::new();
    let mut skipped = 0;
    for data in files {
        let Some(file) = data.get_web_file() else {
            skipped += 1;
            continue;
        };
        // Folder picks carry a relative path; single files only have a name.
        let relative = data.path().to_string_lossy().into_owned();
        let path = if relative.is_empty() {
            file.name()
        } else {
            relative
        };
        let from_folder = path.contains('/');
        picked.push(Picked {
            path,
            file,
            from_folder,
        });
    }
    (picked, skipped)
}

#[cfg(feature = "desktop")]
pub fn from_picker(files: Vec<FileData>) -> (Vec<Picked>, usize) {
    let paths: Vec<PathBuf> = files.into_iter().map(|f| f.path()).collect();
    from_paths(paths)
}

/// Expands `paths` (files and folders) into sorted [`Picked`] items, counting unreadable entries.
#[cfg(feature = "desktop")]
pub fn from_paths(paths: Vec<PathBuf>) -> (Vec<Picked>, usize) {
    let mut picked = Vec::new();
    let mut skipped = 0;
    let mut visited = std::collections::HashSet::new();
    for path in paths {
        if path.is_dir() {
            let base = path.parent().unwrap_or(&path);
            collect_dir(&path, base, &mut visited, &mut picked, &mut skipped);
        } else if path.is_file() {
            let display = path.to_string_lossy().into_owned();
            picked.push(Picked {
                path: display,
                file: path,
                from_folder: false,
            });
        } else {
            skipped += 1;
        }
    }
    (picked, skipped)
}

#[cfg(feature = "desktop")]
fn collect_dir(
    dir: &Path,
    base: &Path,
    visited: &mut std::collections::HashSet<PathBuf>,
    out: &mut Vec<Picked>,
    skipped: &mut usize,
) {
    // Guard against symlink cycles while still following normal directory symlinks.
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !visited.insert(canonical) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        *skipped += 1;
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        if path.is_dir() {
            collect_dir(&path, base, visited, out, skipped);
        } else if path.is_file() {
            let display = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(Picked {
                path: display,
                file: path,
                from_folder: true,
            });
        }
    }
}

/// Returns the files and folders of a drop.
///
/// Call it inside the drop handler: the browser empties the transfer once the handler returns.
#[cfg(feature = "web")]
pub fn dropped_entries(transfer: &DataTransfer) -> Vec<FileSystemEntry> {
    let items = transfer.items();
    (0..items.length())
        .filter_map(|i| items.get(i))
        .filter(|item| item.kind() == "file")
        .filter_map(|item| item.webkit_get_as_entry().ok().flatten())
        .collect()
}

/// Reads dropped entries and every file inside dropped folders; returns the files and how many could not be read.
///
/// Paths are relative to the drop, as `Music/album/song.flac`, like a folder picker gives.
#[cfg(feature = "web")]
pub async fn read_entries(entries: Vec<FileSystemEntry>) -> (Vec<Picked>, usize) {
    let mut picked = Vec::new();
    let mut skipped = 0;
    let mut pending = entries;
    while let Some(entry) = pending.pop() {
        if entry.is_directory() {
            let reader = entry
                .unchecked_into::<FileSystemDirectoryEntry>()
                .create_reader();
            // Each call returns one batch, about 100 entries in Chrome, until it returns none.
            loop {
                match read_batch(&reader).await {
                    Ok(batch) if !batch.is_empty() => pending.extend(batch),
                    Ok(_) => break,
                    Err(_) => {
                        skipped += 1;
                        break;
                    }
                }
            }
        } else if entry.is_file() {
            let path = entry.full_path().trim_start_matches('/').to_string();
            let from_folder = path.contains('/');
            match file_of(&entry.unchecked_into()).await {
                Ok(file) => picked.push(Picked {
                    path,
                    file,
                    from_folder,
                }),
                Err(_) => skipped += 1,
            }
        }
    }
    (picked, skipped)
}

#[cfg(feature = "web")]
async fn read_batch(reader: &FileSystemDirectoryReader) -> Result<Vec<FileSystemEntry>, JsValue> {
    let mut started = Ok(());
    let promise = Promise::new(&mut |resolve: Function, reject: Function| {
        started = reader.read_entries_with_callback_and_callback(&resolve, &reject);
    });
    started?;
    let batch: Array = JsFuture::from(promise).await?.unchecked_into();
    Ok(batch.iter().map(JsValue::unchecked_into).collect())
}

/// How much of a file's start and end to load before parsing its tags; most tags and audio headers sit there.
#[cfg(feature = "web")]
const TAG_HEAD: u64 = 256 * 1024;
#[cfg(feature = "web")]
const TAG_TAIL: u64 = 128 * 1024;

/// How much more to load each time the tag reader asks for bytes it does not have.
#[cfg(feature = "web")]
const TAG_CHUNK: u64 = 256 * 1024;

/// The most of one file the tag reader may load, so a file whose tags never end is not read whole.
#[cfg(feature = "web")]
const TAG_LIMIT: usize = 16 * 1024 * 1024;

/// Reads the tags of `file`, loading only the parts the reader asks for. Returns `None` for a kind of file whose tags cannot be read, such as `Matroska`.
#[cfg(feature = "web")]
pub async fn read_tags(file: &File) -> Option<Result<Meta, String>> {
    let size = file.size() as u64;
    let mut sparse = Sparse::new(size);
    let loads = [
        (0, TAG_HEAD.min(size)),
        (size.saturating_sub(TAG_TAIL), size),
    ];
    for (start, end) in loads {
        if let Err(err) = load(&mut sparse, file, start, end).await {
            return Some(Err(err));
        }
    }
    loop {
        match tags::parse(&mut sparse) {
            Ok(meta) => return Some(Ok(meta)),
            Err(Failure::Unsupported) => return None,
            Err(Failure::Broken(err)) => return Some(Err(err)),
            Err(Failure::NeedsBytes(_)) if sparse.loaded() >= TAG_LIMIT => {
                return Some(Err(t!(
                    "the tags need more than {size} MiB of the file",
                    size = TAG_LIMIT / 1024 / 1024
                )));
            }
            Err(Failure::NeedsBytes(offset)) => {
                let end = (offset + TAG_CHUNK).min(sparse.size());
                if let Err(err) = load(&mut sparse, file, offset, end).await {
                    return Some(Err(err));
                }
            }
        }
    }
}

/// Reads tags from a file on disk using `lofty` first, falling back to FFmpeg for containers such as `Matroska`, WebM, and WMA.
#[cfg(feature = "desktop")]
pub async fn read_tags(path: &Path) -> Option<Result<Meta, String>> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || read_tags_sync(&path))
        .await
        .ok()
        .flatten()
}

#[cfg(feature = "desktop")]
fn read_tags_sync(path: &Path) -> Option<Result<Meta, String>> {
    use lofty::config::ParseOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::prelude::{Accessor, ItemKey};
    use lofty::probe::Probe;

    if let Ok(probe) = Probe::open(path)
        && let Ok(probe) = probe
            .options(ParseOptions::new().read_cover_art(true))
            .guess_file_type()
        && probe.file_type().is_some()
        && let Ok(file) = probe.read()
    {
        let properties = file.properties();
        let duration = properties.duration().as_secs_f64();
        let mut meta = Meta {
            format: Some(format!("{:?}", file.file_type()).to_uppercase()),
            sample_rate: properties.sample_rate(),
            bit_depth: properties.bit_depth(),
            channels: properties.channels(),
            bitrate: properties.audio_bitrate().or(properties.overall_bitrate()),
            duration: (duration > 0.0).then_some(duration),
            ..Meta::default()
        };
        if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
            let text = |value: Option<std::borrow::Cow<'_, str>>| {
                value
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            };
            meta.title = text(tag.title());
            meta.artist = text(tag.artist());
            meta.album = text(tag.album());
            meta.album_artist = tag
                .get_string(ItemKey::AlbumArtist)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
            meta.track = tag.track().map(|n| (n, tag.track_total()));
            meta.disc = tag.disk().map(|n| (n, tag.disk_total()));
            meta.date = tag.date().map(|d| d.to_string());
            meta.genre = text(tag.genre());
            meta.comment = text(tag.comment());
            let pictures = tag.pictures();
            let cover = pictures
                .iter()
                .find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront)
                .or_else(|| pictures.first());
            meta.cover = cover.map(|p| Cover {
                mime: p
                    .mime_type()
                    .map_or("image/jpeg", |m| m.as_str())
                    .to_string(),
                data: p.data().to_vec(),
            });
        }
        // `lofty` reads the tags of some files whose length it cannot tell, such as a video in an MP4 file; FFmpeg then measures it, as for any file it plays.
        if meta.duration.is_none() {
            meta.duration = ffplayx::engine::meta::probe(path)
                .ok()
                .and_then(|p| p.duration);
        }
        return Some(Ok(meta));
    }

    match ffplayx::engine::meta::probe(path) {
        Ok(p) => Some(Ok(Meta {
            title: p.title,
            artist: p.artist,
            album: p.album,
            album_artist: p.album_artist,
            track: p.track,
            disc: p.disc,
            date: p.date,
            genre: p.genre,
            comment: p.comment,
            format: p.format,
            sample_rate: p.sample_rate,
            bit_depth: p.bit_depth,
            channels: p.channels,
            bitrate: p.bitrate,
            duration: p.duration,
            cover: p.cover.map(|(mime, data)| Cover { mime, data }),
        })),
        Err(err) => Some(Err(err)),
    }
}

#[cfg(feature = "web")]
async fn load(sparse: &mut Sparse, file: &File, start: u64, end: u64) -> Result<(), String> {
    let read = |err: JsValue| {
        t!(
            "cannot read the file: {reason}",
            reason = format!("{err:?}")
        )
    };
    let buffer = file
        .slice_with_f64_and_f64(start as f64, end as f64)
        .map_err(read)?
        .array_buffer();
    let buffer = JsFuture::from(buffer).await.map_err(read)?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    // A file that moved reads as empty; the parser then fails on the missing bytes.
    if bytes.len() as u64 != end - start {
        return Err(t!("the file was moved, renamed, or deleted since it was added").into());
    }
    sparse.insert(start, bytes);
    Ok(())
}

#[cfg(feature = "web")]
async fn file_of(entry: &FileSystemFileEntry) -> Result<File, JsValue> {
    let promise = Promise::new(&mut |resolve: Function, reject: Function| {
        entry.file_with_callback_and_callback(&resolve, &reject);
    });
    Ok(JsFuture::from(promise).await?.unchecked_into())
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use crate::test_media::TestMedia;
    use ffplayx::noted::OrNote;

    #[test]
    fn marks_walked_folder_entries_distinct_from_standalone_files() {
        let root = std::env::temp_dir().join(format!("ffplayx-files-test-{}", std::process::id()));
        let dir = root.join("0");
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("a.flac");
        let list = dir.join("list.m3u8");
        std::fs::write(&song, b"").unwrap();
        std::fs::write(&list, b"#EXTM3U\na.flac\n").unwrap();

        let (folder_picked, skipped) = from_paths(vec![dir.clone()]);
        assert_eq!(skipped, 0);
        assert_eq!(folder_picked.len(), 2);
        assert!(folder_picked.iter().all(|p| p.from_folder));

        let (file_picked, skipped) = from_paths(vec![list.clone()]);
        assert_eq!(skipped, 0);
        assert_eq!(file_picked.len(), 1);
        assert!(!file_picked[0].from_folder);

        std::fs::remove_dir_all(&root).or_note("remove the test folder");
    }

    #[test]
    fn missing_paths_are_skipped_and_folders_list_their_files_in_order() {
        let media = TestMedia::new("files-walk");
        let album = media.path("album");
        std::fs::create_dir_all(album.join("disc 2")).unwrap();
        for name in ["b.wav", "a.wav", "disc 2/c.wav"] {
            std::fs::write(album.join(name), b"").unwrap();
        }
        let (picked, skipped) = from_paths(vec![album.clone(), media.path("gone.wav")]);
        assert_eq!(skipped, 1);
        let paths: Vec<_> = picked.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["album/a.wav", "album/b.wav", "album/disc 2/c.wav"]);
    }

    #[test]
    fn tags_and_cover_come_from_the_file() {
        let media = TestMedia::new("files-tags");
        let flac = media.tagged_flac("song.flac");
        let meta = read_tags_sync(&flac).unwrap().unwrap();
        assert_eq!(meta.title.as_deref(), Some("Song"));
        assert_eq!(meta.artist.as_deref(), Some("Band"));
        assert_eq!(meta.album.as_deref(), Some("Album"));
        assert_eq!(meta.track, Some((3, Some(12))));
        assert_eq!(meta.format.as_deref(), Some("FLAC"));
        assert!(meta.duration.is_some_and(|d| (d - 1.0).abs() < 0.05));
        let cover = meta.cover.expect("cover");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(&cover.data[1..4], b"PNG");
    }

    #[test]
    fn ffmpeg_reads_what_lofty_does_not_and_broken_files_fail() {
        let media = TestMedia::new("files-probe");
        let clip = media.clip("clip.mkv");
        let meta = read_tags_sync(&clip).unwrap().unwrap();
        assert!(
            meta.duration.is_some_and(|d| (d - 2.0).abs() < 0.1),
            "{:?}",
            meta.duration
        );
        assert_eq!(meta.channels, Some(1));

        let broken = media.write("broken.wav", "not audio\n");
        assert!(read_tags_sync(&broken).unwrap().is_err());
    }
}
