use std::collections::HashSet;
#[cfg(feature = "desktop")]
use std::path::{Path, PathBuf};
use std::rc::Rc;

// Picks come from menus and the start screen, which unmount at once and would cancel tasks spawned in their scope, so file reads run in the root scope.
use dioxus::core::spawn_forever;
use dioxus::html::FileData;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use web_sys::{Blob, BlobPropertyBag, FileSystemEntry};

use super::captions::attached;
#[cfg(feature = "web")]
use super::describe_js;
use super::entry::AttachedSubtitle;
use super::local::{FileIndex, FileKey, file_key, is_media, is_playlist, read_text};
use super::{Entry, Media, ObjectUrl, Player, Tags, web_address};
use crate::files::{self, LocalFile, Picked};
use crate::hooks::random;
use crate::i18n::t;
use crate::playlist::format::{self, Item};
use crate::playlist::{Playlist, Repeat};
use crate::subtitle;

/// How [`Player::import`] sets up the new playlist. The default keeps the imported order and the playlist's repeat mode.
#[derive(Default)]
pub(super) struct Import {
    pub(super) shuffle: bool,
    pub(super) repeat: Option<Repeat>,
    pub(super) subtitles: Vec<(String, AttachedSubtitle)>,
    pub(super) problems: Vec<String>,
    /// Folder holding a local playlist on desktop, to resolve relative entries on disk.
    #[cfg(feature = "desktop")]
    pub(super) base_dir: Option<PathBuf>,
}

impl Player {
    pub fn add_files(self, files: Vec<FileData>) {
        let (picked, skipped) = files::from_picker(files);
        self.add_picked(picked, skipped);
    }

    #[cfg(feature = "web")]
    pub fn add_dropped(self, entries: Vec<FileSystemEntry>) {
        spawn_forever(async move {
            let (picked, skipped) = files::read_entries(entries).await;
            self.add_picked(picked, skipped);
        });
    }

    pub fn add_picked(mut self, files: Vec<Picked>, mut skipped: usize) {
        let mut media = Vec::new();
        let mut playlists = Vec::new();
        let mut subtitles = Vec::new();
        // Media of the types that the desktop app plays and this browser does not, by extension, which the warning names.
        #[cfg(feature = "web")]
        let mut elsewhere: Vec<String> = Vec::new();
        let mut picked_files = self.picked.write();
        for picked in files {
            if is_playlist(&picked.path) {
                // A folder adds every media file in it, so a playlist inside it is left alone; only a playlist picked or dropped itself is imported.
                if !picked.from_folder {
                    playlists.push(picked);
                }
            } else if subtitle::has_subtitle_extension(&picked.path) {
                subtitles.push(picked.clone());
                picked_files.push(picked);
            } else if is_media(&picked) {
                media.push(picked.clone());
                picked_files.push(picked);
            } else {
                #[cfg(feature = "web")]
                if crate::media_types::is_media_elsewhere(&picked.path) {
                    let extension = crate::playlist::extension(&picked.path).unwrap_or_default();
                    elsewhere.push(format!(".{}", extension.to_ascii_lowercase()));
                    continue;
                }
                skipped += 1;
            }
        }
        drop(picked_files);
        let mut problems = Vec::new();
        #[cfg(feature = "web")]
        if !elsewhere.is_empty() {
            let count = elsewhere.len();
            elsewhere.sort_unstable();
            elsewhere.dedup();
            let types = elsewhere.join(", ");
            problems.push(t!(
                "files skipped: {count}; this browser does not play {types}, which the desktop app plays",
                count,
                types
            ));
        }
        if skipped > 0 {
            problems.push(t!(
                "files skipped: {count}; they are not media, subtitles, or playlists, or could not be read",
                count = skipped
            ));
        }
        if !problems.is_empty() {
            self.warn(problems.join("; "));
        }

        // A playlist picked with media files imports, and the files it names fill its entries instead of being added after them.
        let mut playlists = playlists.into_iter();
        if let Some(list) = playlists.next() {
            let problems = playlists_skipped(playlists.count()).into_iter().collect();
            spawn_forever(async move {
                match read_text(&list.file)
                    .await
                    .and_then(|text| format::parse(&list.path, &text))
                {
                    Ok(items) => {
                        // Shuffle is one setting for everything added, playlists too.
                        let shuffle = self.playlist.peek().shuffle();
                        #[cfg(feature = "desktop")]
                        let base_dir = list.file.parent().map(Path::to_path_buf);
                        self.import(
                            items,
                            Import {
                                shuffle,
                                problems,
                                #[cfg(feature = "desktop")]
                                base_dir,
                                ..Import::default()
                            },
                        );
                    }
                    Err(err) => self.fail(t!("cannot import the playlist: {reason}", reason = err)),
                }
            });
            return;
        }

        let resolved = self.resolve_missing();
        // A file already in the playlist, including one that just filled a missing entry, or one that is twice among these, is added once.
        let before = media.len();
        let mut known: HashSet<FileKey> = self
            .playlist
            .peek()
            .items()
            .filter_map(|e| match &e.media {
                Media::File(file) => Some(file_key(file)),
                _ => None,
            })
            .collect();
        media.retain(|p| known.insert(file_key(&p.file)));
        let repeated = before - media.len();
        if media.is_empty() {
            if resolved > 0 {
                self.say(t!("missing files found: {count}", count = resolved));
                self.read_tags();
                self.resume_if_idle();
            } else if !subtitles.is_empty() {
                self.say(t!("subtitle files added: {count}", count = subtitles.len()));
                // Only the new files: earlier ones are attached already.
                self.take_subtitles(subtitles);
            } else if repeated > 0 {
                self.say(t!("already in the playlist: {count}", count = repeated));
            } else if !self.loaded() {
                self.fail(t!("no playable files found"));
            }
            return;
        }
        let entries: Vec<(String, Entry)> = media
            .into_iter()
            .map(|p| {
                let entry = Entry::new(p.path.clone(), None, None, Media::File(p.file));
                (p.path, entry)
            })
            .collect();
        let count = entries.len();
        self.playlist.write().append(entries, &mut random);
        if repeated > 0 {
            self.say(t!(
                "files added: {count}; already in the playlist: {repeated}",
                count,
                repeated
            ));
        } else {
            self.say(t!("files added: {count}", count));
        }
        self.read_tags();
        self.resume_if_idle();
    }

    /// Reads the tags of every entry that has none yet, the current one first, one file at a time; flushes the current track immediately and batches background entries so large folders do not trigger hundreds of full-playlist re-renders.
    pub(super) fn read_tags(mut self) {
        if *self.tag_reader.peek() {
            return;
        }
        self.tag_reader.set(true);
        spawn_forever(async move {
            let mut batch: Vec<(u64, Tags)> = Vec::new();
            while let Some((id, file)) = self.next_untagged(&batch) {
                let tags = match files::read_tags(&file).await {
                    Some(Ok(meta)) => Tags::Read(Rc::new(meta)),
                    Some(Err(err)) => Tags::Failed(err),
                    None => Tags::Unsupported,
                };
                let is_current = self.playlist.peek().current().map(|e| e.id) == Some(id);
                batch.push((id, tags));
                if is_current || batch.len() >= 16 {
                    self.flush_tag_batch(&mut batch);
                }
            }
            self.flush_tag_batch(&mut batch);
            self.tag_reader.set(false);
        });
    }

    fn flush_tag_batch(mut self, batch: &mut Vec<(u64, Tags)>) {
        if batch.is_empty() {
            return;
        }
        {
            let mut list = self.playlist.write();
            for (id, tags) in batch.drain(..) {
                if let Some(entry) = list.items_mut().find(|e| e.id == id) {
                    if entry.duration.is_none()
                        && let Tags::Read(meta) = &tags
                    {
                        entry.duration = meta.duration;
                    }
                    entry.tags = tags;
                }
            }
        }
        self.show_cover();
        self.sync_reference_rate();
    }

    fn next_untagged(&self, pending: &[(u64, Tags)]) -> Option<(u64, LocalFile)> {
        let list = self.playlist.peek();
        let untagged = |e: &&Entry| {
            e.tags == Tags::Unread
                && matches!(e.media, Media::File(_))
                && !pending.iter().any(|(id, _)| *id == e.id)
        };
        let entry = list
            .current()
            .filter(untagged)
            .or_else(|| list.items().find(untagged))?;
        match &entry.media {
            Media::File(file) => Some((entry.id, file.clone())),
            _ => None,
        }
    }

    pub(super) fn show_cover(mut self) {
        let current = self
            .playlist
            .peek()
            .current()
            .map(|e| (e.id, e.meta().and_then(|m| m.cover.clone())));
        let shown = self.cover.peek().as_ref().map(|(id, _)| *id);
        match current {
            Some((id, Some(cover))) if shown != Some(id) => {
                #[cfg(feature = "web")]
                {
                    let options = BlobPropertyBag::new();
                    options.set_type(&cover.mime);
                    let bytes = js_sys::Uint8Array::from(cover.data.as_slice());
                    let url = Blob::new_with_u8_array_sequence_and_options(
                        &js_sys::Array::of1(&bytes),
                        &options,
                    )
                    .map_err(|err| describe_js(&err))
                    .and_then(|blob| ObjectUrl::new(&blob));
                    match url {
                        Ok(url) => self.cover.set(Some((id, Rc::new(url)))),
                        Err(err) => {
                            self.cover.set(None);
                            self.warn(t!("cannot show the cover: {reason}", reason = err));
                        }
                    }
                }
                #[cfg(feature = "desktop")]
                {
                    if let Ok(mut slot) = self.cover_data.peek().lock() {
                        *slot = Some((id, cover.mime, cover.data));
                    }
                    let url = ObjectUrl::from_asset(format!("/ffplayx/cover/{id}"));
                    self.cover.set(Some((id, Rc::new(url))));
                }
            }
            Some((_, Some(_))) => {}
            _ if shown.is_some() => {
                #[cfg(feature = "desktop")]
                if let Ok(mut slot) = self.cover_data.peek().lock() {
                    *slot = None;
                }
                self.cover.set(None);
            }
            _ => {}
        }
    }

    /// Adds media at a web address and returns whether `text` was one; see [`web_address`].
    pub fn add_url(mut self, text: &str) -> bool {
        let url = match web_address(text) {
            Ok(url) => url,
            Err(err) => {
                self.warn(err);
                return false;
            }
        };
        let present = self
            .playlist
            .peek()
            .items()
            .any(|e| matches!(&e.media, Media::Url(known) if *known == url));
        if present {
            self.say(t!("already in the playlist: {url}", url));
            return true;
        }
        let entry = Entry::new(url.clone(), None, None, Media::Url(url.clone()));
        self.playlist
            .write()
            .append(vec![(url.clone(), entry)], &mut random);
        self.say(t!("added {url}", url));
        self.resume_if_idle();
        true
    }

    /// Takes files that the system opened with the installed app: they are added as if dropped, and the first one plays at once, as a double click on it means.
    #[cfg(feature = "web")]
    pub fn open_launched(self, files: Vec<Picked>) {
        let first = files
            .iter()
            .find(|p| is_media(p))
            .map(|p| file_key(&p.file));
        self.add_picked(files, 0);
        let Some(first) = first else {
            return;
        };
        // The entry of that file: the one just added, or the one that was there already.
        let position = self
            .playlist
            .peek()
            .items()
            .position(|e| matches!(&e.media, Media::File(file) if file_key(file) == first));
        if let Some(position) = position {
            self.jump(position);
        }
    }

    pub(super) fn import(mut self, items: Vec<Item>, settings: Import) {
        let picked = self.picked.peek();
        let mut files = FileIndex::new(&picked);
        let mut missing = 0;
        let entries: Vec<(String, Entry)> = items
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                let media = if format::is_url(&item.location) {
                    Media::Url(item.location.clone())
                } else {
                    files
                        .resolve(
                            &item.location,
                            #[cfg(feature = "desktop")]
                            settings.base_dir.as_deref(),
                        )
                        .map_or_else(
                            || {
                                missing += 1;
                                Media::Missing
                            },
                            Media::File,
                        )
                };
                // Subtitle files that the playlist names, where they are found; those at web addresses are not fetched.
                let named = item
                    .subtitles
                    .iter()
                    .filter(|location| !format::is_url(location))
                    .filter_map(|location| {
                        files.resolve(
                            location,
                            #[cfg(feature = "desktop")]
                            settings.base_dir.as_deref(),
                        )
                    })
                    .map(attached);
                let mut entry = Entry::new(item.location, item.title, item.duration, media);
                entry.subtitles = settings
                    .subtitles
                    .iter()
                    .filter(|(location, _)| *location == entry.path)
                    .map(|(_, file)| file.clone())
                    .chain(named)
                    .collect();
                // Keys keep the imported order when shuffle is turned off again.
                (format!("{i:08}"), entry)
            })
            .collect();
        drop(files);
        drop(picked);
        let count = entries.len();
        let mut list = Playlist::new(settings.shuffle);
        list.set_repeat(
            settings
                .repeat
                .unwrap_or_else(|| self.playlist.peek().repeat()),
        );
        list.append(entries, &mut random);
        self.playlist.set(list);
        self.read_tags();
        self.selection.set(None);
        self.show_playlist.set(true);
        let mut problems = settings.problems;
        if missing > 0 {
            problems.insert(
                0,
                t!(
                    "entries imported: {count}; not found: {missing}; add their folder, or they are skipped",
                    count,
                    missing
                ),
            );
        }
        if problems.is_empty() {
            self.say(t!("entries imported: {count}", count));
        } else {
            self.warn(problems.join("; "));
        }
        self.load_current();
    }

    fn resolve_missing(mut self) -> usize {
        let picked = self.picked.peek();
        let mut files = FileIndex::new(&picked);
        let mut found = 0;
        for entry in self.playlist.write().items_mut() {
            if entry.media == Media::Missing
                && let Some(file) = files.find(&entry.path)
            {
                entry.media = Media::File(file);
                entry.broken = None;
                found += 1;
            }
        }
        found
    }

    /// Starts the current entry when nothing is playing, or the first playable one once the playlist has finished.
    pub(super) fn resume_if_idle(mut self) {
        #[cfg(feature = "web")]
        let idle = self.loaded_entry.peek().is_none()
            || self.video.peek().as_ref().is_some_and(|v| v.ended());
        #[cfg(feature = "desktop")]
        let idle = *self.active_seq.peek() == 0
            || self
                .engine
                .peek()
                .as_ref()
                .is_none_or(|e| e.read_snapshot(|s| s.ended));
        if !idle {
            return;
        }
        if self.playlist.peek().current().is_none() {
            self.playlist
                .write()
                .first_playable(Entry::playable, &mut random);
        }
        self.load_current();
    }
}

/// Says that `count` more playlists were given than the one that opens, as importing one replaces the queue.
pub(super) fn playlists_skipped(count: usize) -> Option<String> {
    (count > 0).then(|| {
        t!(
            "playlists skipped: {count}; only the first one opens",
            count
        )
    })
}
