//! Background FFmpeg reading, decoding, A/V synchronization, and seeking loop: the worker and its commands here, what each command does in `control`, and the loop that decodes and publishes in `pump`.

mod control;
mod pump;

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::audio::AudioOut;
use super::media::OpenedMedia;
use super::problems::{Wanted, Warning};
use super::snapshot::Snapshot;
use super::sub_ahead::SubtitleAhead;
use super::visuals::VisualHost;

pub(crate) enum Command {
    Load {
        seq: u64,
        source: String,
    },
    Play,
    Pause,
    /// Moves to this time: exactly, or else fast, to a key frame near it.
    Seek {
        target: f64,
        fast: bool,
    },
    SetVolume(f64),
    SetMuted(bool),
    SetSpeed(f64),
    SelectAudio(usize),
    /// Shows embedded subtitles this many seconds later, or earlier when negative.
    SetSubtitleDelay(f64),
    Stop,
    Shutdown,
}

struct Worker {
    audio: AudioOut,
    visuals: Arc<VisualHost>,
    snapshot: Arc<Mutex<Snapshot>>,
    media: Option<OpenedMedia>,
    paused: bool,
    speed: f64,
    last_pump: Instant,
    subtitle_delay: f64,
    /// Reads subtitle packets ahead of playback while the delay is not zero.
    subtitle_ahead: Option<SubtitleAhead>,
    wanted: Wanted,
}

pub(crate) fn run_worker(
    rx: Receiver<Command>,
    audio: AudioOut,
    visuals: Arc<VisualHost>,
    snapshot: Arc<Mutex<Snapshot>>,
    wanted: Wanted,
) {
    if let Some(warning) = audio.warning()
        && let Ok(mut snap) = snapshot.lock()
    {
        snap.audio_warning = Some(warning.to_string());
    }
    let mut worker = Worker {
        audio,
        visuals,
        snapshot,
        media: None,
        paused: true,
        speed: 1.0,
        last_pump: Instant::now(),
        subtitle_delay: 0.0,
        subtitle_ahead: None,
        wanted,
    };
    loop {
        let cmd = if worker.is_idle() {
            match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        } else {
            let timeout = worker.next_wait();
            match rx.recv_timeout(timeout) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        if let Some(cmd) = cmd {
            if !worker.handle(cmd) {
                break;
            }
            let mut handled = 1;
            while let Ok(more) = rx.try_recv() {
                if !worker.handle(more) {
                    return;
                }
                handled += 1;
            }
            if let Ok(mut snap) = worker.snapshot.lock() {
                snap.handled += handled;
            }
        }
        worker.step();
    }
}

impl Worker {
    fn is_idle(&self) -> bool {
        self.media.is_none() || self.paused
    }

    /// The worker only needs a short wait if the next step can read a packet.
    fn needs_packet(&self, media: &OpenedMedia) -> bool {
        if media.eof || media.video_queue.len() >= 16 {
            return false;
        }
        let pending = media
            .pending_audio
            .len()
            .saturating_sub(media.pending_offset);
        let need_audio = media.audio.is_some()
            && pending == 0
            && self.audio.queued_frames() < self.audio.target_frames();
        // Interleaved video may need more packets while audio is ahead. Limit the backlog to two seconds of stereo samples.
        let need_video = media.video.is_some()
            && media.video_queue.len() < 6
            && pending < self.audio.sample_rate() as usize * 4;
        need_audio || need_video
    }

    fn next_wait(&self) -> Duration {
        let Some(media) = &self.media else {
            return Duration::from_millis(16);
        };
        if self.paused {
            return Duration::from_millis(16);
        }
        if self.needs_packet(media) {
            return Duration::from_millis(1);
        }
        if let Some(&(next_pts, _)) = media.video_queue.front() {
            let clock = self.current_clock_for(media);
            let remaining = ((next_pts - clock) / self.speed.max(0.1)).clamp(0.001, 0.008);
            return Duration::from_secs_f64(remaining);
        }
        Duration::from_millis(4)
    }

    fn handle(&mut self, cmd: Command) -> bool {
        match cmd {
            Command::Load { seq, source } => self.load(seq, &source),
            Command::Play => self.set_paused(false),
            Command::Pause => self.set_paused(true),
            Command::Seek { target, fast } => self.seek(target, fast),
            Command::SetVolume(vol) => self.audio.set_volume(vol as f32),
            Command::SetMuted(muted) => self.audio.set_muted(muted),
            Command::SetSpeed(rate) => self.set_speed(rate),
            Command::SelectAudio(index) => self.select_audio(index),
            Command::SetSubtitleDelay(delay) => self.set_subtitle_delay(delay),
            Command::Stop => self.stop(),
            Command::Shutdown => return false,
        }
        true
    }
}

fn push_warning(snapshot: &Mutex<Snapshot>, seq: u64, warning: Warning) {
    if let Ok(mut snap) = snapshot.lock() {
        snap.warnings.push((seq, warning));
    }
}
