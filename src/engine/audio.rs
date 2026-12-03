//! Native stereo `f32` audio output through `cpal`, with an exact playback clock and a
//! sample tap that records audio as it reaches the output device.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, Stream, StreamConfig, SupportedBufferSize};

use crate::noted::OrNote;

/// Default sample rate when no audio device is available (for example, in headless tests).
const FALLBACK_RATE: u32 = 44_100;

/// Target low-latency audio callback period in frames (~10.7 ms at 48 kHz) so the visualizer tap
/// stays tightly synchronized with the speakers instead of bursting 100-300 ms ahead.
const TARGET_BUFFER_FRAMES: u32 = 512;

/// Capacity of the playback ring buffer in stereo frames (about 0.6 s at 48 kHz).
const PLAY_RING_FRAMES: usize = 32_768;

/// Capacity of the visualizer tap ring buffer in stereo frames (covers the widest FFT window).
const TAP_FRAMES: usize = 32_768;

/// Lock-free stereo ring buffer that records the newest samples sent to the speakers.
pub(crate) struct SampleTap {
    left: Vec<AtomicU32>,
    right: Vec<AtomicU32>,
    write_pos: AtomicU64,
    cleared_at: AtomicU64,
    sample_rate: AtomicU32,
}

impl SampleTap {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            left: (0..TAP_FRAMES).map(|_| AtomicU32::new(0)).collect(),
            right: (0..TAP_FRAMES).map(|_| AtomicU32::new(0)).collect(),
            write_pos: AtomicU64::new(0),
            cleared_at: AtomicU64::new(0),
            sample_rate: AtomicU32::new(sample_rate),
        }
    }

    pub(crate) fn sample_rate(&self) -> f32 {
        self.sample_rate.load(Ordering::Relaxed) as f32
    }

    #[inline]
    fn write_cursor(&self) -> u64 {
        self.write_pos.load(Ordering::Relaxed)
    }

    #[inline]
    fn store_at(&self, pos: u64, l: f32, r: f32) {
        let slot = (pos as usize) & (TAP_FRAMES - 1);
        if let (Some(left), Some(right)) = (self.left.get(slot), self.right.get(slot)) {
            left.store(l.to_bits(), Ordering::Relaxed);
            right.store(r.to_bits(), Ordering::Relaxed);
        }
    }

    #[inline]
    fn commit(&self, next_pos: u64) {
        self.write_pos.store(next_pos, Ordering::Release);
    }

    /// Appends one stereo frame played by the output device.
    #[cfg(test)]
    fn push_frame(&self, l: f32, r: f32) {
        let pos = self.write_cursor();
        self.store_at(pos, l, r);
        self.commit(pos + 1);
    }

    /// Clears the tap history (for example, when loading a new track or stopping).
    pub(crate) fn clear(&self) {
        let pos = self.write_pos.load(Ordering::Acquire);
        self.cleared_at.store(pos, Ordering::Release);
    }

    /// Fills `left` and `right` with up to `len` of the newest samples, oldest first.
    pub(crate) fn read(&self, len: usize, left: &mut Vec<f32>, right: &mut Vec<f32>) {
        left.clear();
        right.clear();
        let end = self.write_pos.load(Ordering::Acquire);
        let base = self.cleared_at.load(Ordering::Acquire);
        let avail = end.saturating_sub(base).min(TAP_FRAMES as u64) as usize;
        let take = len.min(avail);
        if take == 0 {
            left.resize(len, 0.0);
            right.resize(len, 0.0);
            return;
        }
        // Pad with leading zeros when fewer than `len` samples have been played so far.
        if take < len {
            left.resize(len - take, 0.0);
            right.resize(len - take, 0.0);
        }
        let start = end - take as u64;
        for i in 0..take {
            let slot = ((start + i as u64) as usize) & (TAP_FRAMES - 1);
            let load = |side: &[AtomicU32]| {
                side.get(slot)
                    .map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed)))
            };
            left.push(load(&self.left));
            right.push(load(&self.right));
        }
    }
}

/// FIFO queue of interleaved stereo `f32` frames between the decoder and the audio callback.
struct Queue {
    buf: Vec<f32>,
    read: usize,
    write: usize,
    len: usize,
}

impl Queue {
    fn new(frames: usize) -> Self {
        Self {
            buf: vec![0.0; frames * 2],
            read: 0,
            write: 0,
            len: 0,
        }
    }

    fn capacity_frames(&self) -> usize {
        self.buf.len() / 2
    }

    fn queued_frames(&self) -> usize {
        self.len / 2
    }

    fn push_interleaved(&mut self, samples: &[f32]) -> usize {
        let cap = self.buf.len();
        let free = cap - self.len;
        let count = samples.len().min(free) & !1;
        for &s in samples.iter().take(count) {
            if let Some(slot) = self.buf.get_mut(self.write) {
                *slot = s;
            }
            self.write = (self.write + 1) % cap;
        }
        self.len += count;
        count
    }

    fn pop_frame(&mut self) -> Option<(f32, f32)> {
        if self.len < 2 {
            return None;
        }
        let cap = self.buf.len();
        let l = self.buf.get(self.read).copied().unwrap_or(0.0);
        self.read = (self.read + 1) % cap;
        let r = self.buf.get(self.read).copied().unwrap_or(0.0);
        self.read = (self.read + 1) % cap;
        self.len -= 2;
        Some((l, r))
    }

    fn clear(&mut self) {
        self.read = 0;
        self.write = 0;
        self.len = 0;
    }
}

/// Shared state between the decoder thread and the `cpal` audio callback.
struct Shared {
    queue: Mutex<Queue>,
    tap: Arc<SampleTap>,
    paused: AtomicBool,
    muted: AtomicBool,
    volume_bits: AtomicU32,
    speed_bits: AtomicU64,
    clock_base_bits: AtomicU64,
    played_frames: AtomicU64,
    sample_rate: u32,
}

impl Shared {
    fn fill_output(&self, out: &mut [f32], channels: usize) {
        if self.paused.load(Ordering::Relaxed) {
            out.fill(0.0);
            return;
        }
        let muted = self.muted.load(Ordering::Relaxed);
        let gain = if muted {
            0.0
        } else {
            f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
        };
        let Ok(mut queue) = self.queue.try_lock() else {
            out.fill(0.0);
            return;
        };
        let mut tap_pos = self.tap.write_cursor();
        let mut played = 0u64;
        for frame in out.chunks_exact_mut(channels) {
            if let Some((l, r)) = queue.pop_frame() {
                // Feed the pre-volume signal to the visualizer tap, matching Web Audio.
                self.tap.store_at(tap_pos, l, r);
                tap_pos += 1;
                match frame {
                    [mono] => *mono = (l + r) * 0.5 * gain,
                    [left, right, extra @ ..] => {
                        *left = l * gain;
                        *right = r * gain;
                        extra.fill(0.0);
                    }
                    [] => {}
                }
                played += 1;
            } else {
                frame.fill(0.0);
            }
        }
        if played > 0 {
            self.tap.commit(tap_pos);
            self.played_frames.fetch_add(played, Ordering::Relaxed);
        }
    }
}

/// Native audio output stream, or a silent fallback when no audio device exists.
pub(crate) struct AudioOut {
    shared: Arc<Shared>,
    stream: Option<Stream>,
    warning: Option<String>,
}

impl AudioOut {
    /// Opens the default output device, or falls back to silent timing when none exists.
    pub(crate) fn open() -> Self {
        match open_cpal() {
            Ok((shared, stream)) => Self {
                shared,
                stream: Some(stream),
                warning: None,
            },
            Err(err) => {
                let tap = Arc::new(SampleTap::new(FALLBACK_RATE));
                let shared = Arc::new(Shared {
                    queue: Mutex::new(Queue::new(PLAY_RING_FRAMES)),
                    tap,
                    paused: AtomicBool::new(true),
                    muted: AtomicBool::new(false),
                    volume_bits: AtomicU32::new(1.0_f32.to_bits()),
                    speed_bits: AtomicU64::new(1.0_f64.to_bits()),
                    clock_base_bits: AtomicU64::new(0.0_f64.to_bits()),
                    played_frames: AtomicU64::new(0),
                    sample_rate: FALLBACK_RATE,
                });
                Self {
                    shared,
                    stream: None,
                    warning: Some(err),
                }
            }
        }
    }

    pub(crate) fn has_device(&self) -> bool {
        self.stream.is_some()
    }

    pub(crate) fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub(crate) fn sample_rate(&self) -> u32 {
        self.shared.sample_rate
    }

    pub(crate) fn tap(&self) -> Arc<SampleTap> {
        self.shared.tap.clone()
    }

    pub(crate) fn queued_frames(&self) -> usize {
        self.shared.queue.lock().map_or(0, |q| q.queued_frames())
    }

    pub(crate) fn capacity_frames(&self) -> usize {
        self.shared
            .queue
            .lock()
            .map_or(PLAY_RING_FRAMES, |q| q.capacity_frames())
    }

    /// Pushes interleaved stereo `f32` samples and returns how many float values were taken.
    pub(crate) fn push(&self, samples: &[f32]) -> usize {
        self.shared
            .queue
            .lock()
            .map_or(0, |mut q| q.push_interleaved(samples))
    }

    /// Drains `frames` stereo frames directly into the tap when running without a sound device.
    pub(crate) fn pump_silent(&self, frames: usize) {
        if self.shared.paused.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut q) = self.shared.queue.lock() else {
            return;
        };
        let mut tap_pos = self.shared.tap.write_cursor();
        let mut played = 0u64;
        for _ in 0..frames {
            if let Some((l, r)) = q.pop_frame() {
                self.shared.tap.store_at(tap_pos, l, r);
                tap_pos += 1;
                played += 1;
            } else {
                break;
            }
        }
        if played > 0 {
            self.shared.tap.commit(tap_pos);
            self.shared
                .played_frames
                .fetch_add(played, Ordering::Relaxed);
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut q) = self.shared.queue.lock() {
            q.clear();
        }
    }

    /// Pauses or plays the output, and says why the device refused to play.
    ///
    /// The paused flag alone silences the output, so a device that cannot pause, or that
    /// is not running yet or again, as after its buffer ran dry, keeps the sound off all
    /// the same; pausing it too only spares the callbacks.
    pub(crate) fn set_paused(&self, paused: bool) -> Result<(), String> {
        let prev = self.shared.paused.swap(paused, Ordering::Relaxed);
        if prev != paused
            && let Some(stream) = &self.stream
        {
            if paused {
                stream.pause().or_note("pause the audio device");
            } else {
                stream.play().map_err(|err| err.to_string())?;
            }
        }
        Ok(())
    }

    pub(crate) fn set_volume(&self, volume: f32) {
        self.shared
            .volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    /// Resets the audio clock anchor to `media_sec` at `speed`.
    pub(crate) fn set_clock(&self, media_sec: f64, speed: f64) {
        self.shared
            .clock_base_bits
            .store(media_sec.to_bits(), Ordering::Relaxed);
        self.shared
            .speed_bits
            .store(speed.to_bits(), Ordering::Relaxed);
        self.shared.played_frames.store(0, Ordering::Relaxed);
    }

    /// Returns the media position in seconds corresponding to the audio played so far.
    pub(crate) fn clock_seconds(&self) -> f64 {
        let base = f64::from_bits(self.shared.clock_base_bits.load(Ordering::Relaxed));
        let speed = f64::from_bits(self.shared.speed_bits.load(Ordering::Relaxed));
        let played = self.shared.played_frames.load(Ordering::Relaxed);
        base + (played as f64 / f64::from(self.shared.sample_rate)) * speed
    }
}

fn open_cpal() -> Result<(Arc<Shared>, Stream), String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no audio output device".to_string())?;
    let default = device
        .default_output_config()
        .map_err(|err| format!("audio device config: {err}"))?;
    let sample_rate = default.sample_rate();
    let channels = default.channels().max(1);
    let preferred_buffer = match *default.buffer_size() {
        SupportedBufferSize::Range { min, max } => {
            BufferSize::Fixed(TARGET_BUFFER_FRAMES.clamp(min, max))
        }
        SupportedBufferSize::Unknown => BufferSize::Fixed(TARGET_BUFFER_FRAMES),
    };
    let tap = Arc::new(SampleTap::new(sample_rate));
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue::new(PLAY_RING_FRAMES)),
        tap,
        paused: AtomicBool::new(true),
        muted: AtomicBool::new(false),
        volume_bits: AtomicU32::new(1.0_f32.to_bits()),
        speed_bits: AtomicU64::new(1.0_f64.to_bits()),
        clock_base_bits: AtomicU64::new(0.0_f64.to_bits()),
        played_frames: AtomicU64::new(0),
        sample_rate,
    });
    let build = |buffer_size: BufferSize| -> Result<Stream, String> {
        let config = StreamConfig {
            channels,
            sample_rate,
            buffer_size,
        };
        let err_fn = |err| eprintln!("E audio: {err}");
        let ch = usize::from(channels);
        match default.sample_format() {
            SampleFormat::F32 => {
                let s = shared.clone();
                device.build_output_stream(
                    config,
                    move |data: &mut [f32], _| s.fill_output(data, ch),
                    err_fn,
                    None,
                )
            }
            SampleFormat::I16 => {
                let s = shared.clone();
                let mut scratch = Vec::new();
                device.build_output_stream(
                    config,
                    move |data: &mut [i16], _| {
                        scratch.resize(data.len(), 0.0);
                        s.fill_output(&mut scratch, ch);
                        for (dst, &src) in data.iter_mut().zip(&scratch) {
                            *dst = (src.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
                        }
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::U16 => {
                let s = shared.clone();
                let mut scratch = Vec::new();
                device.build_output_stream(
                    config,
                    move |data: &mut [u16], _| {
                        scratch.resize(data.len(), 0.0);
                        s.fill_output(&mut scratch, ch);
                        for (dst, &src) in data.iter_mut().zip(&scratch) {
                            *dst =
                                ((src.clamp(-1.0, 1.0) * 0.5 + 0.5) * f32::from(u16::MAX)) as u16;
                        }
                    },
                    err_fn,
                    None,
                )
            }
            other => return Err(format!("unsupported audio sample format {other:?}")),
        }
        .map_err(|err| format!("open audio stream: {err}"))
    };
    let stream = build(preferred_buffer).or_else(|_| build(BufferSize::Default))?;
    // Nothing to pause: `cpal` calls back only from the first `play`, which
    // `set_paused(false)` makes, and the paused flag silences the output until then. ALSA
    // refuses to pause a stream that has not started, with EBADFD.
    Ok((shared, stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_tap_returns_newest_samples_oldest_first() {
        let tap = SampleTap::new(44_100);
        for i in 1..=6 {
            tap.push_frame(i as f32, -(i as f32));
        }
        let (mut l, mut r) = (Vec::new(), Vec::new());
        tap.read(4, &mut l, &mut r);
        assert_eq!(l, [3.0, 4.0, 5.0, 6.0]);
        assert_eq!(r, [-3.0, -4.0, -5.0, -6.0]);

        tap.read(8, &mut l, &mut r);
        assert_eq!(l, [0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }
}
