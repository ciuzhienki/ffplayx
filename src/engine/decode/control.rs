//! What each command of the player does to the worker: loading, pausing, seeking, and the settings of playback.

use std::time::Instant;

use super::Worker;
use crate::engine::media::{OpenedMedia, open_media};
use crate::engine::problems::{Failure, Warning};
use crate::engine::sub_ahead;

impl Worker {
    pub(super) fn load(&mut self, seq: u64, source: &str) {
        self.unload();
        match open_media(seq, source, &self.wanted) {
            // A newer load or a stop follows in the commands.
            Err(Failure::Superseded) => {}
            Ok((opened, contents, warnings)) => {
                if let Ok(mut snap) = self.snapshot.lock() {
                    let video = opened.video.as_ref();
                    snap.reset(seq);
                    snap.ready = true;
                    snap.duration = opened.duration;
                    snap.has_picture = video.is_some();
                    snap.video_size = video.map(|v| v.seen_size);
                    // A guessed frame time stays inside: the player says when it guesses.
                    snap.frame_step = video.filter(|v| v.rate_known).map(|v| v.frame_step);
                    snap.audio_stream = opened.audio.as_ref().map(|a| a.index);
                    snap.contents = contents;
                    snap.warnings.extend(warnings.into_iter().map(|w| (seq, w)));
                }
                self.media = Some(opened);
                if !self.audio.has_device() {
                    self.reopen_output();
                }
                self.visuals.wake_picture();
                self.set_paused(false);
            }
            Err(err) => {
                if let Ok(mut snap) = self.snapshot.lock() {
                    snap.reset(seq);
                    snap.error = Some((seq, err));
                }
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.unload();
        if let Ok(mut snap) = self.snapshot.lock() {
            let seq = snap.track_seq;
            snap.reset(seq);
        }
    }

    /// Drops the source with what it left to play and to show.
    fn unload(&mut self) {
        self.media = None;
        self.subtitle_ahead = None;
        // Each source starts with its subtitles on time, as the player's delay does.
        self.subtitle_delay = 0.0;
        self.paused = true;
        self.pause_output(true);
        self.audio.restart(0.0, self.speed);
        self.audio.tap().clear();
        self.visuals.clear_video();
    }

    pub(super) fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        self.visuals.set_next_video_due(None);
        self.pause_output(paused);
        self.last_pump = Instant::now();
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.paused = paused;
        }
        // A video paused before it started shows its first picture all the same.
        let unseen = |media: &OpenedMedia| media.video.is_some() && !media.started;
        if paused && self.media.as_ref().is_some_and(unseen) {
            self.refresh_picture();
        }
    }

    /// Pauses or plays the sound output.
    pub(super) fn pause_output(&mut self, paused: bool) {
        if !self.audio.set_paused(paused) {
            // The device may have gone away while paused, and another may be there.
            self.reopen_output();
        }
    }

    /// Opens the sound output again, and tells the player if that left it without a device.
    pub(super) fn reopen_output(&mut self) {
        let clock = self.audio.clock();
        if let Some(rate) = self.audio.reopen() {
            match self.media.as_mut().and_then(|m| m.audio.as_mut()) {
                Some(sound) => sound.change_rate(&mut self.audio, rate, self.speed),
                None => self.audio.restart(clock, self.speed),
            }
        }
        let warning = self.audio.warning();
        if let Ok(mut snap) = self.snapshot.lock()
            && snap.audio_warning.as_deref() != warning
        {
            snap.audio_warning = warning.map(str::to_string);
            if let Some(reason) = warning {
                let seq = snap.track_seq;
                snap.warnings
                    .push((seq, Warning::NoSound(reason.to_string())));
            }
        }
    }

    pub(super) fn set_speed(&mut self, rate: f64) {
        let rate = rate.clamp(0.1, 16.0);
        if (self.speed - rate).abs() < 1e-4 {
            return;
        }
        let old = std::mem::replace(&mut self.speed, rate);
        self.visuals.set_next_video_due(None);
        match self.media.as_mut().and_then(|m| m.audio.as_mut()) {
            Some(sound) => sound.change_speed(&mut self.audio, old, rate),
            None => self.audio.change_speed(0, rate),
        }
    }

    /// Switches to the audio stream `index` where it plays now: a seek there drops the audio already read from the other stream.
    pub(super) fn select_audio(&mut self, index: usize) {
        let Some(media) = &mut self.media else {
            return;
        };
        if media.audio.as_ref().is_some_and(|a| a.index == index) {
            return;
        }
        // Where the source cannot seek, the new sound comes in after what is queued of the old one.
        if let Err(err) = media.use_audio(index, self.audio.queued_to()) {
            let seq = media.seq;
            self.warn(seq, Warning::AudioStream(index, err));
            return;
        }
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.audio_stream = Some(index);
        }
        self.seek(self.audio.clock(), false);
    }

    /// Moves playback to `target`.
    ///
    /// An exact seek, which `mpv` makes to a position, plays from the target: what the decoders give from the key frame before it up to it is dropped. A fast seek, which `mpv` and FFplay make for the arrow keys, plays from a key frame near the target that is not back past where playback is when it goes forward, nor ahead of it when it goes back. A seek while paused, which shows the picture at the target, or in a source without a picture, where every packet starts anew, is exact all the same.
    pub(super) fn seek(&mut self, target: f64, fast: bool) {
        let Some(mut media) = self.media.take() else {
            return;
        };
        let target = target.max(0.0);
        let fast = fast && !self.paused && media.video.is_some();
        match media.seek(target, self.audio.clock(), fast) {
            Ok(()) => self.start_from(&mut media, target),
            // It plays on from where it was.
            Err(err) => self.warn(media.seq, Warning::Seek(err.to_string())),
        }
        self.media = Some(media);
    }

    /// Sets the clock to `target`, to which `media` moved, and shows the picture there while paused.
    fn start_from(&mut self, media: &mut OpenedMedia, target: f64) {
        if let Some(ahead) = &self.subtitle_ahead {
            ahead.seek(target - self.subtitle_delay);
        }
        self.audio.restart(target, self.speed);
        self.audio.tap().clear();
        self.visuals.set_next_video_due(None);
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.ended = false;
        }
        self.report(media, target, false);
        if self.paused && media.video.is_some() {
            self.refresh_picture();
        }
    }

    pub(super) fn set_subtitle_delay(&mut self, delay: f64) {
        self.subtitle_delay = delay;
        let Some(mut media) = self.media.take() else {
            return;
        };
        let clock = self.audio.clock();
        sub_ahead::follow_delay(&mut self.subtitle_ahead, &media, clock, delay);
        self.report(&mut media, clock, false);
        self.media = Some(media);
    }
}
