//! Native FFmpeg playback engine for the desktop target: decodes local files and web streams, plays audio through `cpal`, decodes video and embedded subtitles, and drives [`crate::viz::Visualizer`] layers directly from played PCM samples.

mod audio;
mod decode;
mod line;
mod media;
pub mod meta;
mod payload;
mod preview;
mod problems;
mod scale;
mod shape;
mod snapshot;
mod sound;
mod sub_ahead;
pub mod subtitles;
mod tempo;
mod video;
mod visuals;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::noted::OrNote;
use crate::viz::Visualizer;

use audio::{AudioOut, SampleTap};
use decode::Command;
use preview::Previewer;
use problems::Wanted;
use visuals::VisualHost;

pub use media::{Chapter, Contents, SourceInfo};
pub use payload::{
    FRAME_KIND_IDLE, FRAME_KIND_VIDEO, FRAME_KIND_VIDEO_YUV, FRAME_KIND_VISUALS,
    LAYER_MODE_BARS_OPAQUE, LAYER_MODE_BARS_OVERLAY, LAYER_MODE_RECTS,
};
pub use problems::{Failure, NETWORK_TIMEOUT_S, Warning};
pub use snapshot::Snapshot;
pub use subtitles::EmbeddedTrack;
pub use visuals::FrameQuery;

/// Initializes FFmpeg once per process.
///
/// The libraries stay silent: what goes wrong reaches the player as an error it shows, and warnings such as one about skipped samples in a damaged stream mean nothing to the people watching. `FFPLAYX_FFMPEG_LOG` set to a level such as `warning` or `debug` brings them back on the terminal.
pub fn init() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        ffmpeg_next::init().map_err(|err| err.to_string())?;
        ffmpeg_next::util::log::set_level(log_level(
            std::env::var("FFPLAYX_FFMPEG_LOG").ok().as_deref(),
        ));
        Ok(())
    })
    .clone()
}

fn log_level(name: Option<&str>) -> ffmpeg_next::util::log::Level {
    use ffmpeg_next::util::log::Level;
    match name.map(str::to_ascii_lowercase).as_deref() {
        Some("panic") => Level::Panic,
        Some("fatal") => Level::Fatal,
        Some("error") => Level::Error,
        Some("warning") => Level::Warning,
        Some("info") => Level::Info,
        Some("verbose") => Level::Verbose,
        Some("debug") => Level::Debug,
        Some("trace") => Level::Trace,
        _ => Level::Quiet,
    }
}

pub struct Engine {
    tx: Sender<Command>,
    /// The load that the player wants, which an older one still opening checks.
    wanted: Wanted,
    tap: Arc<SampleTap>,
    visuals: Arc<VisualHost>,
    snapshot: Arc<Mutex<Snapshot>>,
    current_source: Mutex<Option<(u64, String)>>,
    previewer: Previewer,
    next_seq: AtomicU64,
    /// How many commands went to the decoding thread, which [`Snapshot::handled`] reaches once it has handled them.
    sent: AtomicU64,
    last_gen_us: AtomicU64,
    worker: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start() -> Result<Self, String> {
        init()?;
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let visuals = Arc::new(VisualHost::new());
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let wanted = Wanted::default();
        let (vis_bg, snap_bg, wanted_bg) = (visuals.clone(), snapshot.clone(), wanted.clone());
        let worker = thread::Builder::new()
            .name("ffplayx-decode".into())
            .spawn(move || {
                let audio = AudioOut::open();
                let tap = audio.tap();
                ready_tx.send(tap).or_note("hand over the sample tap");
                decode::run_worker(rx, audio, vis_bg, snap_bg, wanted_bg);
            })
            .map_err(|err| format!("spawn decode thread: {err}"))?;
        let tap = ready_rx
            .recv()
            .map_err(|_| "decode thread exited before starting".to_string())?;
        Ok(Self {
            tx,
            wanted,
            tap,
            visuals,
            snapshot,
            current_source: Mutex::new(None),
            previewer: Previewer::new(),
            next_seq: AtomicU64::new(1),
            sent: AtomicU64::new(0),
            last_gen_us: AtomicU64::new(0),
            worker: Some(worker),
        })
    }

    /// Loads `source` (a filesystem path or `http(s)` URL) and returns its sequence id.
    pub fn load(&self, source: String) -> u64 {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut cur) = self.current_source.lock() {
            *cur = Some((seq, source.clone()));
        }
        self.previewer.clear();
        // Set before the command, which waits while an older source still opens.
        self.wanted.set(seq);
        self.send(Command::Load { seq, source });
        seq
    }

    /// Sends `command` to the decoding thread; once it has stopped, the player would only find the engine silent, so it is said on the terminal.
    fn send(&self, command: Command) {
        self.sent.fetch_add(1, Ordering::Relaxed);
        if self.tx.send(command).is_err() {
            eprintln!("E engine: the decoding thread has stopped");
        }
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    /// Moves playback to `seconds` exactly, as a click on the progress bar or a chapter does.
    pub fn seek(&self, seconds: f64) {
        self.send(Command::Seek {
            target: seconds,
            fast: false,
        });
    }

    /// Moves playback near `seconds`, to a key frame on its side of where playback is, as the arrow keys do: a picture far from its key frame shows without decoding the frames before it.
    pub fn seek_fast(&self, seconds: f64) {
        self.send(Command::Seek {
            target: seconds,
            fast: true,
        });
    }

    pub fn set_volume(&self, volume: f64) {
        self.visuals.set_volume(volume as f32);
        self.send(Command::SetVolume(volume));
    }

    pub fn set_muted(&self, muted: bool) {
        self.send(Command::SetMuted(muted));
    }

    pub fn set_speed(&self, rate: f64) {
        self.send(Command::SetSpeed(rate));
    }

    /// Plays the audio stream `index` of the source instead, from where it plays now.
    pub fn select_audio(&self, index: usize) {
        self.send(Command::SelectAudio(index));
    }

    /// Shows embedded subtitles `delay` seconds later, or earlier when negative; loading a source sets it back to zero.
    pub fn set_subtitle_delay(&self, delay: f64) {
        self.send(Command::SetSubtitleDelay(delay));
    }

    pub fn stop(&self) {
        if let Ok(mut cur) = self.current_source.lock() {
            *cur = None;
        }
        self.previewer.clear();
        self.wanted.set(0);
        self.send(Command::Stop);
    }

    pub fn preview_bmp(&self, seq: u64, seconds: f64) -> Option<Vec<u8>> {
        let source = {
            let guard = self.current_source.lock().ok()?;
            let (cur_seq, src) = guard.as_ref()?;
            if *cur_seq != seq {
                return None;
            }
            src.clone()
        };
        self.previewer.render_bmp(&source, seconds)
    }

    /// Takes what the loads lack, or why they stopped, each with its sequence id, oldest first.
    pub fn take_warnings(&self) -> Vec<(u64, Warning)> {
        self.snapshot
            .lock()
            .map(|mut s| std::mem::take(&mut s.warnings))
            .unwrap_or_default()
    }

    /// Reads just the fields needed for a poll. The snapshot is locked for the call, so do not update the UI or call back into the engine from the reader.
    pub fn read_snapshot<T>(&self, read: impl FnOnce(&Snapshot) -> T) -> T {
        match self.snapshot.lock() {
            Ok(snapshot) => read(&snapshot),
            Err(_) => read(&Snapshot::default()),
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.read_snapshot(Clone::clone)
    }

    /// Returns whether `snap` came after the decoding thread handled each command sent so far; until then, what it says of pausing may be older than the last play or pause.
    pub fn caught_up(&self, snap: &Snapshot) -> bool {
        snap.handled >= self.sent.load(Ordering::Relaxed)
    }

    pub fn set_layer(&self, key: &str, order: usize, visualizer: Box<dyn Visualizer + Send>) {
        self.visuals.set_layer(key, order, visualizer);
    }

    pub fn remove_layer(&self, key: &str) {
        self.visuals.remove_layer(key);
    }

    pub fn has_layer(&self, key: &str) -> bool {
        self.visuals.has_layer(key)
    }

    pub fn restart_layers(&self) {
        self.visuals.restart_layers();
    }

    /// Draws the spectrum of every layer for `rate`; `None` uses the rate of the audio.
    pub fn set_reference_rate(&self, rate: Option<f32>) {
        self.visuals.set_reference_rate(rate);
    }

    pub fn screen_height(&self) -> Option<u32> {
        self.visuals.screen_height()
    }

    pub fn set_screen_height(&self, height: u32) {
        self.visuals.set_screen_height(height);
    }

    pub fn is_playing(&self) -> bool {
        self.read_snapshot(Snapshot::playing)
    }

    /// Whether the window is in view, as far as its page asks for frames.
    pub fn is_seen(&self) -> bool {
        self.visuals.is_seen()
    }

    /// Builds the next binary frame payload and gives the delay before asking again.
    /// `None` means no change yet. Only `FRAME_KIND_IDLE` stops the page's loop.
    pub fn next_frame(&self, query: FrameQuery) -> (Option<Vec<u8>>, u32) {
        let start = Instant::now();
        let (playing, caught_up, duration) =
            self.read_snapshot(|s| (s.playing(), self.caught_up(s), s.duration));
        if !self.visuals.request_draw(&query, duration) {
            return (Some(vec![FRAME_KIND_IDLE]), 0);
        }
        // Asked before the picture is looked for, as one that comes in between is found by the next request only.
        let drawing = self.visuals.is_drawing_video();
        let (payload, wait_ms) = self.visuals.next_payload(query, playing, &self.tap);
        if payload.is_some() {
            self.last_gen_us
                .store(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        } else if self.visuals.needs_video(&query, playing) {
            self.send(Command::Draw);
            return (None, 0);
        } else if !playing && caught_up && !drawing {
            // The page may wake before the worker handles play, load, or seek. Parking on the old snapshot would lose that wake.
            return (Some(vec![FRAME_KIND_IDLE]), 0);
        }
        (payload, wait_ms)
    }

    /// Milliseconds from the last request for visuals until their next draw is due; a request before then finds nothing to draw.
    pub fn visuals_due_ms(&self) -> Option<f64> {
        self.visuals.due_ms()
    }

    pub fn draw_stats(&self) -> crate::viz::DrawStats {
        let sample_rate = self.tap.sample_rate();
        crate::viz::DrawStats {
            sample_rate,
            layers: self.visuals.layer_stats(sample_rate),
            column: self.visuals.column(),
            draw_ms: self.last_gen_us.load(Ordering::Relaxed) as f64 / 1000.0,
        }
    }

    pub fn output_rate(&self) -> f32 {
        self.tap.sample_rate()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // A source still opening stops, rather than holding up the join.
        self.wanted.set(0);
        self.send(Command::Shutdown);
        if let Some(handle) = self.worker.take() {
            handle
                .join()
                .or_note("join the decoding thread, which panicked");
        }
    }
}

#[cfg(test)]
pub(crate) mod test_media;
#[cfg(test)]
mod tests;
