//! Native FFmpeg playback engine for the desktop target: decodes local files and web
//! streams, plays audio through `cpal`, decodes video and embedded subtitles, and drives
//! [`crate::viz::Visualizer`] layers directly from played PCM samples.

mod audio;
mod decode;
mod media;
pub mod meta;
mod payload;
mod preview;
mod problems;
mod snapshot;
mod sub_ahead;
pub mod subtitles;
mod tempo;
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
pub use problems::{Failure, NETWORK_TIMEOUT_S, Warning};
pub use snapshot::Snapshot;
pub use subtitles::EmbeddedTrack;
pub use visuals::{
    FRAME_KIND_IDLE, FRAME_KIND_VIDEO, FRAME_KIND_VIDEO_YUV, FRAME_KIND_VISUALS, FrameQuery,
    LAYER_MODE_BARS_OPAQUE, LAYER_MODE_BARS_OVERLAY, LAYER_MODE_RECTS,
};

/// Initializes FFmpeg once per process.
///
/// The libraries stay silent: what goes wrong reaches the player as an error it shows, and
/// warnings such as one about skipped samples in a damaged stream mean nothing to the people
/// watching. `FFPLAYX_FFMPEG_LOG` set to a level such as `warning` or `debug` brings them back
/// on the terminal.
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

/// Returns the FFmpeg log level that `FFPLAYX_FFMPEG_LOG` names; unset or unknown is quiet.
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

/// Handle to the background FFmpeg playback engine and its visual renderer.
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
    last_gen_us: AtomicU64,
    worker: Option<JoinHandle<()>>,
}

impl Engine {
    /// Starts the playback worker thread and opens the default audio output device.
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

    /// Sends `command` to the decoding thread; once it has stopped, the player would only
    /// find the engine silent, so it is said on the terminal.
    fn send(&self, command: Command) {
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

    pub fn seek(&self, seconds: f64) {
        self.send(Command::Seek(seconds));
    }

    pub fn set_volume(&self, volume: f64) {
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

    /// Shows embedded subtitles `delay` seconds later, or earlier when negative; loading a
    /// source sets it back to zero.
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

    /// Decodes a thumbnail BMP frame near `seconds` for the active track's video stream.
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

    /// Returns a clone of the latest playback snapshot.
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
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

    /// Returns whether playback is currently running (loaded, not paused, and not ended).
    pub fn is_playing(&self) -> bool {
        self.snapshot
            .lock()
            .is_ok_and(|s| s.ready && !s.paused && !s.ended)
    }

    /// Builds the next binary frame payload for the webview canvases, or `None` if unchanged.
    pub fn next_frame(&self, query: FrameQuery) -> Option<Vec<u8>> {
        let start = Instant::now();
        let playing = self.is_playing();
        let payload = self.visuals.next_payload(query, playing, &self.tap);
        if payload.is_some() {
            self.last_gen_us
                .store(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        payload
    }

    /// Returns what the visuals draw and how long the latest drawing took.
    pub fn draw_stats(&self) -> crate::viz::DrawStats {
        let sample_rate = self.tap.sample_rate();
        crate::viz::DrawStats {
            sample_rate,
            layers: self.visuals.layer_stats(sample_rate),
            draw_ms: self.last_gen_us.load(Ordering::Relaxed) as f64 / 1000.0,
        }
    }

    /// Returns the sample rate of the sound output.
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
mod tests {
    use super::*;
    use crate::viz::Rdft;
    use std::time::{Duration, Instant};

    /// Writes a 1-second 44.1 kHz stereo WAV with a 1 kHz tone on the left channel.
    fn write_test_wav(path: &std::path::Path) {
        let rate = 44_100u32;
        let frames = rate as usize;
        let mut pcm = Vec::with_capacity(frames * 4);
        for i in 0..frames {
            let phase = 2.0 * std::f32::consts::PI * 1000.0 * (i as f32) / (rate as f32);
            let l = (phase.sin() * 20_000.0) as i16;
            let r = 0i16;
            pcm.extend_from_slice(&l.to_le_bytes());
            pcm.extend_from_slice(&r.to_le_bytes());
        }
        let mut body = b"WAVE".to_vec();
        body.extend(b"fmt ");
        body.extend(16u32.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(2u16.to_le_bytes());
        body.extend(rate.to_le_bytes());
        body.extend((rate * 4).to_le_bytes());
        body.extend(4u16.to_le_bytes());
        body.extend(16u16.to_le_bytes());
        body.extend(b"data");
        body.extend((pcm.len() as u32).to_le_bytes());
        body.extend(pcm);
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn decodes_audio_renders_spectrogram_and_probes_metadata() {
        let path =
            std::env::temp_dir().join(format!("ffplayx-engine-test-{}.wav", std::process::id()));
        write_test_wav(&path);

        let probed = meta::probe(&path).expect("probe wav");
        assert_eq!(probed.sample_rate, Some(44_100));
        assert_eq!(probed.channels, Some(2));
        assert!(probed.duration.is_some_and(|d| (d - 1.0).abs() < 0.05));

        let engine = Engine::start().expect("start engine");
        engine.set_muted(true);
        engine.set_layer("spectrogram", 0, Box::new(Rdft::new()));
        let seq = engine.load(path.to_string_lossy().into_owned());

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut ready = false;
        while Instant::now() < deadline {
            let snap = engine.snapshot();
            if snap.track_seq == seq && snap.ready {
                ready = true;
                assert!(!snap.has_picture);
                assert!((snap.duration - 1.0).abs() < 0.05);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready, "engine did not become ready in time");

        engine.set_speed(1.5);
        std::thread::sleep(Duration::from_millis(80));
        let payload = engine.next_frame(FrameQuery {
            width: 120,
            height: 64,
            screen_height: 720,
            show_video: false,
            prefer_yuv: true,
            last_video_seq: 0,
        });
        assert!(
            payload
                .as_ref()
                .is_some_and(|p| p.first() == Some(&FRAME_KIND_VISUALS)),
            "expected visual frame payload"
        );

        engine.seek(0.2);
        engine.pause();
        engine.stop();
        drop(engine);
        std::fs::remove_file(&path).or_note("remove the test file");
    }
}
