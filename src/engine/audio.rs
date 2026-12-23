//! Native stereo `f32` audio output through `cpal`, with an exact playback clock and a sample tap that records audio as it reaches the output device.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, SampleFormat, Stream, StreamConfig, SupportedBufferSize};

use crate::noted::OrNote;

mod tap;
pub(crate) use tap::SampleTap;

/// Default sample rate when no audio device is available (for example, in headless tests).
const FALLBACK_RATE: u32 = 44_100;

/// Target low-latency audio callback period in frames (~10.7 ms at 48 kHz) so the visualizer tap stays tightly synchronized with the speakers instead of bursting 100-300 ms ahead.
const TARGET_BUFFER_FRAMES: u32 = 512;

/// Capacity of the playback ring buffer in stereo frames (about 0.6 s at 48 kHz).
const PLAY_RING_FRAMES: usize = 32_768;

/// How long to wait between two tries to open the output again after its device went away.
const RETRY: Duration = Duration::from_secs(2);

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

    fn free(&self) -> usize {
        self.frames.capacity() - self.frames.len()
    }

    fn push_interleaved(&mut self, samples: &[f32]) -> usize {
        let pairs = samples.as_chunks::<2>().0;
        let count = self.free().min(pairs.len());
        self.frames.extend(pairs.iter().take(count).copied());
        count * 2
    }

    fn push_silence(&mut self, frames: usize) -> usize {
        let count = self.free().min(frames);
        self.frames.extend(std::iter::repeat_n([0.0; 2], count));
        count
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
    /// The device went away, or changed so that its stream must open again.
    lost: AtomicBool,
    volume_bits: AtomicU32,
}

impl Shared {
    fn new(sample_rate: u32) -> Self {
        Self {
            queue: Mutex::new(Queue::new(PLAY_RING_FRAMES)),
            tap: Arc::new(SampleTap::new(sample_rate)),
            paused: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
        }
    }

    /// The queue, held only to copy samples. The device waits for it those few microseconds, rather than play a whole block of silence.
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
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
        let mut queue = self.queue();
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

/// What the output plays at one speed: from the frame `from` of the tap on, the source from `time`.
#[derive(Clone, Copy)]
struct Stretch {
    from: u64,
    time: f64,
    speed: f64,
}

/// Native audio output stream, or a silent fallback when no audio device exists.
pub(crate) struct AudioOut {
    shared: Arc<Shared>,
    stream: Option<Stream>,
    warning: Option<String>,
    /// The frame of the tap where the queue ends.
    end: u64,
    /// What the clock counts by, oldest first. A change of speed adds one that begins where the sound of that speed does.
    stretches: VecDeque<Stretch>,
    /// When a device was last asked for.
    tried: Instant,
}

impl AudioOut {
    pub(crate) fn open() -> Self {
        let shared = Arc::new(Shared::new(FALLBACK_RATE));
        let (stream, warning) = match open_cpal(&shared, None) {
            Ok(stream) => (Some(stream), None),
            Err(err) => (None, Some(err)),
        };
        Self {
            shared,
            stream,
            warning,
            end: 0,
            stretches: VecDeque::new(),
            tried: Instant::now(),
        }
    }

    pub(crate) fn has_device(&self) -> bool {
        self.stream.is_some()
    }

    /// Whether the device went away, and it is time to look for one again.
    pub(crate) fn wants_device(&self) -> bool {
        self.shared.lost.load(Ordering::Relaxed) && self.tried.elapsed() >= RETRY
    }

    /// Opens the output again, on the default device of now; without one, playback goes on in silence. The queue plays on, unless the device takes another rate only: then it is dropped, and its rate is returned.
    pub(crate) fn reopen(&mut self) -> Option<u32> {
        self.tried = Instant::now();
        // Dropping the stream joins its thread, so that no callback runs while the rate changes.
        self.stream = None;
        let rate = self.sample_rate();
        let lost = self.shared.lost.swap(false, Ordering::Relaxed);
        let opened = open_cpal(&self.shared, Some(rate));
        let changed = self.sample_rate() != rate;
        if changed {
            self.clear();
        }
        let playing = opened.and_then(|stream| {
            if !self.is_paused() {
                stream.play().map_err(|err| refused(&err))?;
            }
            Ok(stream)
        });
        match playing {
            Ok(stream) => {
                self.stream = Some(stream);
                self.warning = None;
            }
            Err(err) => {
                self.shared.lost.store(lost, Ordering::Relaxed);
                self.warning = Some(err);
            }
        }
        changed.then_some(rate)
    }

    /// Why there is no sound device, if so.
    pub(crate) fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub(crate) fn sample_rate(&self) -> u32 {
        self.shared.tap.rate()
    }

    pub(crate) fn tap(&self) -> Arc<SampleTap> {
        self.shared.tap.clone()
    }

    pub(crate) fn queued_frames(&self) -> usize {
        self.end.saturating_sub(self.shared.tap.write_cursor()) as usize
    }

    /// How many frames the output lacks of the quarter second that it keeps queued, which leaves room for another decoded block.
    pub(crate) fn missing_frames(&self) -> usize {
        (self.sample_rate() as usize / 4)
            .min(PLAY_RING_FRAMES - 2048)
            .saturating_sub(self.queued_frames())
    }

    /// Pushes interleaved stereo `f32` samples and returns how many float values were taken.
    pub(crate) fn push(&mut self, samples: &[f32]) -> usize {
        if samples.is_empty() {
            return 0;
        }
        let taken = self.shared.queue().push_interleaved(samples);
        self.end += taken as u64 / 2;
        taken
    }

    /// Queues silence, by which the clock goes on, and returns how many frames of it there was room for.
    pub(crate) fn push_silence(&mut self, frames: usize) -> usize {
        if frames == 0 {
            return 0;
        }
        let taken = self.shared.queue().push_silence(frames);
        self.end += taken as u64;
        taken
    }

    /// Drains `frames` stereo frames directly into the tap when running without a sound device.
    pub(crate) fn pump_silent(&self, frames: usize) {
        if !self.is_paused() {
            self.shared
                .play(&mut self.shared.queue(), frames, |_, _| {});
        }
    }

    fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    /// Pauses or plays the output, and returns whether the device did not refuse to play. One that did is lost.
    ///
    /// The paused flag alone silences the output, so a device that cannot pause, or that is not running yet or again, as after its buffer ran dry, keeps the sound off all the same; pausing it too only spares the callbacks.
    pub(crate) fn set_paused(&mut self, paused: bool) -> bool {
        let prev = self.shared.paused.swap(paused, Ordering::Relaxed);
        let Some(stream) = self.stream.as_ref().filter(|_| prev != paused) else {
            return true;
        };
        if paused {
            stream.pause().or_note("pause the audio device");
            return true;
        }
        let Err(err) = stream.play() else {
            return true;
        };
        self.warning = Some(refused(&err));
        self.stream = None;
        self.shared.lost.store(true, Ordering::Relaxed);
        false
    }

    pub(crate) fn set_volume(&self, volume: f32) {
        self.shared
            .volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    fn clear(&mut self) {
        // The device moves the cursor of the tap with the queue locked.
        let mut queue = self.shared.queue();
        queue.frames.clear();
        self.end = self.shared.tap.write_cursor();
    }

    /// Empties the queue, and sets the clock to `time` of the source, from which it counts at `speed`.
    pub(crate) fn restart(&mut self, time: f64, speed: f64) {
        self.clear();
        self.stretches.clear();
        self.stretches.push_back(Stretch {
            from: self.end,
            time,
            speed,
        });
    }

    /// Counts at `speed` once what is queued and `pending` frames more, which still play at the old speed, are over.
    pub(crate) fn change_speed(&mut self, pending: usize, speed: f64) {
        let from = self.end + pending as u64;
        let time = self.time_at(from);
        while self.stretches.back().is_some_and(|s| s.from >= from) {
            self.stretches.pop_back();
        }
        self.stretches.push_back(Stretch { from, time, speed });
        let played = self.shared.tap.write_cursor();
        while self.stretches.get(1).is_some_and(|s| s.from <= played) {
            self.stretches.pop_front();
        }
    }

    fn time_at(&self, frame: u64) -> f64 {
        let stretch = self.stretches.iter().rev().find(|s| s.from <= frame);
        stretch.or(self.stretches.front()).map_or(0.0, |s| {
            let seconds = frame.saturating_sub(s.from) as f64 / f64::from(self.sample_rate());
            s.time + seconds * s.speed
        })
    }

    /// The time of the source that plays now, which moves on with time rather than by the blocks of the device. Paused, it stays at the end of the last block.
    pub(crate) fn clock(&self) -> f64 {
        self.time_at(if self.is_paused() {
            self.shared.tap.write_cursor()
        } else {
            self.shared.tap.end_at(Instant::now())
        })
    }

    /// The time of the source where the queue ends.
    pub(crate) fn queued_to(&self) -> f64 {
        self.time_at(self.end)
    }
}

fn refused(err: &cpal::Error) -> String {
    format!("play on the audio device: {err}")
}

/// Opens the default output device for what `shared` queues: at `rate` where it takes that, or else at its own.
fn open_cpal(shared: &Arc<Shared>, rate: Option<u32>) -> Result<Stream, String> {
    // `cpal::default_host` panics where the sound system cannot start, as ALSA without its configuration.
    let host = cpal::ALL_HOSTS
        .first()
        .ok_or_else(|| "no audio system".to_string())
        .and_then(|&id| {
            cpal::host_from_id(id).map_err(|err| format!("open the audio system: {err}"))
        })?;
    let device = host
        .default_output_device()
        .ok_or_else(|| "no audio output device".to_string())?;
    let default = device
        .default_output_config()
        .map_err(|err| format!("audio device config: {err}"))?;
    let channels = default.channels().max(1);
    let preferred_buffer = match *default.buffer_size() {
        SupportedBufferSize::Range { min, max } => {
            BufferSize::Fixed(TARGET_BUFFER_FRAMES.clamp(min, max))
        }
        SupportedBufferSize::Unknown => BufferSize::Fixed(TARGET_BUFFER_FRAMES),
    };
    let build = |sample_rate: u32, buffer_size: BufferSize| -> Result<Stream, String> {
        let config = StreamConfig {
            channels,
            sample_rate,
            buffer_size,
        };
        let errors = shared.clone();
        let err_fn = move |err: cpal::Error| {
            eprintln!("E audio: {err}");
            // After any other error, the device may never ask for sound again, and the clock would stop with it.
            if !matches!(
                err.kind(),
                ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied
            ) {
                errors.lost.store(true, Ordering::Relaxed);
            }
        };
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
    // Nothing to pause: `cpal` calls back only from the first `play`, which `set_paused(false)` makes, and the paused flag silences the output until then. ALSA refuses to pause a stream that has not started, with EBADFD.
    let open =
        |rate: u32| build(rate, preferred_buffer).or_else(|_| build(rate, BufferSize::Default));
    if let Some(rate) = rate
        && let Ok(stream) = open(rate)
    {
        return Ok(stream);
    }
    let own = default.sample_rate();
    let stream = open(own)?;
    shared.tap.set_rate(own);
    Ok(stream)
}

#[cfg(test)]
mod tests;
