//! Native stereo `f32` audio output through `cpal`, with an exact playback clock and a sample tap that records audio as it reaches the output device.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, Stream, StreamConfig, SupportedBufferSize};

use crate::noted::OrNote;

mod tap;
pub(crate) use tap::SampleTap;

/// Default sample rate when no audio device is available (for example, in headless tests).
const FALLBACK_RATE: u32 = 44_100;

/// Target low-latency audio callback period in frames (~10.7 ms at 48 kHz) so the visualizer tap stays tightly synchronized with the speakers instead of bursting 100-300 ms ahead.
const TARGET_BUFFER_FRAMES: u32 = 512;

/// Capacity of the playback ring buffer in stereo frames (about 0.6 s at 48 kHz).
const PLAY_RING_FRAMES: usize = 32_768;

/// Frames stay in stereo pairs even when a write wraps around the ring.
struct Queue {
    frames: VecDeque<[f32; 2]>,
}

impl Queue {
    fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(capacity),
        }
    }

    fn push_interleaved(&mut self, samples: &[f32]) -> usize {
        let free = self.frames.capacity() - self.frames.len();
        let pairs = samples.as_chunks::<2>().0;
        let count = free.min(pairs.len());
        self.frames.extend(pairs.iter().take(count).copied());
        count * 2
    }

    fn take(&mut self, count: usize) -> impl Iterator<Item = [f32; 2]> {
        self.frames.drain(..count.min(self.frames.len()))
    }
}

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
    fn new(sample_rate: u32) -> Self {
        Self {
            queue: Mutex::new(Queue::new(PLAY_RING_FRAMES)),
            tap: Arc::new(SampleTap::new(sample_rate)),
            paused: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            speed_bits: AtomicU64::new(1.0_f64.to_bits()),
            clock_base_bits: AtomicU64::new(0.0_f64.to_bits()),
            played_frames: AtomicU64::new(0),
            sample_rate,
        }
    }

    /// The sound device and silent playback advance the same clock and tap the same pre-volume samples.
    fn play(&self, queue: &mut Queue, frames: usize, mut emit: impl FnMut(f32, f32)) {
        let now = Instant::now();
        let start = self.tap.write_cursor();
        let mut pos = start;
        for [l, r] in queue.take(frames) {
            self.tap.store_at(pos, l, r);
            pos += 1;
            emit(l, r);
        }
        if pos > start {
            self.tap.commit_at(start, pos, now);
            self.played_frames.fetch_add(pos - start, Ordering::Relaxed);
        }
    }

    fn fill_output<T: Copy>(&self, out: &mut [T], channels: usize, convert: impl Fn(f32) -> T) {
        let silence = convert(0.0);
        if self.paused.load(Ordering::Relaxed) {
            out.fill(silence);
            return;
        }
        let gain = if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
        };
        let Ok(mut queue) = self.queue.try_lock() else {
            out.fill(silence);
            return;
        };
        let mut frames = out.chunks_exact_mut(channels);
        self.play(&mut queue, frames.len(), |l, r| match frames.next() {
            Some([mono]) => *mono = convert((l + r) * 0.5 * gain),
            Some([left, right, extra @ ..]) => {
                *left = convert(l * gain);
                *right = convert(r * gain);
                extra.fill(silence);
            }
            _ => {}
        });
        drop(queue);
        for frame in frames {
            frame.fill(silence);
        }
    }
}

fn signed(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

fn unsigned(sample: f32) -> u16 {
    ((sample.clamp(-1.0, 1.0) * 0.5 + 0.5) * f32::from(u16::MAX)) as u16
}

/// Native audio output stream, or a silent fallback when no audio device exists.
pub(crate) struct AudioOut {
    shared: Arc<Shared>,
    stream: Option<Stream>,
    warning: Option<String>,
}

impl AudioOut {
    pub(crate) fn open() -> Self {
        match open_cpal() {
            Ok((shared, stream)) => Self {
                shared,
                stream: Some(stream),
                warning: None,
            },
            Err(err) => Self {
                shared: Arc::new(Shared::new(FALLBACK_RATE)),
                stream: None,
                warning: Some(err),
            },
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
        self.shared.queue.lock().map_or(0, |q| q.frames.len())
    }

    /// Keep a quarter second queued, leaving room for another decoded block.
    pub(crate) fn target_frames(&self) -> usize {
        (self.sample_rate() as usize / 4).min(PLAY_RING_FRAMES - 2048)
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
        self.shared.play(&mut q, frames, |_, _| {});
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut q) = self.shared.queue.lock() {
            q.frames.clear();
        }
    }

    /// Pauses or plays the output, and says why the device refused to play.
    ///
    /// The paused flag alone silences the output, so a device that cannot pause, or that is not running yet or again, as after its buffer ran dry, keeps the sound off all the same; pausing it too only spares the callbacks.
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

    pub(crate) fn set_clock(&self, media_sec: f64, speed: f64) {
        self.shared
            .clock_base_bits
            .store(media_sec.to_bits(), Ordering::Relaxed);
        self.shared
            .speed_bits
            .store(speed.to_bits(), Ordering::Relaxed);
        self.shared.played_frames.store(0, Ordering::Relaxed);
    }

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
    let shared = Arc::new(Shared::new(sample_rate));
    let build = |buffer_size: BufferSize| -> Result<Stream, String> {
        let config = StreamConfig {
            channels,
            sample_rate,
            buffer_size,
        };
        let err_fn = |err| eprintln!("E audio: {err}");
        let ch = usize::from(channels);
        let s = shared.clone();
        match default.sample_format() {
            SampleFormat::F32 => device.build_output_stream(
                config,
                move |data: &mut [f32], _| s.fill_output(data, ch, std::convert::identity),
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_output_stream(
                config,
                move |data: &mut [i16], _| s.fill_output(data, ch, signed),
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_output_stream(
                config,
                move |data: &mut [u16], _| s.fill_output(data, ch, unsigned),
                err_fn,
                None,
            ),
            other => return Err(format!("unsupported audio sample format {other:?}")),
        }
        .map_err(|err| format!("open audio stream: {err}"))
    };
    let stream = build(preferred_buffer).or_else(|_| build(BufferSize::Default))?;
    // Nothing to pause: `cpal` calls back only from the first `play`, which `set_paused(false)` makes, and the paused flag silences the output until then. ALSA refuses to pause a stream that has not started, with EBADFD.
    Ok((shared, stream))
}

#[cfg(test)]
mod tests;
