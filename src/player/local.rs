use std::collections::HashMap;
#[cfg(feature = "desktop")]
use std::path::{Path, PathBuf};

#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::File;

use crate::files::{LocalFile, Picked};
use crate::i18n::t;
use crate::media_types::{self, Kind};
use crate::playlist::format::{self, Item};
use crate::subtitle;

/// An import or a retry looks up many entries in the same set of picked files.
/// Only build the index if a location cannot be resolved directly on disk.
pub(super) struct FileIndex<'a> {
    picked: &'a [Picked],
    names: Option<HashMap<String, Vec<Candidate<'a>>>>,
}

struct Candidate<'a> {
    parts: Vec<String>,
    file: &'a LocalFile,
}

impl<'a> FileIndex<'a> {
    pub(super) fn new(picked: &'a [Picked]) -> Self {
        Self {
            picked,
            names: None,
        }
    }

    pub(super) fn resolve(
        &mut self,
        location: &str,
        #[cfg(feature = "desktop")] base_dir: Option<&Path>,
    ) -> Option<LocalFile> {
        #[cfg(feature = "desktop")]
        {
            if location.starts_with("file://")
                && let Ok(url) = url::Url::parse(location)
                && let Ok(path) = url.to_file_path()
            {
                return path.is_file().then_some(path);
            }
            let direct = Path::new(location);
            if direct.is_file() {
                return Some(direct.to_path_buf());
            }
            if let Some(base) = base_dir
                && !direct.is_absolute()
            {
                let joined = base.join(direct);
                if joined.is_file() {
                    return Some(joined);
                }
            }
        }
        self.find(location)
    }

    pub(super) fn find(&mut self, location: &str) -> Option<LocalFile> {
        let names = self.names.get_or_insert_with(|| {
            let mut names = HashMap::new();
            for picked in self.picked {
                if subtitle::has_subtitle_extension(&picked.path) {
                    continue;
                }
                let parts = format::components(&picked.path);
                if let Some(name) = parts.last() {
                    names
                        .entry(name.to_ascii_lowercase())
                        .or_insert_with(Vec::new)
                        .push(Candidate {
                            parts,
                            file: &picked.file,
                        });
                }
            }
            names
        });
        if names.is_empty() {
            return None;
        }
        let wanted = format::components(location);
        // Ties still go to the last file picked, in the same order as the original list.
        names
            .get(&wanted.last()?.to_ascii_lowercase())?
            .iter()
            .max_by_key(|c| format::match_score(&wanted, &c.parts))
            .map(|c| c.file.clone())
    }
}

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

/// Whether a picked file is media that this app opens, by the table of media types; in the browser, also a file of an extension that the table lacks, of a media type that the system gives it.
pub(super) fn is_media(picked: &Picked) -> bool {
    #[cfg(feature = "web")]
    if media_types::kind(&picked.path).is_none() {
        let kind = picked.file.type_();
        return kind.starts_with("audio/") || kind.starts_with("video/");
    }
    media_types::is_media(&picked.path)
}

pub(super) fn is_playlist(path: &str) -> bool {
    media_types::kind(path) == Some(Kind::Playlist)
}

/// Reads the entries of a playlist file, whose kind `name` tells, or says why the import fails.
pub(super) async fn read_playlist(file: &LocalFile, name: &str) -> Result<Vec<Item>, String> {
    read_text(file)
        .await
        .and_then(|text| format::parse(name, &text))
        .map_err(|err| t!("cannot import the playlist: {reason}", reason = err))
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

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn indexed_matches_keep_directory_priority_case_folding_and_pick_order() {
        let picked = [
            "A/My Song.ogg",
            "B/My Song.ogg",
            "C/MY SONG.OGG",
            "C/text.srt",
        ]
        .map(|path| Picked {
            path: path.into(),
            file: path.into(),
            from_folder: true,
        });
        let mut index = FileIndex::new(&picked);
        assert_eq!(
            index.find(r"D:\old\a\my song.ogg"),
            Some(picked[0].file.clone())
        );
        assert_eq!(
            index.find("file:///old/b/My%20Song.ogg"),
            Some(picked[1].file.clone())
        );
        assert_eq!(index.find("My Song.ogg"), Some(picked[2].file.clone()));
        assert_eq!(index.find("C/text.srt"), None);
        assert_eq!(index.find("other.ogg"), None);
        assert_eq!(index.find("./"), None);
    }
}
