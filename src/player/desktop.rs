use std::path::PathBuf;
use std::sync::Arc;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use ffplayx::engine::{Engine, Failure, NETWORK_TIMEOUT_S, Warning};

use super::local::{is_media, is_playlist, read_playlist};
use super::open::{Import, files_skipped, playlists_skipped};
use super::{Media, Pick, Player};
use crate::cli::Launch;
use crate::files;
use crate::i18n::t;
use crate::playlist::format::Item;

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
        self.reset_track();
        self.active_cues.set(Vec::new());
        self.contents.set(ffplayx::engine::Contents::default());
        self.audio_stream.set(None);
        self.frame_step.set(None);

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
        self.end_loading();
        self.video_size.set(snap.video_size);
        self.set_has_picture(snap.has_picture);
        self.add_embedded_subtitles(snap.contents.subtitles.clone());
        self.contents.set(snap.contents);
        self.audio_stream.set(snap.audio_stream);
        self.frame_step.set(snap.frame_step);
        self.take_duration(snap.duration);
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

    /// Opens what the command line asks for: its files and folders, or its playlist, and then its web addresses, as one new playlist.
    pub fn open_cli(self, launch: Launch) {
        if launch.local_targets.is_empty() && launch.local_playlist.is_none() {
            self.open_requested(launch.requested);
            return;
        }
        self.apply_requested(&launch.requested);
        spawn_forever(self.open_local(launch));
    }

    async fn open_local(mut self, launch: Launch) {
        let mut import = Import::default();
        let mut items = Vec::new();
        let mut paths = Vec::new();
        let playlist = launch.local_playlist.map(|path| (path, Vec::new()));
        let mut listed = playlist.is_some() || launch.requested.playlist.is_some();
        for (is_list, (path, subtitles)) in playlist
            .into_iter()
            .map(|p| (true, p))
            .chain(launch.local_targets.into_iter().map(|t| (false, t)))
        {
            let name = path.to_string_lossy().into_owned();
            if is_list || !listed && is_playlist(&name) && path.is_file() {
                listed = true;
                import.base_dir = path.parent().map(PathBuf::from);
                match read_playlist(&path, &name).await {
                    Ok(read) => items.extend(read),
                    Err(err) => import.problems.push(err),
                }
                continue;
            }
            import.fetch_subtitles(&name, &subtitles).await;
            paths.push(path);
        }

        let (picked, mut skipped) = files::from_paths(paths);
        let mut more_playlists = 0;
        for file in picked {
            // As in the window, a playlist inside a folder is left alone, only the first one given imports, and a file that is of no use is said to be skipped.
            if is_playlist(&file.path) {
                more_playlists += usize::from(!file.from_folder);
                continue;
            }
            if is_media(&file) {
                items.push(Item::at(file.file.to_string_lossy().into_owned()));
            } else if !crate::subtitle::has_subtitle_extension(&file.path) {
                skipped += 1;
                continue;
            }
            self.picked.write().push(file);
        }
        import.problems.extend(files_skipped(skipped));
        import.problems.extend(playlists_skipped(more_playlists));
        self.open_addresses(launch.requested, items, import).await;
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
