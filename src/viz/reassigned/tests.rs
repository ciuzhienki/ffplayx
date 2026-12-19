use super::*;

const RATE: f32 = 44100.0;

fn tone(hz: f64, len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (0.3 * (TAU * hz * i as f64 / f64::from(RATE)).sin()) as f32)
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
    let len = visual.window_len(1, height, RATE);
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
    // A window of 2048 samples, longer than two periods.
    let height = 1024;
    let mut visual = Reassigned::new();
    let len = visual.window_len(1, height, RATE);
    let period = Reassigned::DEFAULT_PERIOD;
    // A click one period before the middle of the window.
    let mut samples = vec![0.0; len];
    let before = (period * f64::from(RATE)) as usize;
    samples[len / 2 - before] = 0.9;
    visual.set_period(period);
    visual.analyze(mono(&samples), height);
    // The phase places it there; energy it cannot place stays in the column of the window.
    let placed: Vec<_> = visual
        .moves
        .iter()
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
    let column = &visual.ring[visual.reach];
    let near: f32 = (row - 3..=row + 3).map(|r| column[r][0]).sum();
    assert!(column[row][0] > 0.9 * near, "{} of {near}", column[row][0]);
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
