//! The tap that the visualizers read: the samples that the output took, and when it took the last of them.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::time::Instant;

/// Capacity of the visualizer tap ring buffer in stereo frames (covers the widest FFT window).
const TAP_FRAMES: usize = 32_768;

/// Lock-free stereo ring buffer that records the newest samples sent to the speakers.
pub(crate) struct SampleTap {
    left: Vec<AtomicU32>,
    right: Vec<AtomicU32>,
    write_pos: AtomicU64,
    cleared_at: AtomicU64,
    sample_rate: AtomicU32,
    /// The block that the output took last, and when, which [`SampleTap::end_at`] moves on from with time; `seq` is odd while the output writes them, so that a reader never pairs a block with the time of another.
    seq: AtomicU64,
    block_start: AtomicU64,
    /// Microseconds from `origin` to the commit of that block, plus one: 0 until the first.
    committed_us: AtomicU64,
    pub(super) origin: Instant,
}

impl SampleTap {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            left: (0..TAP_FRAMES).map(|_| AtomicU32::new(0)).collect(),
            right: (0..TAP_FRAMES).map(|_| AtomicU32::new(0)).collect(),
            write_pos: AtomicU64::new(0),
            cleared_at: AtomicU64::new(0),
            sample_rate: AtomicU32::new(sample_rate),
            seq: AtomicU64::new(0),
            block_start: AtomicU64::new(0),
            committed_us: AtomicU64::new(0),
            origin: Instant::now(),
        }
    }

    pub(crate) fn sample_rate(&self) -> f32 {
        self.rate() as f32
    }

    /// The rate of the samples, which another output device may change.
    pub(super) fn rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Relaxed)
    }

    pub(super) fn set_rate(&self, rate: u32) {
        self.sample_rate.store(rate, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn write_cursor(&self) -> u64 {
        self.write_pos.load(Ordering::Relaxed)
    }

    /// How many frames the output took so far.
    pub(crate) fn written(&self) -> u64 {
        self.write_pos.load(Ordering::Acquire)
    }

    #[inline]
    pub(super) fn store_at(&self, pos: u64, l: f32, r: f32) {
        let slot = (pos as usize) & (TAP_FRAMES - 1);
        if let (Some(left), Some(right)) = (self.left.get(slot), self.right.get(slot)) {
            left.store(l.to_bits(), Ordering::Relaxed);
            right.store(r.to_bits(), Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    pub(super) fn commit(&self, next_pos: u64) {
        self.write_pos.store(next_pos, Ordering::Release);
    }

    /// Commits the block from `block_start` to `next_pos`, which the output takes at `at`. The output alone writes, so the sequence needs no compare-and-swap.
    pub(super) fn commit_at(&self, block_start: u64, next_pos: u64, at: Instant) {
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        let us = at.saturating_duration_since(self.origin).as_micros() as u64;
        self.block_start.store(block_start, Ordering::Relaxed);
        self.committed_us.store(us + 1, Ordering::Relaxed);
        self.write_pos.store(next_pos, Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
    }

    /// Returns the position that the output reaches at `at`: from the start of the block it took last, on by the time since, as `video_audio_display` of FFplay moves on from `audio_callback_time`, rather than by whole blocks, which would shake the visuals by the length of one. It stays within what was written, which is all there is without a commit with a time.
    pub(crate) fn end_at(&self, at: Instant) -> u64 {
        for _ in 0..4 {
            let seq = self.seq.load(Ordering::Acquire);
            if seq & 1 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let start = self.block_start.load(Ordering::Relaxed);
            let us = self.committed_us.load(Ordering::Relaxed);
            let end = self.write_pos.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) != seq {
                continue;
            }
            if us == 0 || start > end {
                return end;
            }
            let since =
                at.saturating_duration_since(self.origin).as_secs_f64() - (us - 1) as f64 / 1e6;
            let moved = (since.max(0.0) * f64::from(self.sample_rate())) as u64;
            return start.saturating_add(moved).min(end);
        }
        self.write_pos.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn push_frame(&self, l: f32, r: f32) {
        let pos = self.write_cursor();
        self.store_at(pos, l, r);
        self.commit(pos + 1);
    }

    pub(crate) fn clear(&self) {
        let pos = self.write_pos.load(Ordering::Acquire);
        self.cleared_at.store(pos, Ordering::Release);
    }

    /// Fills `left` and `right` with up to `len` of the newest samples, oldest first.
    #[cfg(test)]
    pub(crate) fn read(&self, len: usize, left: &mut Vec<f32>, right: &mut Vec<f32>) {
        self.read_until(self.write_pos.load(Ordering::Acquire), len, left, right);
    }

    /// Fills `left` and `right` with up to `len` samples that end at `end`, oldest first, as [`SampleTap::end_at`] gives it.
    pub(crate) fn read_until(
        &self,
        end: u64,
        len: usize,
        left: &mut Vec<f32>,
        right: &mut Vec<f32>,
    ) {
        let written = self.write_pos.load(Ordering::Acquire);
        let end = end.min(written);
        // A window ending before the write cursor may have lost its oldest samples to the next lap.
        let oldest = written
            .saturating_sub(TAP_FRAMES as u64)
            .max(self.cleared_at.load(Ordering::Acquire));
        let take = len.min(end.saturating_sub(oldest) as usize);
        let start = (end - take as u64) as usize & (TAP_FRAMES - 1);
        let first = take.min(TAP_FRAMES - start);
        for (out, ring) in [(left, &self.left), (right, &self.right)] {
            out.clear();
            out.resize(len - take, 0.0);
            out.reserve(take);
            // Read up to the end of the ring and then from its start, in two contiguous runs.
            for range in [start..start + first, 0..take - first] {
                if let Some(samples) = ring.get(range) {
                    out.extend(
                        samples
                            .iter()
                            .map(|s| f32::from_bits(s.load(Ordering::Relaxed))),
                    );
                }
            }
        }
    }
}
