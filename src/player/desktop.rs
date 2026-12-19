use std::path::PathBuf;
use std::sync::Arc;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use ffplayx::engine::{Engine, Failure, NETWORK_TIMEOUT_S, Warning};

use super::local::{is_media, is_playlist, read_text};
use super::open::Import;
use super::remote::fetch_subtitle;
use super::{Media, Pick, Player, format_time};
use crate::cli::Launch;
use crate::files;
use crate::i18n::t;
use crate::playlist::format::{self, Item};

mod poll;

impl Player {
    pub(super) fn ensure_engine(mut self) -> bool {
        if self.engine.peek().is_some() {
            return true;
        }
        match Engine::start() {
            Ok(engine) => {
                if let Some(monitor) = dioxus::desktop::window().window.current_monitor() {
                    let scale = monitor.scale_factor().max(1.0);
                    let logical_h = (f64::from(monitor.size().height) / scale).round() as u32;
                    if logical_h > 0 {
                        engine.set_screen_height(logical_h);
                    }
                }
                engine.set_volume(*self.volume.peek());
                engine.set_muted(*self.muted.peek());
                engine.set_speed(*self.speed.peek());
                if let Some(warning) = engine.read_snapshot(|s| s.audio_warning.clone()) {
                    self.warn(warning);
                }
                self.engine.set(Some(Arc::new(engine)));
                self.sync_layers();
                true
            }
            Err(err) => {
                self.fail(t!("cannot start audio analysis: {reason}", reason = err));
                false
            }
        }
    }

    pub fn load_current(mut self) {
        if !self.ensure_engine() {
            return;
        }
        let Some(engine) = self.engine.peek().clone() else {
            return;
        };
        self.sync_reference_rate();
        let last = self.unload();
        let entry = self.playlist.peek().current().cloned();
        let Some(entry) = entry else {
            // The entry that played last stays where it stopped, as in the browser.
            self.pause();
            if last.is_none() {
                engine.stop();
                self.active_seq.set(0);
            }
            return;
        };
        self.subtitles.set(Vec::new());
        self.caption.set(None);
        self.subtitle_delay.set(0.0);
        self.active_cues.set(Vec::new());
        self.contents.set(ffplayx::engine::Contents::default());
        self.audio_stream.set(None);
        self.frame_step.set(None);
        if self.ab_loop.peek().is_some() {
            self.ab_loop.set(None);
        }
        self.show_cover();

        let source = match &entry.media {
            Media::Missing => {
                self.skip_broken(
                    entry.id,
                    &entry.path,
                    t!("not among the picked files; add its folder"),
                );
                return;
            }
            Media::Url(url) => url.clone(),
            Media::File(path) => {
                if !path.is_file() {
                    self.skip_broken(
                        entry.id,
                        &entry.path,
                        t!("the file was moved, renamed, or deleted since it was added"),
                    );
                    return;
                }
                path.to_string_lossy().into_owned()
            }
        };

        let seq = engine.load(source);
        self.active_seq.set(seq);
        self.loaded_entry.set(Some(entry.id));
        self.loading.set(true);
        self.paused.set(false);
        self.position.set(0.0);
        self.duration.set(entry.duration.unwrap_or(f64::NAN));
        self.sync_speed();
        self.wake_poll();

        self.attach_subtitles(&self.picked.peek());
        for attached in entry.subtitles {
            self.add_attached_subtitle(entry.id, attached);
        }
    }

    pub(crate) fn wake_poll(self) {
        self.poll_wake.peek().notify_one();
    }

    /// Wakes the web view's frame pull loop after a paused seek or state change.
    pub(crate) fn wake_draw(self) {
        let _ = document::eval("window.__ffplayxWakeDraw?.()");
    }

    fn on_desktop_ready(mut self, snap: ffplayx::engine::Snapshot) {
        if *self.loading.peek() {
            self.loading.set(false);
            if !self.skipped.peek().is_empty() {
                self.skipped.set(Vec::new());
            }
            if self.message.peek().is_some() {
                self.message.set(None);
            }
        }
        self.video_size.set(snap.video_size);
        if snap.has_picture != *self.has_picture.peek() {
            self.has_picture.set(snap.has_picture);
            self.sync_layers();
        }
        self.duration.set(snap.duration);
        if snap.duration.is_finite() {
            let pos = self.playlist.peek().position();
            if let Some(entry) = self.playlist.write().items_mut().nth(pos) {
                entry.duration = Some(snap.duration);
            }
        }
        self.add_embedded_subtitles(snap.contents.subtitles.clone());
        self.contents.set(snap.contents);
        self.audio_stream.set(snap.audio_stream);
        self.frame_step.set(snap.frame_step);

        let start = *self.pending_start.peek();
        if let Some(start) = start {
            self.pending_start.set(None);
            if !snap.duration.is_finite() {
                self.warn(t!("this media has no known length to jump in"));
            } else if start >= snap.duration {
                self.warn(t!(
                    "start time {time} is past the end of the track ({length})",
                    time = format_time(start),
                    length = format_time(snap.duration)
                ));
            } else {
                self.seek_to(start);
            }
        }
    }

    pub(super) fn pick_desktop(self, pick: Pick) {
        spawn_forever(async move {
            let paths: Vec<PathBuf> = match pick {
                Pick::Files => rfd::AsyncFileDialog::new()
                    .pick_files()
                    .await
                    .map(|list| list.into_iter().map(|h| h.path().to_path_buf()).collect())
                    .unwrap_or_default(),
                Pick::Folder => rfd::AsyncFileDialog::new()
                    .pick_folder()
                    .await
                    .map(|h| vec![h.path().to_path_buf()])
                    .unwrap_or_default(),
            };
            if !paths.is_empty() {
                let (picked, skipped) = files::from_paths(paths);
                self.add_picked(picked, skipped);
            }
        });
    }

    pub fn open_cli(mut self, launch: Launch) {
        let requested = launch.requested;
        if let Some(visuals) = requested.visuals.clone() {
            self.visuals.set(visuals);
            self.sync_layers();
        }
        if let Some(rate) = requested.speed {
            self.apply_speed(rate);
        }
        if let Some(volume) = requested.volume {
            self.set_volume(volume);
        }
        let has_local = !launch.local_targets.is_empty() || launch.local_playlist.is_some();
        if !has_local {
            self.open_requested(requested);
            return;
        }
        spawn_forever(async move {
            let mut problems = requested.problems;
            let mut items = Vec::new();
            let mut subtitles = Vec::new();
            let mut base_dir = None;

            if let Some(pl_path) = launch.local_playlist {
                base_dir = pl_path.parent().map(PathBuf::from);
                match read_text(&pl_path)
                    .await
                    .and_then(|text| format::parse(&pl_path.to_string_lossy(), &text))
                {
                    Ok(parsed) => items = parsed,
                    Err(err) => {
                        problems.push(t!("cannot import the playlist: {reason}", reason = err));
                    }
                }
            } else if let Some(url) = &requested.playlist {
                self.open_requested(crate::address::Requested {
                    playlist: Some(url.clone()),
                    ..Default::default()
                });
            }

            let mut raw_paths = Vec::new();
            for (target, attached) in launch.local_targets {
                if target.is_file() && is_playlist(&target.to_string_lossy()) && items.is_empty() {
                    base_dir = target.parent().map(PathBuf::from);
                    match read_text(&target)
                        .await
                        .and_then(|text| format::parse(&target.to_string_lossy(), &text))
                    {
                        Ok(parsed) => items.extend(parsed),
                        Err(err) => {
                            problems.push(t!("cannot import the playlist: {reason}", reason = err))
                        }
                    }
                    continue;
                }
                let loc = target.to_string_lossy().into_owned();
                for sub in attached {
                    match fetch_subtitle(&sub).await {
                        Ok(s) => subtitles.push((loc.clone(), s)),
                        Err(err) => problems.push(err),
                    }
                }
                raw_paths.push(target);
            }

            let (picked, mut skipped) = files::from_paths(raw_paths);
            let mut more_playlists = 0;
            for p in &picked {
                self.picked.write().push(p.clone());
                // As in the window, a playlist inside a folder is left alone, and only the first one given imports.
                if is_playlist(&p.path) {
                    more_playlists += usize::from(!p.from_folder);
                    continue;
                }
                if crate::subtitle::has_subtitle_extension(&p.path) {
                    continue;
                }
                // As in the window, a file that is none of these is skipped and said to be.
                if is_media(p) {
                    let loc = p.file.to_string_lossy().into_owned();
                    items.push(Item {
                        location: loc,
                        title: None,
                        duration: None,
                        subtitles: Vec::new(),
                    });
                } else {
                    skipped += 1;
                }
            }
            if skipped > 0 {
                problems.push(t!(
                    "files skipped: {count}; they are not media, subtitles, or playlists, or could not be read",
                    count = skipped
                ));
            }
            problems.extend(super::open::playlists_skipped(more_playlists));
            for (url_text, sub_texts) in &requested.media {
                match super::web_address(url_text) {
                    Ok(url) => {
                        for sub in sub_texts {
                            match fetch_subtitle(sub).await {
                                Ok(s) => subtitles.push((url.clone(), s)),
                                Err(err) => problems.push(err),
                            }
                        }
                        items.push(Item {
                            location: url,
                            title: None,
                            duration: None,
                            subtitles: Vec::new(),
                        });
                    }
                    Err(err) => problems.push(err),
                }
            }
            if items.is_empty() {
                if !problems.is_empty() {
                    self.fail(problems.join("; "));
                }
                return;
            }
            self.pending_start.set(requested.start);
            self.import(
                items,
                Import {
                    shuffle: requested.shuffle,
                    repeat: requested.repeat,
                    subtitles,
                    problems,
                    base_dir,
                },
            );
        });
    }
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::TimedOut => t!(
            "the server did not answer in {seconds} s; hint: check the address and the network",
            seconds = NETWORK_TIMEOUT_S
        ),
        Failure::Superseded => t!("another source took its place").into(),
        Failure::Other(reason) => reason.clone(),
    }
}

fn warning_text(warning: &Warning) -> String {
    match warning {
        Warning::Stopped(failure) => {
            t!(
                "playback stopped early: {reason}",
                reason = failure_text(failure)
            )
        }
        Warning::NoPicture(reason) => t!(
            "the picture cannot be decoded, so only the sound plays: {reason}",
            reason
        ),
        Warning::NoSound(reason) => t!(
            "the sound cannot be decoded, so only the picture plays: {reason}",
            reason
        ),
        Warning::NoSubtitles(index, reason) => t!(
            "subtitle stream {index} cannot be decoded: {reason}",
            index,
            reason
        ),
        Warning::AudioStream(index, reason) => t!(
            "cannot switch to audio stream {index}: {reason}",
            index,
            reason
        ),
        Warning::Seek(reason) => t!("cannot jump there: {reason}", reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_problem_of_the_engine_says_what_it_means_and_why() {
        let why = || "bad data".to_string();
        let texts: Vec<String> = [
            Warning::Stopped(Failure::TimedOut),
            Warning::Stopped(Failure::Other(why())),
            Warning::NoPicture(why()),
            Warning::NoSound(why()),
            Warning::NoSubtitles(3, why()),
            Warning::AudioStream(2, why()),
            Warning::Seek(why()),
        ]
        .iter()
        .map(warning_text)
        .collect();
        assert!(texts[0].contains("did not answer"), "{}", texts[0]);
        assert!(texts[4].contains("subtitle stream 3") && texts[5].contains("audio stream 2"));
        assert!(
            texts.iter().skip(1).all(|t| t.ends_with("bad data")),
            "{texts:#?}"
        );
        assert_eq!(
            failure_text(&Failure::Superseded),
            "another source took its place"
        );
    }
}
