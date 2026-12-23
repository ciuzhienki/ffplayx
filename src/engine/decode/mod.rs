//! The decoding thread: its worker and the commands to it here, what each command does in `control`, and how playback goes on in `pump`.

mod control;
mod pump;

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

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
    /// Wakes the worker for a picture that the page waits for.
    Draw,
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
    /// Up to when the output played without a sound device.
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
    // The player asks for this once it started the engine; what comes later is a warning of the track.
    if let Ok(mut snap) = worker.snapshot.lock() {
        snap.audio_warning = worker.audio.warning().map(str::to_string);
    }
    let mut wait = None;
    loop {
        let first = match wait {
            // Nothing is left to do until a command comes.
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => rx.recv_timeout(wait),
        };
        if matches!(first, Err(RecvTimeoutError::Disconnected))
            || !worker.handle_all(first.ok(), &rx)
        {
            return;
        }
        wait = worker.step();
    }
}

impl Worker {
    /// Handles `first` and the commands that wait after it, and returns whether the worker goes on.
    fn handle_all(&mut self, first: Option<Command>, rx: &Receiver<Command>) -> bool {
        let mut handled = 0;
        let mut waiting = first;
        while let Some(command) = waiting {
            waiting = rx.try_recv().ok();
            handled += 1;
            // Of seeks that come faster than the source moves, as while the progress bar is dragged, only the last counts.
            let outdated = matches!(command, Command::Seek { .. })
                && matches!(waiting, Some(Command::Seek { .. }));
            if !outdated && !self.handle(command) {
                return false;
            }
        }
        if handled > 0
            && let Ok(mut snap) = self.snapshot.lock()
        {
            snap.handled += handled;
        }
        true
    }

    fn handle(&mut self, command: Command) -> bool {
        match command {
            Command::Load { seq, source } => self.load(seq, &source),
            Command::Play => self.set_paused(false),
            Command::Pause => self.set_paused(true),
            Command::Seek { target, fast } => self.seek(target, fast),
            Command::SetVolume(vol) => self.audio.set_volume(vol as f32),
            Command::SetMuted(muted) => self.audio.set_muted(muted),
            Command::SetSpeed(rate) => self.set_speed(rate),
            Command::SelectAudio(index) => self.select_audio(index),
            Command::SetSubtitleDelay(delay) => self.set_subtitle_delay(delay),
            Command::Draw => {}
            Command::Stop => self.stop(),
            Command::Shutdown => return false,
        }
        true
    }

    fn warn(&self, seq: u64, warning: Warning) {
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.warnings.push((seq, warning));
        }
    }
}
