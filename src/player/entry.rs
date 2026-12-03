//! Playlist entries and what they hold: where they play from, their tags, and the cover
//! URLs and subtitle tracks made for them.

#[cfg(feature = "desktop")]
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "web")]
use web_sys::{Blob, File, Url};

use crate::files::LocalFile;
#[cfg(feature = "desktop")]
use crate::subtitle::Cue;
use crate::tags::Meta;
#[cfg(feature = "web")]
use ffplayx::noted::OrNote;

/// Where a playlist entry plays from.
#[derive(Clone, PartialEq)]
pub enum Media {
    File(LocalFile),
    Url(String),
    /// Named by an imported playlist but not among the picked files yet.
    Missing,
}

/// A subtitle attached directly to an entry (such as from a URL query or CLI `-c`).
#[cfg(feature = "web")]
pub type AttachedSubtitle = File;

/// A subtitle attached directly to an entry on desktop from a disk path or fetched text.
#[cfg(feature = "desktop")]
#[derive(Clone, PartialEq)]
pub enum AttachedSubtitle {
    File(PathBuf),
    Text { name: String, body: String },
}

/// Returns the file of a subtitle that belongs to an entry, unless it came from a web
/// address.
pub fn subtitle_file(subtitle: &AttachedSubtitle) -> Option<&LocalFile> {
    #[cfg(feature = "web")]
    {
        Some(subtitle)
    }
    #[cfg(feature = "desktop")]
    {
        match subtitle {
            AttachedSubtitle::File(path) => Some(path),
            AttachedSubtitle::Text { .. } => None,
        }
    }
}

/// A playlist entry.
#[derive(Clone, PartialEq)]
pub struct Entry {
    /// Tells entries apart while the playlist reorders them.
    pub id: u64,
    /// The relative path of a picked file, or the location written in a playlist.
    pub path: String,
    pub title: Option<String>,
    /// Length in seconds, once known.
    pub duration: Option<f64>,
    pub media: Media,
    /// Why the entry failed to play; the playlist then skips it unless it is chosen.
    pub broken: Option<String>,
    pub tags: Tags,
    /// Subtitle files that belong to the entry whatever their names, as the page's address
    /// or CLI `-c` gives them; picked subtitles are matched by name instead.
    pub subtitles: Vec<AttachedSubtitle>,
}

/// What is known of an entry's tags.
#[derive(Clone, PartialEq)]
pub enum Tags {
    /// Not read yet, or not readable at all, as for web addresses.
    Unread,
    Read(Rc<Meta>),
    /// The file is of a kind whose tags the player does not read, such as `Matroska`.
    Unsupported,
    Failed(String),
}

impl Entry {
    pub(super) fn new(
        path: String,
        title: Option<String>,
        duration: Option<f64>,
        media: Media,
    ) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            path,
            title,
            duration,
            media,
            broken: None,
            tags: Tags::Unread,
            subtitles: Vec::new(),
        }
    }

    /// Returns whether the playlist may move to the entry by itself.
    pub fn playable(&self) -> bool {
        self.broken.is_none()
    }

    /// Returns the tags, if they were read.
    pub fn meta(&self) -> Option<&Meta> {
        match &self.tags {
            Tags::Read(meta) => Some(meta),
            _ => None,
        }
    }

    /// Returns "artist -- title" from the tags, or the title a playlist gave, or the file
    /// name without folders.
    pub fn name(&self) -> String {
        self.meta()
            .and_then(Meta::display_name)
            .or_else(|| self.title.clone())
            .unwrap_or_else(|| {
                let path = self.path.trim_end_matches(['/', '\\']);
                path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
            })
    }
}

/// An object URL on web (revoked on drop) or a custom asset URL on desktop.
pub struct ObjectUrl(String);

impl ObjectUrl {
    #[cfg(feature = "web")]
    pub fn new(blob: &Blob) -> Result<Self, String> {
        Url::create_object_url_with_blob(blob)
            .map(Self)
            .map_err(|err| format!("{err:?}"))
    }

    #[cfg(feature = "desktop")]
    pub fn from_asset(url: String) -> Self {
        Self(url)
    }

    pub fn url(&self) -> &str {
        &self.0
    }
}

#[cfg(feature = "web")]
impl Drop for ObjectUrl {
    fn drop(&mut self) {
        Url::revoke_object_url(&self.0).or_note("revoke an object address");
    }
}

/// The backing source of a subtitle track on desktop.
#[cfg(feature = "desktop")]
pub enum SubtitleSource {
    External(Vec<Cue>),
    Embedded(usize),
}

/// A subtitle track attached to the media playing.
#[cfg(feature = "web")]
pub struct SubtitleTrack {
    pub label: String,
    pub source: ObjectUrl,
}

/// A subtitle track attached to the media playing on desktop.
#[cfg(feature = "desktop")]
pub struct SubtitleTrack {
    pub label: String,
    pub source: SubtitleSource,
}
