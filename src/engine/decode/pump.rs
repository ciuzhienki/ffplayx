//! How playback goes on, step by step: the source is read as far as the sound or the picture lacks packets, the output gets its sound, and the frame that is due goes to the page.
//!
//! The output counts the clock by what it plays, sound or the silence in place of it, so that the picture keeps time with or without a sound. A quarter of a second is queued there, and the steps between are short, so the commands of the player never wait for long.

use std::time::{Duration, Instant};

use ffmpeg::Packet;
use ffmpeg_next as ffmpeg;

use super::Worker;
use crate::engine::media::OpenedMedia;
use crate::engine::problems::{Failure, Warning};
use crate::engine::sound::AudioStream;
use crate::engine::sub_ahead;
use crate::engine::video::{Decoded, LEAD_S, VideoStream};

/// How long a step reads and decodes before it looks for commands.
const SLICE: Duration = Duration::from_millis(10);

/// The longest wait between two steps, in seconds: in view, where subtitles come up and the visuals follow the sound that is played without a device, and otherwise.
const WAIT_S: f64 = 0.016;
const WAIT_UNSEEN_S: f64 = 0.05;

impl Worker {
    /// Plays on, or draws the picture that the page asks for while paused. Returns how long to wait for a command before the next step, or `None` when only a command leads to one.
    pub(super) fn step(&mut self) -> Option<Duration> {
        if !self.paused && self.audio.wants_device() {
            self.reopen_output();
        }
        let asked = self.visuals.is_drawing_video();
        let Some(mut media) = self.media.take() else {
            if asked {
                self.visuals.clear_video();
            }
            return None;
        };
        let wait = if !self.paused {
            Some(self.play_on(&mut media))
        } else if asked {
            self.draw_paused(&mut media)
        } else {
            None
        };
        self.media = Some(media);
        wait
    }

    fn play_on(&mut self, media: &mut OpenedMedia) -> Duration {
        self.play_silently();
        let until = Instant::now() + SLICE;
        let mut busy = true;
        while busy && Instant::now() < until {
            busy = self.work(media);
        }
        let clock = self.audio.clock();
        let shown = media.started && self.present(media, clock);
        let ended = media.started
            && media.eof
            && media.audio.as_ref().is_none_or(AudioStream::is_over)
            && self.audio.queued_frames() == 0;
        self.report(media, clock, ended);
        if ended {
            self.paused = true;
            self.pause_output(true);
            // The last picture may still be on its way through the decoder.
            if media.video.as_ref().is_some_and(|v| !v.reaches(clock)) {
                self.refresh_picture();
            }
            return Duration::ZERO;
        }
        if busy || shown {
            return Duration::ZERO;
        }
        let longest = if self.audio.has_device() && !self.visuals.is_seen() {
            WAIT_UNSEEN_S
        } else {
            WAIT_S
        };
        let next = media.video.as_ref().and_then(|v| v.next_in(clock));
        let wait = next.map_or(longest, |left| (left - LEAD_S) / self.speed);
        Duration::from_secs_f64(wait.clamp(0.001, longest))
    }

    /// Plays by the time that passes, where there is no device to do it.
    fn play_silently(&mut self) {
        let now = Instant::now();
        let rate = f64::from(self.audio.sample_rate());
        let since = now.saturating_duration_since(self.last_pump).as_secs_f64();
        if self.audio.has_device() || since > 0.1 {
            // As a device does after a stall, it goes on from where it stopped.
            self.last_pump = now;
        }
        if !self.audio.has_device() {
            let frames = (since.min(0.1) * rate) as usize;
            self.audio.pump_silent(frames);
            if since <= 0.1 {
                self.last_pump += Duration::from_secs_f64(frames as f64 / rate);
            }
        }
    }

    /// Does one piece of the work that is left at this time, and returns whether there may be more.
    fn work(&mut self, media: &mut OpenedMedia) -> bool {
        let clock = self.start_clock(media);
        let mut starved = if media.started {
            self.feed_output(media, clock)
        } else {
            media.audio.as_ref().is_some_and(|a| !a.has_sound())
        };
        let mut decoded = false;
        if let Some(video) = &mut media.video {
            media.frames_dropped += video.follow(clock, self.visuals.picture_awake()) as u64;
            decoded = video.decode(media.eof) == Decoded::Some;
            starved |= video.needs_packets(clock);
        }
        let read = starved && media.can_read(clock) && self.read_packet(media);
        read || decoded
    }

    /// Returns the time for which the source is read. After opening or seeking, the clock starts once the first sound and picture are there: at the target of an exact seek, or else with the earlier of the two.
    fn start_clock(&mut self, media: &mut OpenedMedia) -> f64 {
        if media.started {
            return self.audio.clock();
        }
        let exact = media.seek_target.filter(|_| media.video.is_some());
        let (at, has_sound) = if let Some(target) = exact {
            (target, media.audio.as_ref().is_some_and(|a| a.has_sound()))
        } else {
            let sound = media.audio.as_mut().and_then(|a| a.first(media.eof));
            let picture = media.video.as_ref().and_then(|v| v.line.first());
            let first = sound.into_iter().chain(picture).reduce(f64::min);
            let target = media.seek_target.unwrap_or(0.0);
            let at = first.map_or_else(|| self.audio.clock(), |first| first.max(target));
            (at, sound.is_some())
        };
        // One of the two may come much later, or not at all.
        let blocked = !media.can_read(at);
        let sound_ready = has_sound || media.audio.is_none() || blocked;
        let picture_ready = media
            .video
            .as_ref()
            .is_none_or(|v| v.is_ready() || blocked && !media.eof && v.line.is_empty());
        if sound_ready && picture_ready {
            self.audio.restart(at, self.speed);
            if let Some(sound) = &mut media.audio {
                sound.start(at);
            }
            media.started = true;
            media.seek_target = None;
            self.last_pump = Instant::now();
        }
        at
    }

    /// Fills the output, with silence where no sound is to come. Returns whether it lacks sound that has yet to be read.
    fn feed_output(&mut self, media: &mut OpenedMedia, clock: f64) -> bool {
        let holes = media.video.is_some();
        if let Some(sound) = &mut media.audio {
            let hungry = sound.feed(&mut self.audio, self.speed, media.eof, holes);
            if let Some(reason) = sound.failure.take()
                && !std::mem::replace(&mut media.sound_failed, true)
            {
                self.warn(media.seq, Warning::NoSound(reason));
            }
            if !hungry || media.can_read(clock) {
                return hungry;
            }
        }
        let mut frames = self.audio.missing_frames();
        if media.eof {
            let left = (media.picture_end() - self.audio.queued_to()) / self.speed;
            let left = (left * f64::from(self.audio.sample_rate())).ceil();
            frames = frames.min(left.max(0.0) as usize);
        }
        match &mut media.audio {
            Some(sound) => sound.pad(&mut self.audio, frames),
            None => {
                self.audio.push_silence(frames);
            }
        }
        false
    }

    /// Reads a packet for its stream, or notes that the source is over. Returns whether there was either.
    fn read_packet(&self, media: &mut OpenedMedia) -> bool {
        let mut packet = Packet::empty();
        match packet.read(&mut media.input) {
            Ok(()) => media.take(packet),
            Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => return false,
            Err(err) => {
                media.eof = true;
                let failure = Failure::from(err);
                if err != ffmpeg::Error::Eof && failure != Failure::Superseded {
                    self.warn(media.seq, Warning::Stopped(failure));
                }
            }
        }
        true
    }

    /// Shows the frame that is due at `clock`, and returns whether it was drawn.
    fn present(&self, media: &mut OpenedMedia, clock: f64) -> bool {
        let Some(video) = &mut media.video else {
            return false;
        };
        let due = video.advance(clock);
        let left = video.next_in(clock).map(|left| left / self.speed);
        self.visuals.set_next_video_due(left);
        if due > 0 {
            media.av_diff = video.shown().map(|shown| shown - clock);
            if video.is_awake() {
                media.frames_dropped += due as u64 - 1;
            }
        }
        let asked = self.visuals.is_drawing_video() && video.is_awake() && video.reaches(clock);
        if asked || due > 0 && self.visuals.is_watched() {
            video.draw(&self.visuals);
            return true;
        }
        // While the decoder sleeps, no frame is due, yet the clock leaves the picture behind.
        if due > 0 || !video.is_awake() {
            self.visuals.pass_over_video();
        }
        false
    }

    /// Has the picture of a paused clock drawn, if the page shows it, or else noted for when it does.
    pub(super) fn refresh_picture(&self) {
        if self.visuals.wants_video() && self.visuals.picture_awake() {
            self.visuals.expect_video();
        } else {
            self.visuals.pass_over_video();
        }
    }

    /// Decodes up to the picture of the paused clock, and draws it. Returns `None` once that is done.
    fn draw_paused(&self, media: &mut OpenedMedia) -> Option<Duration> {
        let clock = self.audio.clock();
        let until = Instant::now() + SLICE;
        loop {
            let Some(video) = &mut media.video else {
                self.visuals.clear_video();
                return None;
            };
            video.follow(clock, true);
            let goes_on = !video.reaches(clock)
                && match video.decode(media.eof) {
                    Decoded::Some => true,
                    // Frames before the clock take all the room.
                    Decoded::Nothing => video.advance(clock) > 0,
                    Decoded::Starved => media.can_read(clock) && self.read_packet(media),
                };
            if !goes_on {
                break;
            }
            if Instant::now() >= until {
                return Some(Duration::ZERO);
            }
        }
        if let Some(video) = &mut media.video {
            video.settle(clock);
            video.draw(&self.visuals);
        }
        // Subtitles were read on the way there.
        self.report(media, clock, false);
        None
    }

    /// Tells the player where playback is at `clock`, and whether it ended there.
    pub(super) fn report(&self, media: &mut OpenedMedia, clock: f64, ended: bool) {
        let cues = sub_ahead::active_cues(
            self.subtitle_ahead.as_ref(),
            &mut media.cues,
            clock,
            self.subtitle_delay,
        );
        if let Ok(mut snap) = self.snapshot.lock()
            && snap.track_seq == media.seq
        {
            // Unlike `clamp`, `min` passes over an unknown duration.
            snap.position = clock.max(0.0).min(media.duration);
            snap.shown = media
                .video
                .as_ref()
                .filter(|v| v.is_awake())
                .and_then(VideoStream::shown);
            snap.audio_queued_frames = self.audio.queued_frames();
            snap.video_queue_len = media.video.as_ref().map_or(0, |v| v.queued());
            snap.show_cues(cues);
            snap.frames_dropped = media.frames_dropped;
            snap.av_diff = media.av_diff;
            if ended {
                snap.ended = true;
                snap.paused = true;
            }
        }
    }
}
