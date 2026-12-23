use std::time::Duration;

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

#[test]
fn a_delayed_window_crosses_the_ring_and_pads_overwritten_samples_with_silence() {
    let tap = SampleTap::new(48_000);
    let end = 32_768;
    for i in 1..=end + 2 {
        tap.push_frame(i as f32, -(i as f32));
    }
    let (mut l, mut r) = (Vec::new(), Vec::new());
    tap.read_until(end + 1, 3, &mut l, &mut r);
    assert_eq!(l, [32767.0, 32768.0, 32769.0]);
    assert_eq!(r, [-32767.0, -32768.0, -32769.0]);
    tap.read_until(4, 4, &mut l, &mut r);
    assert_eq!(l, [0.0, 0.0, 3.0, 4.0]);
    assert_eq!(r, [0.0, 0.0, -3.0, -4.0]);
    tap.clear();
    tap.read_until(end, 2, &mut l, &mut r);
    assert_eq!(l, [0.0; 2]);
    assert_eq!(r, [0.0; 2]);
}

/// Output that plays `frames` stereo frames at half volume.
fn playing(frames: &[[f32; 2]]) -> Shared {
    let mut queue = Queue::new(4);
    let samples: Vec<f32> = frames.concat();
    assert_eq!(queue.push_interleaved(&samples), samples.len());
    Shared {
        queue: Mutex::new(queue),
        paused: AtomicBool::new(false),
        volume_bits: AtomicU32::new(0.5_f32.to_bits()),
        ..Shared::new(48_000)
    }
}

impl AudioOut {
    /// An output without a device, at 48 kHz, that plays what [`AudioOut::pump_silent`] asks for.
    pub(in crate::engine) fn deviceless() -> Self {
        let mut out = Self {
            shared: Arc::new(Shared::new(48_000)),
            stream: None,
            warning: None,
            end: 0,
            stretches: VecDeque::new(),
            tried: Instant::now(),
        };
        out.restart(0.0, 1.0);
        out.set_paused(false);
        out
    }

    /// Drops the queue for another rate, as another device may take, and returns the old one.
    pub(in crate::engine) fn change_rate(&mut self, rate: u32) -> u32 {
        let old = self.sample_rate();
        self.shared.tap.set_rate(rate);
        self.clear();
        old
    }
}

/// Plays `frames` frames of `out`, and returns its clock at the end of them.
fn play(out: &mut AudioOut, frames: usize) -> f64 {
    out.pump_silent(frames);
    out.set_paused(true);
    let clock = out.clock();
    out.set_paused(false);
    clock
}

#[track_caller]
fn assert_near(time: f64, wanted: f64) {
    assert!((time - wanted).abs() < 1e-6, "{time} is not {wanted}");
}

#[test]
fn the_clock_counts_sound_and_silence_alike() {
    let mut out = AudioOut::deviceless();
    out.restart(10.0, 1.0);
    assert_eq!(out.push(&[0.5; 9600]), 9600);
    assert_eq!(out.push_silence(4800), 4800);
    assert_eq!(out.queued_frames(), 9600);
    assert_near(out.queued_to(), 10.2);
    assert_near(play(&mut out, 4800), 10.1);
    assert_near(play(&mut out, 2400), 10.15);
    // The clock stands still once nothing is left to play.
    assert_near(play(&mut out, 48_000), 10.2);
    assert_eq!(out.queued_frames(), 0);
}

#[test]
fn a_change_of_speed_counts_from_where_its_sound_begins() {
    let mut out = AudioOut::deviceless();
    out.push_silence(4800);
    // Another 0.05 s of the old speed are filtered but not queued yet.
    out.change_speed(2400, 2.0);
    out.push_silence(2400);
    assert_near(out.queued_to(), 0.15);
    out.push_silence(4800);
    assert_near(out.queued_to(), 0.35);
    assert_near(play(&mut out, 4800), 0.1);
    assert_near(play(&mut out, 2400), 0.15);
    assert_near(play(&mut out, 2400), 0.25);

    // A change back before the first one is heard leaves nothing of it.
    out.change_speed(0, 0.5);
    out.change_speed(0, 1.0);
    out.push_silence(4800);
    assert_near(play(&mut out, 7200), 0.45);
    assert_eq!(out.stretches.len(), 2);
}

#[test]
fn a_restart_drops_the_queue() {
    let mut out = AudioOut::deviceless();
    out.push_silence(9600);
    out.pump_silent(4800);
    out.restart(7.0, 1.5);
    assert_eq!(out.queued_frames(), 0);
    assert_eq!(out.missing_frames(), 12_000);
    out.push_silence(4800);
    assert_eq!(out.missing_frames(), 7200);
    assert_near(play(&mut out, 4800), 7.15);
}

#[test]
fn the_queue_keeps_whole_frames_up_to_its_capacity() {
    let mut queue = Queue::new(2);
    assert_eq!(queue.frames.capacity(), 2);
    assert_eq!(queue.push_interleaved(&[1.0, 2.0, 3.0]), 2);
    assert_eq!(queue.push_interleaved(&[3.0, 4.0, 5.0, 6.0]), 2);
    assert_eq!(queue.frames.len(), 2);
    assert_eq!(queue.take(1).next(), Some([1.0, 2.0]));
    assert_eq!(queue.push_interleaved(&[7.0, 8.0]), 2);
    assert_eq!(queue.take(3).collect::<Vec<_>>(), [[3.0, 4.0], [7.0, 8.0]]);
    assert_eq!(queue.take(1).next(), None);
}

#[test]
fn stereo_output_scales_by_volume_and_silences_extra_channels() {
    let shared = playing(&[[0.2, -0.4], [0.6, 0.8]]);
    let mut out = [9.0; 6];
    shared.fill_output(&mut out, 3, std::convert::identity);
    assert_eq!(out, [0.1, -0.2, 0.0, 0.3, 0.4, 0.0]);
    assert_eq!(shared.tap.write_cursor(), 2);

    // The visualizers get the samples before the volume.
    let (mut l, mut r) = (Vec::new(), Vec::new());
    shared.tap.read(2, &mut l, &mut r);
    assert_eq!((l, r), (vec![0.2, 0.6], vec![-0.4, 0.8]));
}

#[test]
fn integer_output_clips_and_pads_in_the_device_format() {
    let shared = playing(&[[3.0, -3.0], [0.5, -0.5]]);
    let mut signed_out = [1i16; 6];
    shared.fill_output(&mut signed_out, 2, signed);
    assert_eq!(signed_out, [32767, -32767, 8191, -8191, 0, 0]);
    assert_eq!(shared.tap.write_cursor(), 2);

    let shared = playing(&[[3.0, -3.0]]);
    let mut unsigned_out = [0u16; 6];
    shared.fill_output(&mut unsigned_out, 3, unsigned);
    assert_eq!(unsigned_out, [65535, 0, 32767, 32767, 32767, 32767]);
    shared.paused.store(true, Ordering::Relaxed);
    shared.fill_output(&mut unsigned_out, 3, unsigned);
    assert_eq!(unsigned_out, [32767; 6]);
}

#[test]
fn mono_output_mixes_both_channels_and_an_empty_queue_plays_silence() {
    let shared = playing(&[[0.2, 0.6]]);
    let mut out = [9.0; 3];
    shared.fill_output(&mut out, 1, std::convert::identity);
    assert_eq!(out, [0.2, 0.0, 0.0]);
    assert_eq!(shared.tap.write_cursor(), 1);
}

#[test]
fn paused_or_muted_output_is_silent() {
    let shared = playing(&[[0.5, 0.5]]);
    shared.paused.store(true, Ordering::Relaxed);
    let mut out = [9.0; 2];
    shared.fill_output(&mut out, 2, std::convert::identity);
    assert_eq!(out, [0.0; 2]);
    assert_eq!(shared.tap.write_cursor(), 0);

    shared.paused.store(false, Ordering::Relaxed);
    shared.muted.store(true, Ordering::Relaxed);
    shared.fill_output(&mut out, 2, std::convert::identity);
    assert_eq!(out, [0.0; 2]);
    // Muted output still plays on, so the clock and the visualizers move.
    assert_eq!(shared.tap.write_cursor(), 1);
}

/// How far, in milliseconds, the end of the window strays from where the output is, with a reader at 60 Hz and an output that takes 512 frames at 48 kHz, each callback `late` seconds after its block is due: by the time since the last block, and by whole blocks as before.
fn window_error(late: impl Fn(u64) -> f64) -> (f64, f64) {
    const RATE: f64 = 48_000.0;
    const BLOCK: u64 = 512;
    let tap = SampleTap::new(48_000);
    let at = |seconds: f64| tap.origin + Duration::from_secs_f64(seconds);
    let (mut block, mut last_end) = (0u64, 0u64);
    let (mut worst_new, mut worst_old) = (0.0f64, 0.0f64);
    for frame in 1..=600u32 {
        let now = 0.05 + f64::from(frame) / 60.0;
        // The callbacks due by now, each a block on from the one before.
        while (block as f64 * BLOCK as f64) / RATE + late(block) <= now {
            let start = block * BLOCK;
            for pos in start..start + BLOCK {
                tap.store_at(pos, 0.0, 0.0);
            }
            tap.commit_at(
                start,
                start + BLOCK,
                at((start as f64) / RATE + late(block)),
            );
            block += 1;
        }
        let ideal = now * RATE;
        let end = tap.end_at(at(now));
        assert!(end >= last_end, "the window goes back at frame {frame}");
        assert!(
            end <= tap.write_cursor(),
            "the window passes what was written"
        );
        last_end = end;
        worst_new = worst_new.max((end as f64 - ideal).abs() / RATE * 1000.0);
        worst_old = worst_old.max((tap.write_cursor() as f64 - ideal).abs() / RATE * 1000.0);
    }
    (worst_new, worst_old)
}

#[test]
fn the_window_moves_on_with_time_rather_than_by_whole_blocks() {
    let (new, old) = window_error(|_| 0.0);
    assert!(new < 0.05, "the window strays {new:.3} ms from the output");
    assert!(old > 10.0, "whole blocks stray {old:.3} ms");

    // Callbacks that come up to 2 ms late, as a busy system makes them, stray no further than that.
    let (new, old) = window_error(|block| (block * 7 % 11) as f64 / 10.0 / 1000.0 * 2.0);
    assert!(new < 2.1, "the window strays {new:.3} ms from the output");
    assert!(old > 10.0, "whole blocks stray {old:.3} ms");
}

#[test]
fn without_a_time_the_window_ends_with_what_was_written() {
    let tap = SampleTap::new(48_000);
    tap.push_frame(1.0, -1.0);
    tap.push_frame(2.0, -2.0);
    assert_eq!(tap.end_at(Instant::now()), 2);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    tap.read_until(1, 2, &mut l, &mut r);
    assert_eq!((l, r), (vec![0.0, 1.0], vec![0.0, -1.0]));
}
