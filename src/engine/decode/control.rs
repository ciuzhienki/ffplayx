//! What each command of the player does to the worker: loading, pausing, seeking, and the settings of playback.

use std::time::Instant;

use ffmpeg::{Packet, frame};
use ffmpeg_next as ffmpeg;

use super::pump::publish_video_frame;
use super::{Worker, push_warning};
use crate::engine::media::{Contents, OpenedMedia, before_target, open_audio, open_media, tb_sec};
use crate::engine::problems::{Failure, Warning};
use crate::engine::sub_ahead;

impl Worker {
    pub(super) fn load(&mut self, seq: u64, source: &str) {
        self.pause_output(true);
        self.audio.clear();
        self.audio.tap().clear();
        self.visuals.clear_video();
        self.media = None;

        // Each source starts with its subtitles on time, as the player's delay does.
        self.subtitle_ahead = None;
        self.subtitle_delay = 0.0;
        match open_media(seq, source, &self.wanted) {
            // A newer load or a stop follows in the commands.
            Err(Failure::Superseded) => {}
            Ok((opened, contents, warnings)) => {
                let has_picture = opened.video.is_some();
                let audio_stream = opened.audio.as_ref().map(|a| a.index);
                // A guessed frame time stays inside: the player says when it guesses.
                let frame_step = opened
                    .video
                    .as_ref()
                    .filter(|v| v.rate_known)
                    .map(|v| v.frame_step);
                let video_size = opened.video.as_ref().map(|v| v.native_size);
                let duration = opened.duration;
                self.paused = false;
                self.audio.set_clock(0.0, self.speed);
                self.pause_output(false);
                self.last_pump = Instant::now();
                if let Ok(mut snap) = self.snapshot.lock() {
                    snap.track_seq = seq;
                    snap.ready = true;
                    snap.paused = false;
                    snap.ended = false;
                    snap.position = 0.0;
                    snap.duration = duration;
                    snap.has_picture = has_picture;
                    snap.video_size = video_size;
                    snap.contents = contents;
                    snap.audio_stream = audio_stream;
                    snap.frame_step = frame_step;
                    snap.active_cues.clear();
                    snap.frames_dropped = 0;
                    snap.av_diff = None;
                    snap.error = None;
                    snap.warnings.extend(warnings.into_iter().map(|w| (seq, w)));
                }
                self.media = Some(opened);
            }
            Err(err) => {
                self.paused = true;
                if let Ok(mut snap) = self.snapshot.lock() {
                    snap.track_seq = seq;
                    snap.ready = false;
                    snap.paused = true;
                    snap.ended = false;
                    snap.has_picture = false;
                    snap.video_size = None;
                    snap.contents = Contents::default();
                    snap.audio_stream = None;
                    snap.frame_step = None;
                    snap.active_cues.clear();
                    snap.error = Some((seq, err));
                }
            }
        }
    }

    /// Pauses or plays the sound output; a device that refuses is a warning of the track.
    pub(super) fn pause_output(&self, paused: bool) {
        if let Err(reason) = self.audio.set_paused(paused) {
            let seq = self
                .snapshot
                .lock()
                .map(|s| s.track_seq)
                .unwrap_or_default();
            self.warn(seq, Warning::NoSound(reason));
        }
    }

    /// Tells the player once per source that its sound cannot be made.
    pub(super) fn sound_failed(&self, media: &mut OpenedMedia, reason: String) {
        if !media.sound_failed {
            media.sound_failed = true;
            self.warn(media.seq, Warning::NoSound(reason));
        }
    }

    pub(super) fn warn(&self, seq: u64, warning: Warning) {
        push_warning(&self.snapshot, seq, warning);
    }

    pub(super) fn stop(&mut self) {
        self.subtitle_ahead = None;
        self.paused = true;
        self.pause_output(true);
        self.audio.clear();
        self.audio.tap().clear();
        self.visuals.clear_video();
        self.media = None;
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.ready = false;
            snap.paused = true;
            snap.ended = false;
            snap.position = 0.0;
            snap.duration = f64::NAN;
            snap.has_picture = false;
            snap.video_size = None;
            snap.contents = Contents::default();
            snap.audio_stream = None;
            snap.frame_step = None;
            snap.active_cues.clear();
            snap.error = None;
        }
    }

    pub(super) fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        self.visuals.set_next_video_due(None);
        self.pause_output(paused);
        self.last_pump = Instant::now();
        if let Some(media) = &mut self.media {
            if paused {
                media.video_clock_base = if media.audio.is_some() {
                    self.audio.clock_seconds()
                } else {
                    media.video_clock_base
                        + media.video_clock_since.elapsed().as_secs_f64() * self.speed
                };
            } else {
                media.video_clock_since = Instant::now();
            }
        }
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.paused = paused;
        }
    }

    pub(super) fn set_speed(&mut self, rate: f64) {
        let rate = rate.clamp(0.1, 16.0);
        if (self.speed - rate).abs() < 1e-4 {
            return;
        }
        let now = self
            .media
            .as_ref()
            .map_or(0.0, |m| self.current_clock_for(m));
        self.speed = rate;
        self.visuals.set_next_video_due(None);
        if let Some(media) = &mut self.media {
            if let Some(audio) = &mut media.audio {
                audio.filter = None;
            }
            media.pending_audio.clear();
            media.pending_offset = 0;
            self.audio.clear();
            self.audio.set_clock(now, rate);
            media.video_clock_base = now;
            media.video_clock_since = Instant::now();
        }
    }

    /// Switches to the audio stream `index` where it plays now: a seek there drops the audio already decoded from the other stream.
    pub(super) fn select_audio(&mut self, index: usize) {
        let Some(media) = &self.media else {
            return;
        };
        if media.audio.as_ref().is_some_and(|a| a.index == index) {
            return;
        }
        let now = self.current_clock_for(media);
        let audio = match open_audio(&media.input, index) {
            Ok(audio) => audio,
            Err(err) => {
                self.warn(media.seq, Warning::AudioStream(index, err));
                return;
            }
        };
        if let Some(media) = &mut self.media {
            media.audio = Some(audio);
        }
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.audio_stream = Some(index);
        }
        self.seek(now, false);
    }

    /// Moves playback to `target`.
    ///
    /// An exact seek, which `mpv` makes to a position, plays from the target: what the decoders give from the key frame before it up to it is dropped. A fast seek, which `mpv` and FFplay make for the arrow keys, plays from a key frame near the target that is not back past where playback is when it goes forward, nor ahead of it when it goes back. A seek while paused, which shows the picture at the target, or in a source without a picture, where every packet starts anew, is exact all the same.
    pub(super) fn seek(&mut self, target: f64, fast: bool) {
        let now = self.media.as_ref().map(|m| self.current_clock_for(m));
        let paused = self.paused;
        let Some(media) = &mut self.media else {
            return;
        };
        let target = target.max(0.0);
        let ts = (target * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
        let near = match now {
            Some(now) if fast && !paused && media.video.is_some() => {
                let now = (now * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
                seek_near(&mut media.input, ts, now).is_ok()
            }
            _ => false,
        };
        if !near && let Err(err) = seek_input(&mut media.input, ts) {
            push_warning(&self.snapshot, media.seq, Warning::Seek(err.to_string()));
        }
        media.seek_target = (!near).then_some(target);
        media.skip_audio_frames = 0;
        if let Some(a) = &mut media.audio {
            a.decoder.flush();
            a.filter = None;
        }
        if let Some(v) = &mut media.video {
            v.decoder.flush();
            v.last_pts = target;
        }
        for sub in media.subtitles.values_mut() {
            sub.decoder.flush();
        }
        media.pending_audio.clear();
        media.pending_offset = 0;
        media.video_queue.clear();
        self.visuals.set_next_video_due(None);
        media.cues.clear();
        if let Some(ahead) = &self.subtitle_ahead {
            ahead.seek(target - self.subtitle_delay);
        }
        media.eof = false;
        media.clock_anchored = false;
        media.video_clock_base = target;
        media.video_clock_since = Instant::now();
        self.audio.clear();
        self.audio.tap().clear();
        self.audio.set_clock(target, self.speed);
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.position = target;
            snap.ended = false;
            snap.active_cues.clear();
        }
        // When paused on a video, decode and present one frame at the seek target so the picture updates immediately instead of staying frozen on the old frame.
        if self.paused && media.video.is_some() && self.visuals.wants_video() {
            let mut packet = Packet::empty();
            let mut preview_frame = None;
            let video_index = media.video.as_ref().map(|v| v.index);
            for _ in 0..256 {
                if packet.read(&mut media.input).is_err() {
                    break;
                }
                if Some(packet.stream()) != video_index {
                    continue;
                }
                if let Some(v) = &mut media.video
                    && v.decoder.send_packet(&packet).is_ok()
                {
                    loop {
                        let mut decoded = frame::Video::empty();
                        if v.decoder.receive_frame(&mut decoded).is_err() {
                            break;
                        }
                        let pts = decoded
                            .timestamp()
                            .map(|t| t as f64 * tb_sec(v.time_base))
                            .unwrap_or(target);
                        v.last_pts = pts;
                        preview_frame = Some(decoded);
                        if !before_target(pts, target, v.frame_step) {
                            break;
                        }
                    }
                    if preview_frame.is_some() && !before_target(v.last_pts, target, v.frame_step) {
                        break;
                    }
                }
            }
            if let (Some(v), Some(src)) = (&mut media.video, preview_frame) {
                publish_video_frame(&self.visuals, v, &src);
            }
            // A decoder on several threads returns its first frame many packets later, and the sound among them is gone, so playing would start late: reading starts again at the key frame before the target, and what comes before the target is dropped again.
            if seek_input(&mut media.input, ts).is_ok()
                && let Some(v) = &mut media.video
            {
                v.decoder.flush();
                v.last_pts = target;
            }
        }
    }

    pub(super) fn current_clock_for(&self, media: &OpenedMedia) -> f64 {
        if media.audio.is_some() {
            self.audio.clock_seconds()
        } else if self.paused {
            media.video_clock_base
        } else {
            media.video_clock_base + media.video_clock_since.elapsed().as_secs_f64() * self.speed
        }
    }

    pub(super) fn set_subtitle_delay(&mut self, delay: f64) {
        self.subtitle_delay = delay;
        let Some(mut media) = self.media.take() else {
            return;
        };
        let clock = self.current_clock_for(&media);
        sub_ahead::follow_delay(&mut self.subtitle_ahead, &media, clock, delay);
        {
            let active = self.update_cues(&mut media.cues, clock);
            if let Ok(mut snap) = self.snapshot.lock()
                && snap.track_seq == media.seq
            {
                snap.show_cues(active);
            }
        }
        self.media = Some(media);
    }
}

/// Moves `input` to a key frame near `ts` on its side of `now`, the time of playback: at or after `ts` going forward, at or before it going back, as FFplay bounds its seeks. With no such key frame, it fails.
fn seek_near(
    input: &mut ffmpeg::format::context::Input,
    ts: i64,
    now: i64,
) -> Result<(), ffmpeg::Error> {
    if ts > now {
        input.seek(ts, now..)
    } else {
        input.seek(ts, ..now)
    }
}

/// Moves `input` to the key frame at or before `ts`, or else after it.
fn seek_input(input: &mut ffmpeg::format::context::Input, ts: i64) -> Result<(), ffmpeg::Error> {
    input.seek(ts, ..ts).or_else(|_| input.seek(ts, ts..))
}
