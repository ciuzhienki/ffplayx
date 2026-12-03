//! The step of the worker loop: reading packets, decoding them into audio and video, and publishing the video frame that is due.

use std::time::Instant;

use ffmpeg::format::Pixel;
use ffmpeg::software::scaling::{Context as Scaler, Flags};
use ffmpeg::{Packet, frame};
use ffmpeg_next as ffmpeg;

use super::Worker;
use crate::engine::media::{OpenedMedia, VideoStream, before_target, skip_early_audio, tb_sec};
use crate::engine::payload::{fit_size, pack_rgba_payload, pack_yuv420p_payload};
use crate::engine::problems::{Failure, Warning};
use crate::engine::sub_ahead;
use crate::engine::subtitles;
use crate::engine::tempo::AudioFilter;
use crate::engine::visuals::VisualHost;

impl Worker {
    pub(super) fn step(&mut self) {
        if self.paused {
            return;
        }
        let Some(mut media) = self.media.take() else {
            return;
        };

        self.flush_pending_audio(&mut media);

        if !self.audio.has_device() && media.audio.is_some() {
            let dt = self.last_pump.elapsed().as_secs_f64().min(0.1);
            self.last_pump = Instant::now();
            let frames = (dt * f64::from(self.audio.sample_rate())).round() as usize;
            if frames > 0 {
                self.audio.pump_silent(frames);
            }
        }

        let target_frames = (self.audio.sample_rate() as usize / 4)
            .min(self.audio.capacity_frames().saturating_sub(2048));
        let max_pending_samples = (self.audio.sample_rate() as usize) * 4;
        let mut packets_read = 0;
        while !media.eof && packets_read < 48 {
            let need_audio = media.audio.is_some()
                && media.pending_offset >= media.pending_audio.len()
                && self.audio.queued_frames() < target_frames;
            // Keep feeding video even when audio is ahead in interleaved containers, capped by `max_pending_samples` so memory stays bounded.
            let need_video = media.video.is_some()
                && media.video_queue.len() < 6
                && media
                    .pending_audio
                    .len()
                    .saturating_sub(media.pending_offset)
                    < max_pending_samples;
            if (!need_audio && !need_video) || media.video_queue.len() >= 16 {
                break;
            }
            let mut packet = Packet::empty();
            match packet.read(&mut media.input) {
                Ok(()) => {
                    packets_read += 1;
                    self.decode_packet(&mut media, &packet);
                    self.flush_pending_audio(&mut media);
                }
                Err(ffmpeg::Error::Eof) => {
                    media.eof = true;
                    self.drain_decoders(&mut media);
                    self.flush_pending_audio(&mut media);
                }
                Err(err) => {
                    media.eof = true;
                    let failure = Failure::from(err);
                    if failure != Failure::Superseded {
                        self.warn(media.seq, Warning::Stopped(failure));
                    }
                }
            }
        }

        let clock = self.current_clock_for(&media);
        self.present_video(&mut media, clock);

        let active_cues = self.update_cues(&mut media, clock);

        let audio_queued = self.audio.queued_frames();
        let video_queued = media.video_queue.len();
        let audio_done = media.audio.is_none()
            || (media.pending_offset >= media.pending_audio.len() && audio_queued == 0);
        let video_done = video_queued == 0;
        let ended = media.eof && audio_done && video_done;

        if let Ok(mut snap) = self.snapshot.lock()
            && snap.track_seq == media.seq
        {
            snap.position = if media.duration.is_finite() {
                clock.clamp(0.0, media.duration)
            } else {
                clock.max(0.0)
            };
            snap.audio_queued_frames = audio_queued;
            snap.video_queue_len = video_queued;
            snap.active_cues = active_cues;
            snap.frames_dropped = media.frames_dropped;
            snap.av_diff = media.av_diff;
            if ended {
                snap.ended = true;
                snap.paused = true;
                self.paused = true;
                self.pause_output(true);
            }
        }

        self.media = Some(media);
    }

    pub(super) fn flush_pending_audio(&self, media: &mut OpenedMedia) {
        if media.pending_offset >= media.pending_audio.len() {
            media.pending_audio.clear();
            media.pending_offset = 0;
            return;
        }
        let pending = media
            .pending_audio
            .get(media.pending_offset..)
            .unwrap_or_default();
        let taken = self.audio.push(pending);
        media.pending_offset += taken;
        if media.pending_offset >= media.pending_audio.len() {
            media.pending_audio.clear();
            media.pending_offset = 0;
        }
    }

    pub(super) fn decode_packet(&self, media: &mut OpenedMedia, packet: &Packet) {
        let index = packet.stream();
        let mut sound_failure = None;
        if let Some(a) = &mut media.audio
            && index == a.index
            && a.decoder.send_packet(packet).is_ok()
        {
            let mut decoded = frame::Audio::empty();
            while a.decoder.receive_frame(&mut decoded).is_ok() {
                if !media.clock_anchored {
                    let pts = decoded
                        .timestamp()
                        .map(|t| t as f64 * tb_sec(a.time_base))
                        .unwrap_or(0.0)
                        .max(0.0);
                    // After an exact seek, the sound from the key frame to the target is dropped once filtered, where its length follows the speed.
                    let start = match media.seek_target {
                        Some(target) if pts < target => {
                            let rate = f64::from(self.audio.sample_rate()) / self.speed;
                            media.skip_audio_frames = ((target - pts) * rate).round() as usize;
                            target
                        }
                        _ => pts,
                    };
                    self.audio.set_clock(start, self.speed);
                    media.clock_anchored = true;
                }
                let out_rate = self.audio.sample_rate();
                let need_new = a.filter.as_ref().is_none_or(|f| {
                    f.out_rate() != out_rate
                        || !f.matches(
                            decoded.rate(),
                            decoded.format(),
                            decoded.channel_layout(),
                            decoded.channels(),
                            self.speed,
                        )
                });
                if need_new {
                    a.filter = match AudioFilter::new(
                        decoded.rate(),
                        decoded.format(),
                        decoded.channel_layout(),
                        decoded.channels(),
                        out_rate,
                        self.speed,
                    ) {
                        Ok(filter) => Some(filter),
                        Err(reason) => {
                            sound_failure = Some(reason);
                            None
                        }
                    };
                }
                let from = media.pending_audio.len();
                if let Some(filter) = &mut a.filter
                    && let Err(reason) = filter.process(&decoded, &mut media.pending_audio)
                {
                    sound_failure = Some(reason);
                }
                skip_early_audio(&mut media.pending_audio, from, &mut media.skip_audio_frames);
            }
            if let Some(reason) = sound_failure {
                self.sound_failed(media, reason);
            }
            return;
        }

        if let Some(v) = &mut media.video
            && index == v.index
            && v.decoder.send_packet(packet).is_ok()
        {
            loop {
                let mut decoded = frame::Video::empty();
                if v.decoder.receive_frame(&mut decoded).is_err() {
                    break;
                }
                let pts = decoded
                    .timestamp()
                    .map(|t| t as f64 * tb_sec(v.time_base))
                    .unwrap_or(v.last_pts + v.frame_step);
                v.last_pts = pts;
                if media
                    .seek_target
                    .is_some_and(|target| before_target(pts, target, v.frame_step))
                {
                    continue;
                }
                // Without sound, the clock starts with the first picture that shows, so decoding up to the target of an exact seek does not make it late.
                if media.audio.is_none() && !media.clock_anchored {
                    media.video_clock_base = media.seek_target.unwrap_or(pts).max(0.0);
                    media.video_clock_since = Instant::now();
                    media.clock_anchored = true;
                }
                media.video_queue.push_back((pts, decoded));
            }
            return;
        }

        if let Some(sub) = media.subtitles.get_mut(&index)
            && let Some(cue) =
                subtitles::decode_packet(&mut sub.decoder, packet, index, sub.time_base)
            && !media.cues.iter().any(|c| sub_ahead::same_cue(c, &cue))
        {
            media.cues.push(cue);
        }
    }

    pub(super) fn drain_decoders(&self, media: &mut OpenedMedia) {
        if let Err(reason) = media.drain_decoders() {
            self.sound_failed(media, reason);
        }
    }

    pub(super) fn update_cues(
        &mut self,
        media: &mut OpenedMedia,
        clock: f64,
    ) -> Vec<(usize, String)> {
        sub_ahead::active_cues(
            self.subtitle_ahead.as_ref(),
            &mut media.cues,
            clock,
            self.subtitle_delay,
        )
    }

    pub(super) fn present_video(&self, media: &mut OpenedMedia, clock: f64) {
        let Some(v) = &mut media.video else {
            return;
        };
        let mut latest = None;
        while let Some(&(pts, _)) = media.video_queue.front() {
            if pts <= clock + 0.008 {
                if latest.is_some() {
                    media.frames_dropped += 1;
                }
                latest = media.video_queue.pop_front();
            } else {
                break;
            }
        }
        let next_due = media
            .video_queue
            .front()
            .map(|&(pts, _)| ((pts - clock) / self.speed.max(0.1)).max(0.0));
        self.visuals.set_next_video_due(next_due);
        let Some((pts, src)) = latest else {
            return;
        };
        media.av_diff = Some(pts - clock);
        if !self.visuals.wants_video() {
            return;
        }
        publish_video_frame(&self.visuals, v, &src);
    }
}

pub(super) fn publish_video_frame(visuals: &VisualHost, v: &mut VideoStream, src: &frame::Video) {
    let (max_w, max_h) = visuals.target_video_size();
    let (mut dst_w, mut dst_h) = fit_size(src.width(), src.height(), max_w, max_h);
    let prefer_yuv = visuals.prefer_yuv();
    let dst_fmt = if prefer_yuv {
        dst_w = (dst_w & !1).max(2);
        dst_h = (dst_h & !1).max(2);
        Pixel::YUV420P
    } else {
        Pixel::RGBA
    };

    let seq = visuals.next_video_seq();
    if dst_fmt == Pixel::YUV420P
        && src.format() == Pixel::YUV420P
        && src.width() == dst_w
        && src.height() == dst_h
    {
        // Fast path: decoded YUV420P already matches display bounds; skip CPU `swscale`.
        let payload = pack_yuv420p_payload(seq, src, dst_w, dst_h);
        visuals.publish_video_payload(seq, payload);
        return;
    }

    let key = (
        src.format(),
        src.width(),
        src.height(),
        dst_fmt,
        dst_w,
        dst_h,
    );
    let need_scaler = v
        .scaler
        .as_ref()
        .is_none_or(|s| (s.0, s.1, s.2, s.3, s.4, s.5) != key);
    if need_scaler {
        if let Ok(scaler) = Scaler::get(
            src.format(),
            src.width(),
            src.height(),
            dst_fmt,
            dst_w,
            dst_h,
            Flags::FAST_BILINEAR,
        ) {
            v.scaler = Some((key.0, key.1, key.2, key.3, key.4, key.5, scaler));
        } else {
            return;
        }
    }
    if let Some((_, _, _, _, _, _, scaler)) = &mut v.scaler {
        let mut converted = frame::Video::empty();
        if scaler.run(src, &mut converted).is_ok() {
            let payload = if dst_fmt == Pixel::YUV420P {
                pack_yuv420p_payload(seq, &converted, dst_w, dst_h)
            } else {
                pack_rgba_payload(seq, &converted, dst_w, dst_h)
            };
            visuals.publish_video_payload(seq, payload);
        }
    }
}
