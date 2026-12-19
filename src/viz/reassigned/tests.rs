use super::super::spectrum::LOG_MIN_HZ;
use super::*;

const RATE: f32 = 44100.0;

fn tone(hz: f64, len: usize) -> Vec<f32> {
    tone_at_rate(hz, len, RATE)
}

fn tone_at_rate(hz: f64, len: usize, rate: f32) -> Vec<f32> {
    (0..len)
        .map(|i| (0.3 * (TAU * hz * i as f64 / f64::from(rate)).sin()) as f32)
        .collect()
}

fn mono(samples: &[f32]) -> Samples<'_> {
    Samples {
        left: samples,
        right: samples,
        sample_rate: RATE,
    }
}

/// The row from the bottom that a frequency has on the axis of a frame `height` rows tall, without a reference height.
fn row_of(hz: f64, height: u32) -> f64 {
    let sizing = Analyzer::new();
    let top = f64::from(sizing.bins(height)) * sizing.bin_hz(height, RATE);
    (hz / LOG_MIN_HZ).ln() / ((top / LOG_MIN_HZ).ln() / f64::from(height))
}

/// The brightness of each row of column `x`, from the bottom.
fn column(frame: &Frame, x: u32) -> Vec<u8> {
    (0..frame.height())
        .rev()
        .map(|y| frame.get(x, y).into_iter().max().unwrap_or(0))
        .collect()
}

#[test]
fn a_tone_between_bins_draws_a_thin_line_at_its_own_pitch() {
    let height = 256;
    let mut visual = Reassigned::new();
    // Keep the original phase at the start of the short window.
    let len = visual.sizing.window_len(height, RATE);
    // 1000 Hz lies 0.4 of the way between two bins, which a spectrogram would blur over several rows.
    let hz = 1000.0;
    let samples = tone(hz, len);
    let mut frame = Frame::new(8, height);
    visual.draw(mono(&samples), Reassigned::DEFAULT_PERIOD, &mut frame);
    let rows = column(&frame, 0);
    let (peak, &bright) = rows.iter().enumerate().max_by_key(|&(_, &v)| v).unwrap();
    assert!(bright > 200, "{bright}");
    assert!(
        (peak as f64 - row_of(hz, height)).abs() <= 1.0,
        "row {peak}, expected {}",
        row_of(hz, height)
    );
    // Its light gathers within two rows of the line; the leakage of the window farther out, which the phase cannot place, stays as faint as where a spectrogram draws it.
    let lit: Vec<usize> = (0..rows.len()).filter(|&r| rows[r] > 64).collect();
    assert!(lit.iter().all(|&r| r.abs_diff(peak) <= 2), "{lit:?}");
}

#[test]
fn channels_take_the_colors_of_ffplay() {
    let height = 256;
    let mut visual = Reassigned::new();
    let len = visual.window_len(1, height, RATE);
    let samples = tone(1000.0, len);
    let silence = vec![0.0; len];
    let mut frame = Frame::new(4, height);
    let left_only = Samples {
        left: &samples,
        right: &silence,
        sample_rate: RATE,
    };
    visual.draw(left_only, Reassigned::DEFAULT_PERIOD, &mut frame);
    let row = row_of(1000.0, height).round() as u32;
    let [r, g, b] = frame.get(0, height - 1 - row);
    assert!(r > 150, "{r}");
    assert_eq!((g, b), (0, r / 2));
    visual.draw(mono(&samples), Reassigned::DEFAULT_PERIOD, &mut frame);
    let [r, g, b] = frame.get(1, height - 1 - row);
    assert!(r > 150 && r == g && g == b, "{r} {g} {b}");
}

#[test]
fn a_click_moves_to_the_column_of_its_moment() {
    // The short window of 2048 samples is longer than two periods.
    let height = 1024;
    let mut visual = Reassigned::new();
    let len = visual.window_len(1, height, RATE);
    let period = Reassigned::DEFAULT_PERIOD;
    // The time axis follows the middle of the most recent short window.
    let mut samples = vec![0.0; len];
    let before = (period * f64::from(RATE)) as usize;
    let center = len - visual.sizing.window_len(height, RATE) / 2;
    samples[center - before] = 0.9;
    visual.set_period(period);
    visual.analyze(mono(&samples), height);
    // The phase places it there; energy it cannot place stays in the column of the window.
    let placed: Vec<_> = visual.high.channels[0]
        .moves
        .iter()
        .chain(&visual.bass.channels[0].moves)
        .filter(|m| m.rows.0 == m.rows.1)
        .collect();
    assert!(!placed.is_empty());
    let energy: f32 = placed.iter().map(|m| m.energy).sum();
    let mean = placed.iter().map(|m| m.column * m.energy).sum::<f32>() / energy;
    assert!((mean + 1.0).abs() < 0.05, "{mean}");

    // Drawn, it lights the column before the newest, which the newest window redraws.
    let mut frame = Frame::new(8, height);
    visual.draw(mono(&vec![0.0; len]), period, &mut frame);
    visual.draw(mono(&samples), period, &mut frame);
    let light = |x: u32| column(&frame, x).iter().map(|&v| u32::from(v)).sum::<u32>();
    assert!(
        light(0) > 4 * light(1).max(1),
        "{} vs {}",
        light(0),
        light(1)
    );
}

#[test]
fn silence_and_quiet_noise_stay_dark() {
    let height = 64;
    let mut visual = Reassigned::new();
    let len = visual.window_len(1, height, RATE);
    let mut state: u32 = 1;
    let hiss: Vec<f32> = (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32 * 1e-5
        })
        .collect();
    let mut frame = Frame::new(4, height);
    visual.draw(mono(&hiss), Reassigned::DEFAULT_PERIOD, &mut frame);
    visual.draw(
        mono(&vec![0.0; len]),
        Reassigned::DEFAULT_PERIOD,
        &mut frame,
    );
    assert!(
        frame
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3] == [0, 0, 0])
    );
}

#[test]
fn the_cursor_advances_per_period_redraws_the_columns_behind_it_and_wraps() {
    let height = 16;
    let mut visual = Reassigned::new();
    let len = visual.window_len(1, height, RATE);
    let silence = vec![0.0; len];
    let mut frame = Frame::new(4, height);
    frame.take_dirty();
    let spans = |frame: &mut Frame| -> Vec<(u32, u32)> {
        frame.take_dirty().iter().map(|r| (r.x, r.width)).collect()
    };

    visual.draw(mono(&silence), 0.0, &mut frame);
    assert!(spans(&mut frame).is_empty());
    visual.draw(mono(&silence), 0.05, &mut frame);
    assert_eq!(spans(&mut frame), [(0, 1), (0, 2)]);
    assert!(visual.reach >= 1);
    visual.draw(mono(&silence), 0.02, &mut frame);
    // Back over the columns that energy may still move into, no further than the frame.
    let back = visual.reach.min(3) as u32;
    assert_eq!(spans(&mut frame), [(2 - back.min(2), back.min(2) + 1)]);
    visual.draw(mono(&silence), 0.02, &mut frame);
    assert_eq!(visual.cursor(), 4);
    frame.take_dirty();
    visual.draw(mono(&silence), 0.02, &mut frame);
    // At the left edge again, the columns behind it are at the right edge.
    assert_eq!(spans(&mut frame), [(0, 1), (4 - back, back)]);
    assert_eq!(visual.cursor(), 1);

    let mut wide = Frame::new(100, height);
    wide.take_dirty();
    visual.reset();
    visual.draw(mono(&silence), 10.0, &mut wide);
    assert_eq!(
        wide.take_dirty().len(),
        crate::viz::pacing::MAX_COLUMNS_PER_DRAW as usize
    );
}

#[test]
fn a_tone_in_the_middle_of_a_row_draws_in_that_row_alone() {
    let height = 256;
    let mut visual = Reassigned::new();
    let len = visual.window_len(1, height, RATE);
    let sizing = Analyzer::new();
    let top = f64::from(sizing.bins(height)) * sizing.bin_hz(height, RATE);
    let per_row = (top / LOG_MIN_HZ).ln() / f64::from(height);
    let row: usize = 150;
    let hz = LOG_MIN_HZ * ((row as f64 + 0.5) * per_row).exp();
    let mut frame = Frame::new(8, height);
    visual.draw(mono(&tone(hz, len)), Reassigned::DEFAULT_PERIOD, &mut frame);
    let column = &visual.high.channels[0].ring[visual.reach];
    let near: f32 = (row - 3..=row + 3).map(|r| column[r]).sum();
    assert!(column[row] > 0.9 * near, "{} of {near}", column[row]);
}

#[test]
fn noise_draws_as_an_even_texture_rather_than_specks() {
    let (width, height) = (16, 256);
    let mut visual = Reassigned::new();
    let len = visual.window_len(width, height, RATE);
    let mut state: u32 = 7;
    let total = len + width as usize * 882;
    let noise: Vec<f32> = (0..total)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32 * 0.2
        })
        .collect();
    let mut frame = Frame::new(width, height);
    for x in 0..width as usize {
        let end = len + x * 882;
        visual.draw(
            mono(&noise[end - len..end]),
            Reassigned::DEFAULT_PERIOD,
            &mut frame,
        );
    }
    // Between 300 Hz and 5 kHz, in the columns that every window has added to.
    let (low, high) = (
        row_of(300.0, height) as usize,
        row_of(5000.0, height) as usize,
    );
    let levels: Vec<u8> = (2..width - visual.reach as u32)
        .flat_map(|x| column(&frame, x)[low..high].to_vec())
        .collect();
    let dark = levels.iter().filter(|&&v| v < 10).count() as f64 / levels.len() as f64;
    let mean = levels.iter().map(|&v| f64::from(v)).sum::<f64>() / levels.len() as f64;
    // With one window a column and no padding, which leave the energy of noise in fewer points than pixels, and drop what they cannot place, 30% of the band stays dark.
    assert!(dark < 0.1 && mean > 20.0, "{dark} dark, mean {mean}");
}

#[test]
fn neighboring_bass_tones_separate_without_delaying_the_live_edge() {
    let height = 540;
    let mut visual = Reassigned::new();
    let len = visual.window_len(32, height, RATE);
    let period = Reassigned::DEFAULT_PERIOD;
    let hop = (period * f64::from(RATE)) as usize;
    let mut frame = Frame::new(32, height);
    // Both tones fit inside one 21.5 Hz bin of the short window.
    let total = len + 20 * hop;
    let pair: Vec<_> = tone(55.0, total)
        .iter()
        .zip(tone(73.42, total))
        .map(|(a, b)| (a + b) * 0.35)
        .collect();
    let silent = vec![0.0; len];
    for i in 0..20 {
        visual.draw(
            Samples {
                left: &pair[i * hop..i * hop + len],
                right: &silent,
                sample_rate: RATE,
            },
            period,
            &mut frame,
        );
    }
    let live = column(&frame, 19);
    let resolved = column(&frame, 8);
    let row = |hz| row_of(hz, height).floor() as usize;
    assert!(*live[row(40.0)..row(95.0)].iter().max().unwrap() > 100);
    for hz in [55.0, 73.42] {
        let r = row(hz);
        assert!(
            *resolved[r - 1..=r + 1].iter().max().unwrap() > 150,
            "{hz}: {:?}",
            &resolved[r - 2..=r + 2]
        );
    }
    assert!(resolved[row(64.0)] < 50, "{}", resolved[row(64.0)]);
    assert!(
        frame
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&[r, g, b, _]| g == 0 && b == r / 2)
    );
}

#[test]
fn both_windows_place_a_click_at_the_same_time() {
    let height = 1080;
    let mut visual = Reassigned::new();
    let len = visual.window_len(32, height, RATE);
    let short = visual.short_len(height, RATE);
    let mut impulse = vec![0.0; len];
    let period = Reassigned::DEFAULT_PERIOD;
    impulse[len - short / 2 - (period * f64::from(RATE)) as usize] = 1.0;
    visual.analyze(mono(&impulse), height);
    for (name, band) in [("high", &visual.high), ("bass", &visual.bass)] {
        let placed = band.channels[0]
            .moves
            .iter()
            .filter(|m| m.rows.0 == m.rows.1);
        let energy: f32 = placed.clone().map(|m| m.energy).sum();
        let center = placed.map(|m| m.column * m.energy).sum::<f32>() / energy;
        assert!((center + 1.0).abs() < 0.02, "{name}, column {center}");
    }
}

#[test]
fn a_tone_in_the_crossover_has_matching_energy_in_both_windows() {
    let height = 1080;
    let mut visual = Reassigned::new();
    let len = visual.window_len(32, height, RATE);
    for hz in [250.0, 350.0, 450.0] {
        visual.analyze(mono(&tone(hz, len)), height);
        let total = |band: &Band| band.channels[0].moves.iter().map(|m| m.energy).sum::<f32>();
        let ratio = total(&visual.bass) / total(&visual.high);
        assert!((ratio - 1.0).abs() < 0.03, "{hz} Hz: {ratio}");
    }
}

#[test]
fn partial_updates_match_full_columns_through_wrap_silence_and_restart() {
    let (width, height) = (17, 256);
    let period = 1.0 / 60.0;
    let mut visual = Reassigned::new();
    let mut full = Reassigned::new();
    visual.set_period(period);
    full.set_period(period);
    let len = visual.window_len(width, height, RATE);
    let hop = (period * f64::from(RATE)).round() as usize;
    let left = tone(73.42, len + 80 * hop);
    let right = tone(2731.0, left.len());
    let silence = vec![0.0; len];
    let mut frame = Frame::new(width, height);
    let mut shown = frame.clone();
    let mut reference = frame.clone();
    frame.take_dirty();
    let mut partial = false;
    for i in 0..80 {
        let start = i * hop;
        let samples = if (22..62).contains(&i) {
            mono(&silence)
        } else {
            Samples {
                left: &left[start..start + len],
                right: &right[start..start + len],
                sample_rate: RATE,
            }
        };
        full.last_paint = None;
        full.draw(samples, period, &mut reference);
        visual.draw(samples, period, &mut frame);
        let dirty = frame.take_dirty();
        if i == 61 {
            assert_eq!(dirty.len(), 1);
            assert_eq!((dirty[0].width, dirty[0].height), (1, height));
            assert!(
                frame
                    .pixels()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[..3] == [0; 3])
            );
        }
        for rect in dirty {
            assert!(rect.x + rect.width <= width && rect.y + rect.height <= height);
            partial |= rect.height < height;
            for y in rect.y..rect.y + rect.height {
                for x in rect.x..rect.x + rect.width {
                    shown.set(x, y, frame.get(x, y));
                }
            }
        }
        assert!(frame.pixels() == reference.pixels(), "redraw at step {i}");
        assert!(shown.pixels() == frame.pixels(), "upload at step {i}");
    }
    assert!(partial);
}

#[test]
fn only_the_rate_of_the_samples_sets_the_frequency_axis_and_window() {
    let (width, height) = (19, 1080);
    let mut visual = Reassigned::new();
    let mut native = Reassigned::new();
    let mut frame = Frame::new(width, height);
    let mut reference = frame.clone();
    for (rate, file_rate) in [(48_000.0, RATE), (RATE, 48_000.0), (96_000.0, 48_000.0)] {
        visual.set_reference_rate(Some(file_rate));
        let short = if rate == 96_000.0 { 4096 } else { 2048 };
        assert_eq!(visual.short_len(height, rate), short);
        assert_eq!(visual.sizing.bin_hz(height, rate), f64::from(rate) / 4096.0);
        let len = native.window_len(width, height, rate);
        assert_eq!(visual.window_len(width, height, rate), len);
        let signal = tone_at_rate(1000.0, len, rate);
        let samples = Samples {
            sample_rate: rate,
            ..mono(&signal)
        };
        for _ in 0..12 {
            visual.draw(samples, Reassigned::DEFAULT_PERIOD, &mut frame);
            native.draw(samples, Reassigned::DEFAULT_PERIOD, &mut reference);
            assert!(frame.pixels() == reference.pixels());
            assert_eq!(frame.take_dirty(), reference.take_dirty());
        }
        let levels = column(&frame, (visual.cursor() - 1) % width);
        let peak = levels
            .iter()
            .enumerate()
            .max_by_key(|(_, level)| *level)
            .unwrap()
            .0;
        let top = f64::from(height) * f64::from(rate) / 4096.0;
        let expected = (1000.0 / LOG_MIN_HZ).ln() / (top / LOG_MIN_HZ).ln() * f64::from(height);
        assert!(
            (peak as f64 - expected).abs() <= 1.0,
            "{rate} Hz, row {peak}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn parallel_windows_match_serial_pixels_after_rate_and_channel_changes() {
    let (width, height) = (13, 144);
    let mut visual = Reassigned::new().with_reference_height(Some(1080));
    let mut serial = Reassigned::new().with_reference_height(Some(1080));
    serial.workers = parallel::Workers::serial();
    let mut frame = Frame::new(width, height);
    let mut expected = frame.clone();
    let len = visual.window_len(width, height, 48_000.0);
    let left = tone(71.0, len + 32 * 1000);
    let right = tone(2161.0, left.len());
    let silence = vec![0.0; len];
    for i in 0..32 {
        let rate = if i < 16 { 48_000.0 } else { RATE };
        let len = visual.window_len(width, height, rate);
        let start = i * 1000;
        let left = &left[start..start + len];
        let right = match i % 8 {
            2 => left,
            5 => &silence[..len],
            _ => &right[start..start + len],
        };
        let samples = Samples {
            left,
            right,
            sample_rate: rate,
        };
        for (mode, target) in [(&mut visual, &mut frame), (&mut serial, &mut expected)] {
            let steps = if i % 7 == 0 { 3.0 } else { 1.0 };
            mode.draw(samples, steps * Reassigned::DEFAULT_PERIOD, target);
        }
        assert_eq!(visual.cursor(), serial.cursor());
        assert_eq!(frame.take_dirty(), expected.take_dirty());
        assert!(frame.pixels() == expected.pixels(), "step {i}");
    }
}

#[test]
fn a_tall_screen_keeps_its_time_axis_and_upper_octave() {
    let mut visual = Reassigned::new().with_reference_height(Some(1080));
    assert_eq!(visual.frame_size(960, 540), (960, 540));
    let (width, height) = visual.frame_size(1920, 1080);
    assert_eq!((width, height), (1920, 720));
    let rate = 48_000.0;
    let hz = 12_000.0;
    let len = visual.window_len(width, height, rate);
    let tone = tone_at_rate(hz, len, rate);
    let mut frame = Frame::new(width, height);
    visual.set_period(1.0 / 48.0);
    let samples = Samples {
        sample_rate: rate,
        ..mono(&tone)
    };
    for _ in 0..12 {
        visual.draw(samples, 1.0 / 48.0, &mut frame);
    }
    assert_eq!(visual.cursor(), 12);
    let top = 1080.0 * f64::from(rate) / 4096.0;
    let row = (hz / LOG_MIN_HZ).ln() / (top / LOG_MIN_HZ).ln() * f64::from(height);
    let levels = column(&frame, 6);
    assert!(levels[row as usize] > 150, "row {row}");
}
