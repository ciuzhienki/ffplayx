#[cfg(feature = "web")]
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::{File, HtmlVideoElement};

#[cfg(feature = "web")]
use super::describe::describe_error;
use super::{AbLoop, Entry, Player, Step};
#[cfg(feature = "web")]
use super::{Media, ObjectUrl, describe_js, format_time, js_name};
use crate::hooks::random;
#[cfg(feature = "web")]
use crate::hooks::sleep;
use crate::i18n::t;
#[cfg(feature = "web")]
use crate::scope::Scope;
#[cfg(feature = "web")]
use ffplayx::noted::OrNote;

/// How long after playback starts to check that audio flows, in milliseconds.
#[cfg(feature = "web")]
const AUDIO_CHECK_DELAY: i32 = 600;

/// How many skipped entries a notice names; it counts the rest.
const SKIPS_NAMED: usize = 3;

impl Player {
    #[cfg(feature = "web")]
    fn ensure_scope(mut self) -> bool {
        if self.scope.peek().is_some() {
            return true;
        }
        let Some(media) = self.video.peek().clone() else {
            return false;
        };
        match Scope::new(&media) {
            Ok(created) => {
                created.on_error(move |text| self.warn(text));
                self.scope.set(Some(created));
                self.sync_layers();
                true
            }
            Err(err) => {
                self.fail(t!(
                    "cannot start audio analysis: {reason}",
                    reason = describe_js(&err)
                ));
                false
            }
        }
    }

    #[cfg(feature = "web")]
    pub fn load_current(mut self) {
        let Some(media) = self.video.peek().clone() else {
            return;
        };
        if !self.ensure_scope() {
            return;
        }
        self.sync_reference_rate();
        self.unload();
        let entry = self.playlist.peek().current().cloned();
        let Some(entry) = entry else {
            media.pause().or_note("pause the media");
            return;
        };
        self.subtitles.set(Vec::new());
        self.caption.set(None);
        self.subtitle_delay.set(0.0);
        if self.ab_loop.peek().is_some() {
            self.ab_loop.set(None);
        }
        self.show_cover();
        let url = match &entry.media {
            Media::Missing => {
                self.skip_broken(
                    entry.id,
                    &entry.path,
                    t!("not among the picked files; add its folder"),
                );
                return;
            }
            Media::Url(url) => {
                // CORS lets the spectrum read remote audio; servers without it fail here.
                media
                    .set_attribute("crossorigin", "anonymous")
                    .or_note("ask for CORS");
                self.source.set(None);
                url.clone()
            }
            Media::File(file) => {
                media
                    .remove_attribute("crossorigin")
                    .or_note("stop asking for CORS");
                match ObjectUrl::new(file) {
                    Ok(url) => {
                        let src = url.url().to_string();
                        self.source.set(Some(url));
                        src
                    }
                    Err(err) => {
                        self.skip_broken(
                            entry.id,
                            &entry.path,
                            &t!("cannot read it: {reason}", reason = err),
                        );
                        return;
                    }
                }
            }
        };
        media.set_src(&url);
        self.loaded_entry.set(Some(entry.id));
        self.loading.set(true);
        // Loading a new source resets the rate to the default rate.
        self.sync_speed();
        // The picture and the visuals stay until the metadata tells what the new media has, so a run of videos does not flash the audio visuals between them.
        self.position.set(0.0);
        self.duration.set(entry.duration.unwrap_or(f64::NAN));
        self.start(&media);
        let candidates = self.picked.peek().clone();
        self.attach_subtitles(candidates);
        for file in entry.subtitles {
            self.add_subtitle(entry.id, file.name(), file, false);
        }
    }

    #[cfg(feature = "web")]
    pub(super) fn start(self, media: &HtmlVideoElement) {
        if let Some(scope) = self.scope.peek().as_ref() {
            scope.resume();
        }
        let started = match media.play() {
            Ok(started) => started,
            Err(err) => {
                self.warn(t!("cannot play: {reason}", reason = describe_js(&err)));
                return;
            }
        };
        spawn_forever(async move {
            let Err(err) = JsFuture::from(started).await else {
                return;
            };
            match js_name(&err).as_deref() {
                // A newer load or a pause interrupted it, which is no failure. A media that cannot play also fires an error event, which removes the entry.
                Some("AbortError" | "NotSupportedError") => {}
                Some("NotAllowedError") => self.warn(t!(
                    "the browser holds playback until you use the page: click it or press Space"
                )),
                _ => self.warn(t!("cannot play: {reason}", reason = describe_js(&err))),
            }
        });
    }

    pub fn skip_broken(mut self, id: u64, path: &str, reason: &str) {
        // The entry may have changed while a check ran.
        if self.playlist.peek().current().map(|e| e.id) != Some(id) {
            return;
        }
        self.skipped.write().push(format!("{path} ({reason})"));
        let text = skipped_text(&self.skipped.peek());
        let any = {
            let mut list = self.playlist.write();
            if let Some(entry) = list.items_mut().find(|e| e.id == id) {
                entry.broken = Some(reason.to_string());
            }
            list.next_playable(Entry::playable, &mut random);
            list.items().any(Entry::playable)
        };
        if !any {
            self.pause();
            self.fail(t!("nothing in the playlist can play: {text}", text));
        } else {
            self.warn(text);
            self.load_current();
        }
    }

    #[cfg(feature = "web")]
    pub fn on_playing(mut self) {
        // The first time a new source plays, earlier skips and errors are over. Later `playing` events follow seeks and stalls, which change nothing about them.
        if *self.loading.peek() {
            self.loading.set(false);
            if !self.skipped.peek().is_empty() {
                self.skipped.set(Vec::new());
            }
            if self.message.peek().is_some() {
                self.message.set(None);
            }
        }
        self.sync_speed();
        // The audio context resumes asynchronously, so look again shortly.
        spawn_forever(async move {
            sleep(AUDIO_CHECK_DELAY).await;
            let playing = self.video.peek().as_ref().is_some_and(|v| !v.paused());
            let silent = self
                .scope
                .peek()
                .as_ref()
                .is_some_and(|s| !s.audio_running());
            if playing && silent {
                self.warn(t!(
                    "no sound yet: the browser holds audio until you use the page, so click it or press a key"
                ));
            }
        });
    }

    #[cfg(feature = "web")]
    pub fn on_error(self) {
        let Some(entry) = self.playlist.peek().current().cloned() else {
            return;
        };
        let reason = self
            .video
            .peek()
            .as_ref()
            .and_then(|m| m.error())
            .map_or_else(|| t!("unknown error").into(), describe_error);
        match entry.media {
            // A picked file that moved since fails like a broken one; reading it tells.
            Media::File(file) => {
                spawn_forever(async move {
                    let reason = if readable(&file).await {
                        reason
                    } else {
                        t!("the file was moved, renamed, or deleted since it was added").into()
                    };
                    self.skip_broken(entry.id, &entry.path, &reason);
                });
            }
            _ => self.skip_broken(entry.id, &entry.path, &reason),
        }
    }

    #[cfg(feature = "web")]
    pub fn on_metadata(mut self) {
        let Some(media) = self.video.peek().clone() else {
            return;
        };
        self.sync_speed();
        let picture = media.video_width() > 0;
        if picture != *self.has_picture.peek() {
            self.has_picture.set(picture);
            self.sync_layers();
        }
        let duration = media.duration();
        self.duration.set(duration);
        if duration.is_finite() {
            let position = self.playlist.peek().position();
            if let Some(entry) = self.playlist.write().items_mut().nth(position) {
                entry.duration = Some(duration);
            }
        }
        // A start that the page's address asks for belongs to the first track that loads, so one that is missing or cannot play passes it on.
        let start = *self.pending_start.peek();
        if let Some(start) = start {
            self.pending_start.set(None);
            if !duration.is_finite() {
                self.warn(t!("this media has no known length to jump in"));
            } else if start >= duration {
                self.warn(t!(
                    "start time {time} is past the end of the track ({length})",
                    time = format_time(start),
                    length = format_time(duration)
                ));
            } else {
                self.seek_to(start);
            }
        }
        self.apply_caption();
    }

    pub fn go(mut self, step: Step) {
        {
            let mut list = self.playlist.write();
            match step {
                Step::Next => list.next_playable(Entry::playable, &mut random),
                Step::Previous => list.previous_playable(Entry::playable),
                Step::Advance => list.advance_playable(Entry::playable, &mut random),
            }
        }
        self.load_current();
    }

    /// Plays the entry at `position`, which the user chose, so a struck-out entry gets another try, and earlier skips are not reported with it again.
    pub fn jump(mut self, position: usize) {
        self.skipped.set(Vec::new());
        {
            let mut list = self.playlist.write();
            list.jump(position);
            if let Some(entry) = list.items_mut().nth(position) {
                entry.broken = None;
            }
        }
        self.load_current();
    }

    /// Plays or pauses, as Space, the play button, and a click on the stage do. Once the playlist has finished, the first press shows the entry that played last, where it stopped, in its own colors, and the next starts the playlist over.
    pub fn toggle_pause(self) {
        if self.resume_ended() {
            return;
        }
        #[cfg(feature = "web")]
        match self.video.peek().as_ref() {
            Some(media) if !media.paused() => self.pause(),
            Some(_) => self.play(),
            None => {}
        }
        #[cfg(feature = "desktop")]
        if *self.paused.peek() {
            self.play();
        } else {
            self.pause();
        }
    }

    /// Forgets the loaded entry before a load, and keeps it as the one that played last when the playlist has finished, which it returns; loading another forgets that too.
    pub(super) fn unload(mut self) -> Option<u64> {
        let last = if self.playlist.peek().finished() {
            *self.loaded_entry.peek()
        } else {
            None
        };
        self.ended_entry.set(last);
        self.loaded_entry.set(None);
        last
    }

    /// Goes back into the entry that played last once the playlist has finished, which stays loaded where it stopped, as a seek or a frame step does, so that the picture shows it again in its own colors; returns whether it did.
    pub(super) fn resume_ended(mut self) -> bool {
        let Some(id) = *self.ended_entry.peek() else {
            return false;
        };
        let position = self
            .playlist
            .peek()
            .items()
            .position(|entry| entry.id == id && entry.playable());
        let finished = self.playlist.peek().finished();
        self.ended_entry.set(None);
        let (true, Some(position)) = (finished, position) else {
            return false;
        };
        self.playlist.write().jump(position);
        self.loaded_entry.set(Some(id));
        true
    }

    /// Plays the current track, or starts the playlist over once it has finished, and from the entry that played last, shown again at its end.
    pub fn play(mut self) {
        #[cfg(feature = "web")]
        let Some(media) = self.video.peek().clone() else {
            return;
        };
        #[cfg(feature = "web")]
        let at_end = media.ended();
        #[cfg(feature = "desktop")]
        let at_end = self
            .engine
            .peek()
            .as_ref()
            .is_some_and(|e| e.snapshot().ended);
        if self.playlist.peek().current().is_none() || at_end {
            let any = self.playlist.peek().items().any(Entry::playable);
            if any {
                self.playlist
                    .write()
                    .first_playable(Entry::playable, &mut random);
                self.load_current();
            } else if self.loaded() {
                self.warn(t!(
                    "nothing in the playlist can play: choose an entry to try it again"
                ));
            }
            return;
        }
        #[cfg(feature = "web")]
        self.start(&media);
        #[cfg(feature = "desktop")]
        if let Some(engine) = self.engine.peek().as_ref() {
            engine.play();
            self.paused.set(false);
            self.wake_poll();
            self.wake_draw();
        }
    }

    pub fn pause(#[allow(unused_mut)] mut self) {
        #[cfg(feature = "web")]
        if let Some(media) = self.video.peek().as_ref() {
            media.pause().or_note("pause the media");
        }
        #[cfg(feature = "desktop")]
        {
            if let Some(engine) = self.engine.peek().as_ref() {
                engine.pause();
            }
            self.paused.set(true);
            self.wake_poll();
        }
    }

    pub fn on_ended(self) {
        let looped = *self.ab_loop.peek();
        if let Some(AbLoop {
            start,
            end: Some(_),
        }) = looped
        {
            self.seek_to(start);
            self.play();
            return;
        }
        self.go(Step::Advance);
    }
}

/// Describes the entries skipped in a row, each as `path (reason)`, newest last.
fn skipped_text(skipped: &[String]) -> String {
    match skipped {
        [one] => t!("skipped {entry}", entry = one),
        _ => {
            let named = skipped
                .get(skipped.len().saturating_sub(SKIPS_NAMED)..)
                .unwrap_or(skipped);
            let more = skipped.len() - named.len();
            let count = skipped.len();
            let entries = named.join("; ");
            if more > 0 {
                t!(
                    "skipped {count} entries that cannot play: {entries}; and {more} more",
                    count,
                    entries,
                    more
                )
            } else {
                t!(
                    "skipped {count} entries that cannot play: {entries}",
                    count,
                    entries
                )
            }
        }
    }
}

/// Returns whether `file` can still be read; it cannot once the file moved.
///
/// Once the file is gone, Chromium reports a size of 0 and reads an empty slice without an error, but reading the whole file fails, which costs nothing at that size.
#[cfg(feature = "web")]
async fn readable(file: &File) -> bool {
    let read = if file.size() <= 0.0 {
        file.array_buffer()
    } else {
        match file.slice_with_i32_and_i32(0, 1) {
            Ok(start) => start.array_buffer(),
            Err(_) => return false,
        }
    };
    JsFuture::from(read).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_notices_name_the_latest_entries_and_count_the_rest() {
        let skipped: Vec<String> = (1..=5).map(|i| format!("{i}.wav (bad)")).collect();
        assert_eq!(skipped_text(&skipped[..1]), "skipped 1.wav (bad)");
        assert_eq!(
            skipped_text(&skipped[..2]),
            "skipped 2 entries that cannot play: 1.wav (bad); 2.wav (bad)"
        );
        assert_eq!(
            skipped_text(&skipped),
            "skipped 5 entries that cannot play: 3.wav (bad); 4.wav (bad); 5.wav (bad); and 2 more"
        );
    }
}
