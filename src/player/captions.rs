//! Subtitles: matching picked subtitle files to the entry that plays, loading external and
//! (on desktop) embedded subtitle tracks, and choosing the track that shows.

use dioxus::core::spawn_forever;
use dioxus::html::FileData;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use dioxus::web::WebFileExt;
#[cfg(feature = "web")]
use web_sys::{Blob, BlobPropertyBag, TextTrackMode};

#[cfg(feature = "web")]
use super::ObjectUrl;
use super::describe::format_time;
#[cfg(feature = "desktop")]
use super::entry::SubtitleSource;
use super::entry::{AttachedSubtitle, Entry};
use super::local::read_text;
use super::{Player, SubtitleTrack};
use crate::files::{LocalFile, Picked};
use crate::i18n::t;
use crate::subtitle;
#[cfg(feature = "web")]
use ffplayx::noted::OrNote;

/// The step of the z and x keys, in seconds.
const DELAY_STEP: f64 = 0.1;

impl Player {
    /// Loads the subtitle files among `candidates` that belong to the current entry.
    pub(super) fn attach_subtitles(self, candidates: Vec<Picked>) {
        let Some(entry) = self.playlist.peek().current().cloned() else {
            return;
        };
        let matches: Vec<(String, Picked)> = candidates
            .iter()
            .filter(|p| subtitle::has_subtitle_extension(&p.path))
            // The entry loads its own subtitles itself.
            .filter(|p| !entry.subtitles.contains(&attached(p.file.clone())))
            .filter_map(|p| {
                subtitle::label_for(&entry.path, &p.path).map(|label| (label, p.clone()))
            })
            .collect();
        for (label, picked) in matches {
            self.add_subtitle(entry.id, label, picked.file, false);
        }
        // On desktop, also discover sidecar .srt/.vtt files sitting next to the local file.
        #[cfg(feature = "desktop")]
        if let super::Media::File(path) = &entry.media
            && let Some(dir) = path.parent()
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            let mut sidecars: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            sidecars.sort();
            for sidecar in sidecars {
                if !sidecar.is_file() {
                    continue;
                }
                let spath = sidecar.to_string_lossy().into_owned();
                if subtitle::has_subtitle_extension(&spath)
                    && let Some(label) = subtitle::label_for(&entry.path, &spath)
                    && !candidates.iter().any(|c| c.file == sidecar)
                {
                    self.add_subtitle(entry.id, label, sidecar, false);
                }
            }
        }
    }

    /// Reads subtitle files chosen for the current entry, whatever their names.
    pub fn load_subtitles(self, files: Vec<FileData>) {
        let Some(id) = self.playlist.peek().current().map(|e| e.id) else {
            return;
        };
        #[cfg(feature = "web")]
        let files: Vec<LocalFile> = files.iter().filter_map(|d| d.get_web_file()).collect();
        #[cfg(feature = "desktop")]
        let files: Vec<LocalFile> = files.iter().map(FileData::path).collect();
        self.keep_subtitles(id, files);
    }

    /// Takes subtitle files picked or dropped without media. One named after an entry waits
    /// for it in the picked files, as [`Player::attach_subtitles`] matches it when the entry
    /// plays; the others belong to the entry that plays now, whatever their names.
    pub(super) fn take_subtitles(self, files: Vec<Picked>) {
        let Some(current) = self.playlist.peek().current().map(|e| e.id) else {
            return;
        };
        let named = |p: &Picked| {
            self.playlist
                .peek()
                .items()
                .any(|e| subtitle::label_for(&e.path, &p.path).is_some())
        };
        let (named, unnamed): (Vec<Picked>, Vec<Picked>) = files.into_iter().partition(named);
        self.attach_subtitles(named);
        self.keep_subtitles(current, unnamed.into_iter().map(|p| p.file).collect());
    }

    /// Keeps `files` with the entry `id`, so that they load whenever it plays and go with
    /// it into an exported playlist, and loads them now; a file it has already is skipped.
    fn keep_subtitles(mut self, id: u64, files: Vec<LocalFile>) {
        let added: Vec<LocalFile> = {
            let mut list = self.playlist.write();
            let Some(entry) = list.items_mut().find(|e| e.id == id) else {
                return;
            };
            files
                .into_iter()
                .filter(|file| {
                    let file = attached(file.clone());
                    let new = !entry.subtitles.contains(&file);
                    if new {
                        entry.subtitles.push(file);
                    }
                    new
                })
                .collect()
        };
        for file in added {
            let label = file_label(&file);
            self.add_subtitle(id, label, file, true);
        }
    }

    /// Returns the paths of the picked subtitle files, for [`has_subtitles`].
    pub fn picked_subtitles(&self) -> Vec<String> {
        self.picked
            .read()
            .iter()
            .filter(|p| subtitle::has_subtitle_extension(&p.path))
            .map(|p| p.path.clone())
            .collect()
    }

    /// Reads a subtitle file for the entry `id`. One the user `chosen` for it shows at once
    /// and says what it holds; one found by its name shows only when it is the first track.
    #[cfg(feature = "web")]
    pub(super) fn add_subtitle(mut self, id: u64, label: String, file: LocalFile, chosen: bool) {
        spawn_forever(async move {
            let name = file.name();
            let vtt = read_text(&file)
                .await
                .and_then(|text| subtitle::to_webvtt(&name, &text));
            // The user may have moved on while the file was read, also to an entry with
            // the same name.
            if self.playlist.peek().current().map(|e| e.id) != Some(id) {
                return;
            }
            let vtt = match vtt {
                Ok(vtt) => vtt,
                Err(err) => {
                    self.warn(t!("subtitle {name}: {reason}", name, reason = err));
                    return;
                }
            };
            let cues = subtitle::parse_cues(&vtt);
            let options = BlobPropertyBag::new();
            options.set_type("text/vtt");
            let parts = js_sys::Array::of1(&vtt.into());
            let source = Blob::new_with_str_sequence_and_options(&parts, &options)
                .map_err(|err| format!("{err:?}"))
                .and_then(|blob| ObjectUrl::new(&blob));
            match source {
                Ok(source) => {
                    let mut tracks = self.subtitles.write();
                    let label = unique_label(
                        &tracks,
                        if label.is_empty() {
                            t!("Subtitles")
                        } else {
                            &label
                        },
                    );
                    tracks.push(SubtitleTrack {
                        label: label.clone(),
                        source,
                    });
                    let index = tracks.len() - 1;
                    drop(tracks);
                    self.show_added_subtitles(index, &label, &cues, chosen);
                }
                Err(err) => self.warn(t!("subtitle {name}: {reason}", name, reason = err)),
            }
        });
    }

    /// Reads an external subtitle file on desktop and parses its cues for entry `id`; see
    /// the web version for `chosen`.
    #[cfg(feature = "desktop")]
    pub(super) fn add_subtitle(self, id: u64, label: String, file: LocalFile, chosen: bool) {
        spawn_forever(async move {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.to_string_lossy().into_owned());
            let vtt = read_text(&file)
                .await
                .and_then(|text| subtitle::to_webvtt(&name, &text));
            self.finish_desktop_subtitle(id, label, name, vtt, chosen);
        });
    }

    /// Attaches an explicit subtitle from CLI `-c` or remote URL on desktop.
    #[cfg(feature = "desktop")]
    pub(super) fn add_attached_subtitle(self, id: u64, attached: AttachedSubtitle) {
        match attached {
            AttachedSubtitle::File(path) => {
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.add_subtitle(id, label, path, false);
            }
            AttachedSubtitle::Text { name, body } => {
                let vtt = subtitle::to_webvtt(&name, &body);
                self.finish_desktop_subtitle(id, name.clone(), name, vtt, false);
            }
        }
    }

    #[cfg(feature = "desktop")]
    fn finish_desktop_subtitle(
        mut self,
        id: u64,
        label: String,
        name: String,
        vtt: Result<String, String>,
        chosen: bool,
    ) {
        if self.playlist.peek().current().map(|e| e.id) != Some(id) {
            return;
        }
        match vtt {
            Ok(vtt) => {
                let cues = subtitle::parse_cues(&vtt);
                let mut tracks = self.subtitles.write();
                let label = unique_label(
                    &tracks,
                    if label.is_empty() {
                        t!("Subtitles")
                    } else {
                        &label
                    },
                );
                let summary = cues.clone();
                tracks.push(SubtitleTrack {
                    label: label.clone(),
                    source: SubtitleSource::External(cues),
                });
                let index = tracks.len() - 1;
                drop(tracks);
                self.show_added_subtitles(index, &label, &summary, chosen);
            }
            Err(err) => self.warn(t!("subtitle {name}: {reason}", name, reason = err)),
        }
    }

    /// Adds embedded subtitle tracks discovered by FFmpeg in the current container.
    #[cfg(feature = "desktop")]
    pub(super) fn add_embedded_subtitles(mut self, embedded: Vec<ffplayx::engine::EmbeddedTrack>) {
        if embedded.is_empty() {
            return;
        }
        let mut tracks = self.subtitles.write();
        let had_any = !tracks.is_empty();
        for track in embedded {
            let label = unique_label(&tracks, &track.label);
            tracks.push(SubtitleTrack {
                label,
                source: SubtitleSource::Embedded(track.stream_index),
            });
        }
        drop(tracks);
        if !had_any && self.caption.peek().is_none() {
            self.select_caption(Some(0));
        }
    }

    /// Shows the subtitle track just added at `index` when the user chose it, or when it is
    /// the first; one the user chose also says how many lines it has and when they show, so
    /// that a file whose lines are all past or still to come does not look ignored.
    fn show_added_subtitles(self, index: usize, label: &str, cues: &[subtitle::Cue], chosen: bool) {
        if !chosen && index > 0 {
            return;
        }
        self.select_caption(Some(index));
        if !chosen {
            return;
        }
        let first = cues.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
        let last = cues.iter().map(|c| c.end).fold(f64::NEG_INFINITY, f64::max);
        if cues.is_empty() {
            self.warn(t!("subtitles {name}: no lines found", name = label));
        } else {
            self.say(t!(
                "subtitles {name}: {count} lines, {start} to {end}",
                name = label,
                count = cues.len(),
                start = format_time(first),
                end = format_time(last)
            ));
        }
    }

    /// Shows the subtitle track at `index`, or hides all with `None`.
    pub fn select_caption(mut self, index: Option<usize>) {
        self.caption.set(index);
        #[cfg(feature = "web")]
        self.apply_caption();
    }

    /// Cycles off, then each subtitle track, as the `c` key does.
    pub fn cycle_caption(self) {
        let count = self.subtitles.peek().len();
        if count == 0 {
            self.say(t!("no subtitles: load an .srt or .vtt file"));
            return;
        }
        let next = match *self.caption.peek() {
            None => Some(0),
            Some(i) if i + 1 < count => Some(i + 1),
            Some(_) => None,
        };
        self.select_caption(next);
        let label = next.and_then(|i| self.subtitles.peek().get(i).map(|t| t.label.clone()));
        self.say(label.unwrap_or_else(|| t!("subtitles off").into()));
    }

    /// Sets each text track's mode from the selection; tracks are found by label because
    /// the browser lists them only after their elements render.
    #[cfg(feature = "web")]
    pub fn apply_caption(self) {
        let selected = self
            .caption
            .peek()
            .and_then(|i| self.subtitles.peek().get(i).map(|t| t.label.clone()));
        let Some(tracks) = self.video.peek().as_ref().and_then(|v| v.text_tracks()) else {
            return;
        };
        for i in 0..tracks.length() {
            if let Some(track) = tracks.get(i) {
                let showing = selected.as_deref() == Some(track.label().as_str());
                track.set_mode(if showing {
                    TextTrackMode::Showing
                } else {
                    TextTrackMode::Disabled
                });
            }
        }
        // A track that shows only now may have loaded its cues just now.
        self.apply_subtitle_delay();
    }

    /// Shows subtitles 0.1 s later than they are written, or earlier, which the z and x keys
    /// do; as in VLC, it moves every track: the files, and those inside the video too.
    pub fn shift_subtitles(mut self, later: bool) {
        if self.subtitles.peek().is_empty() {
            self.say(t!("no subtitles: load an .srt or .vtt file"));
            return;
        }
        let step = if later { DELAY_STEP } else { -DELAY_STEP };
        // Rounded, so that ten steps make a second exactly.
        let delay = ((*self.subtitle_delay.peek() + step) * 10.0).round() / 10.0;
        self.subtitle_delay.set(delay);
        #[cfg(feature = "web")]
        self.apply_subtitle_delay();
        #[cfg(feature = "desktop")]
        if let Some(engine) = self.engine.peek().as_ref() {
            engine.set_subtitle_delay(delay);
        }
        self.say(t!(
            "subtitle delay: {delay} s",
            delay = format!("{delay:+.1}")
        ));
    }

    /// Moves the cues of every loaded text track by the subtitle delay. Each track remembers
    /// how far its cues have moved, so a track that loads later moves by all of it.
    #[cfg(feature = "web")]
    pub fn apply_subtitle_delay(self) {
        use js_sys::Reflect;
        use wasm_bindgen::JsValue;

        const MOVED: &str = "__ffplayxDelay";
        let delay = *self.subtitle_delay.peek();
        let Some(tracks) = self.video.peek().as_ref().and_then(|v| v.text_tracks()) else {
            return;
        };
        for track in (0..tracks.length()).filter_map(|i| tracks.get(i)) {
            let moved = Reflect::get(&track, &MOVED.into())
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let delta = delay - moved;
            // Cues stay unloaded while a track is off.
            let cues = Reflect::get(&track, &"cues".into()).unwrap_or(JsValue::NULL);
            if delta.abs() < 1e-9 || cues.is_null() || cues.is_undefined() {
                continue;
            }
            let count = Reflect::get(&cues, &"length".into())
                .ok()
                .and_then(|n| n.as_f64())
                .unwrap_or(0.0) as u32;
            for cue in (0..count).filter_map(|i| Reflect::get_u32(&cues, i).ok()) {
                for key in ["startTime", "endTime"] {
                    if let Some(time) = Reflect::get(&cue, &key.into())
                        .ok()
                        .and_then(|t| t.as_f64())
                    {
                        Reflect::set(&cue, &key.into(), &(time + delta).into())
                            .or_note("move a cue");
                    }
                }
            }
            Reflect::set(&track, &MOVED.into(), &delay.into()).or_note("mark the moved track");
        }
    }

    /// Returns the subtitle text currently active on desktop for `<Captions />`.
    #[cfg(feature = "desktop")]
    pub fn current_caption(&self) -> String {
        let Some(idx) = (self.caption)() else {
            return String::new();
        };
        let tracks = self.subtitles.read();
        let Some(track) = tracks.get(idx) else {
            return String::new();
        };
        match &track.source {
            SubtitleSource::External(cues) => {
                subtitle::active_text(cues, (self.position)() - (self.subtitle_delay)())
            }
            SubtitleSource::Embedded(stream_index) => self
                .active_cues
                .read()
                .iter()
                .filter(|(idx, _)| idx == stream_index)
                .map(|(_, text)| text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

/// Returns whether `entry` has subtitles of its own, or among `picked` (from
/// [`Player::picked_subtitles`]) one named after it. Those inside its file, and on desktop
/// those next to it on disk, show only once it plays.
pub fn has_subtitles(entry: &Entry, picked: &[String]) -> bool {
    !entry.subtitles.is_empty()
        || picked
            .iter()
            .any(|path| subtitle::label_for(&entry.path, path).is_some())
}

/// Returns `file` as a subtitle that belongs to an entry whatever its name.
pub(super) fn attached(file: LocalFile) -> AttachedSubtitle {
    #[cfg(feature = "web")]
    {
        file
    }
    #[cfg(feature = "desktop")]
    {
        AttachedSubtitle::File(file)
    }
}

/// Returns the name of `file`, which labels its subtitle track.
fn file_label(file: &LocalFile) -> String {
    #[cfg(feature = "web")]
    {
        file.name()
    }
    #[cfg(feature = "desktop")]
    {
        file.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

fn unique_label(tracks: &[SubtitleTrack], base: &str) -> String {
    let mut label = base.to_string();
    let mut n = 2;
    while tracks.iter().any(|t| t.label == label) {
        label = format!("{base} ({n})");
        n += 1;
    }
    label
}
