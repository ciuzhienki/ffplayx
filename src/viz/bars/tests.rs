use super::*;
use crate::viz::Rdft;
use std::f64::consts::TAU;

const RATE: f32 = 44100.0;
const PITCH: u32 = BAR_WIDTH + GAP;

fn tone(hz: f64, amplitude: f64, len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (amplitude * (TAU * hz * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect()
}

fn draw(bars: &mut Bars, frame: &mut Frame, left: &[f32], right: &[f32]) {
    let samples = Samples {
        left,
        right,
        sample_rate: RATE,
    };
    bars.draw(samples, Bars::DEFAULT_PERIOD, frame);
}

#[test]
fn bars_put_a_tone_by_its_octave() {
    // 512 bins of 44100 / 1024 Hz reach 22050 Hz. One bin is above 20 Hz, so the axis starts at one bin, and bin 15 is ln 15 / ln 512 of the way across.
    let (n, height) = (200, 512);
    let mut bars = Bars::new();
    let width = n * PITCH;
    let len = bars.window_len(width, height, RATE);
    let tone = tone(15.0 * f64::from(RATE) / 1024.0, 0.01, len);
    let mut frame = Frame::new(width, height);
    draw(&mut bars, &mut frame, &tone, &tone);
    let tallest = (0..n as usize)
        .max_by_key(|&i| Bars::look(&bars.bars[i], height).heights[0])
        .unwrap();
    let expected = 15f64.ln() / 512f64.ln() * f64::from(n);
    assert!(
        (tallest as f64 - expected).abs() < 2.0,
        "bar {tallest}, expected {expected:.1}"
    );
}

#[test]
fn close_bass_tones_stand_as_bars_of_their_own() {
    // On a full HD screen, 50 Hz and 62 Hz lie a bin of the spectrogram apart, which blends them into one slope.
    let (width, height) = (1920, 270);
    let n = Bars::count(width);
    let mut bars = Bars::new().with_reference_height(Some(1080));
    let len = bars.window_len(width, height, RATE);
    let mix: Vec<f32> = tone(50.0, 0.003, len)
        .iter()
        .zip(tone(62.0, 0.003, len))
        .map(|(a, b)| a + b)
        .collect();
    let mut frame = Frame::new(width, height);
    draw(&mut bars, &mut frame, &mix, &mix);
    // FFplay shows as many bins as the window is tall, of 44100 / 4096 Hz each.
    let top_hz = 1080.0 * f64::from(RATE) / 4096.0;
    let bar = |hz: f64| ((hz / 20.0).ln() / (top_hz / 20.0).ln() * n as f64).round() as usize;
    let level = |hz: f64| bars.bars[bar(hz)].levels[0];
    let (low, valley, high) = (level(50.0), level(55.7), level(62.0));
    assert!(
        low > valley + 20.0 && high > valley + 20.0,
        "50 Hz {low}, 55.7 Hz {valley}, 62 Hz {high}"
    );
}

fn lit_rows(frame: &Frame, x: u32) -> u32 {
    (0..frame.height())
        .filter(|&y| frame.get(x, y) != [0, 0, 0])
        .count() as u32
}

#[test]
fn a_bar_is_as_tall_as_the_loudest_bin_under_it_with_its_marker_in_the_color_of_the_spectrogram() {
    // 5 kHz, where each bar spans more than one bin.
    let (n, height) = (100, 255);
    let width = n * PITCH;
    let mut bars = Bars::new();
    let len = bars.window_len(width, height, RATE);
    let left = tone(5000.0, 0.06, len);
    let silence = vec![0.0; len];

    let mut column = Frame::new(1, height);
    Rdft::new().draw(
        Samples {
            left: &left,
            right: &silence,
            sample_rate: RATE,
        },
        Rdft::DEFAULT_PERIOD,
        &mut column,
    );
    let (bin_row, level) = (0..height)
        .map(|y| (y, column.get(0, y)[0]))
        .max_by_key(|&(_, red)| red)
        .unwrap();
    assert!((100..250).contains(&level), "level {level}");

    let mut frame = Frame::new(width, height);
    draw(&mut bars, &mut frame, &left, &silence);
    let tallest = (0..n as usize)
        .max_by_key(|&i| Bars::look(&bars.bars[i], height).heights[0])
        .unwrap();
    let x = tallest as u32 * PITCH;
    // Level 255 lies halfway up, 12 dB below the top.
    assert!((TOP - 255.0 * 10f32.powf(12.0 / 40.0)).abs() < 0.1);
    let rows = (f32::from(level) / TOP * height as f32) as u32;
    assert_eq!(lit_rows(&frame, x), rows + CAP_ROWS);
    // The top row is red, as bright as it is high; the marker has the color of the spectrogram for the bin.
    let top = frame.get(x, height - rows);
    let bright = (rows * 255 / height) as u8;
    assert!(
        top[0].abs_diff(bright) <= 1 && top[1] == 0 && top[2] == top[0] / 2,
        "{top:?}"
    );
    assert_eq!(frame.get(x, height - 1 - rows), column.get(0, bin_row));
    assert_eq!(lit_rows(&frame, x + BAR_WIDTH), 0);
}

#[test]
fn bars_sink_smoothly_while_the_peak_holds() {
    let (width, height) = (PITCH, 255);
    let mut bars = Bars::new();
    let len = bars.window_len(width, height, RATE);
    let tone = tone(1000.0, 0.05, len);
    let silence = vec![0.0; len];
    let mut frame = Frame::new(width, height);
    draw(&mut bars, &mut frame, &tone, &tone);
    let before = Bars::look(&bars.bars[0], height).heights[0];
    assert!((9..250).contains(&before), "{before}");
    assert_eq!(lit_rows(&frame, 0), before + CAP_ROWS);
    draw(&mut bars, &mut frame, &silence, &silence);
    let look = Bars::look(&bars.bars[0], height);
    // 400 / 255 of the height a second, for 20 ms, is 8 of 255 rows, give or take the row that a level rounds to.
    let after = look.heights[0];
    assert!(
        (before - 9..=before - 7).contains(&after),
        "{before} to {after}"
    );
    assert_eq!(look.heights, [after; 2]);
    assert_eq!(look.cap.map(|c| c.0), Some(before));
    assert_eq!(lit_rows(&frame, 0), after + CAP_ROWS);

    // A new source starts without the previous peaks, even at the same width.
    bars.reset();
    draw(&mut bars, &mut frame, &silence, &silence);
    assert_eq!(lit_rows(&frame, 0), 0);
}

#[test]
fn later_draws_upload_only_rows_that_changed() {
    let (width, height) = (4 * PITCH, 64);
    let mut bars = Bars::new();
    let len = bars.window_len(width, height, RATE);
    let tone = tone(1000.0, 0.5, len);
    let mut frame = Frame::new(width, height);
    frame.take_dirty();
    draw(&mut bars, &mut frame, &tone, &tone);
    assert_eq!(frame.take_dirty(), [frame.bounds()]);
    draw(&mut bars, &mut frame, &tone, &tone);
    assert!(frame.take_dirty().is_empty());
    let silence = vec![0.0; len];
    draw(&mut bars, &mut frame, &silence, &silence);
    let dirty = frame.take_dirty();
    assert!(!dirty.is_empty());
    assert!(
        dirty
            .iter()
            .all(|r| r.height <= 8 && r.y + r.height <= height)
    );
    let mut fresh = Frame::new(width, height);
    for (i, bar) in bars.bars.iter().enumerate() {
        let (x0, x1) = Bars::columns(i, bars.bars.len(), width);
        for row in 0..height {
            fresh.fill(
                Rect {
                    x: x0,
                    y: height - 1 - row,
                    width: x1 - x0,
                    height: 1,
                },
                bar.shown.color(row, height),
            );
        }
    }
    assert_eq!(frame.pixels(), fresh.pixels());
}

#[test]
fn uploads_copy_at_most_twice_the_pixels_that_changed() {
    let (n, height) = (200, 255);
    let width = n * PITCH;
    let mut bars = Bars::new();
    let len = bars.window_len(width, height, RATE);
    let mut frame = Frame::new(width, height);
    let chord: Vec<f32> = [300.0, 1000.0, 4000.0]
        .iter()
        .map(|&hz| tone(hz, 0.05, len))
        .fold(vec![0.0; len], |sum, t| {
            sum.iter().zip(t).map(|(a, b)| a + b).collect()
        });
    draw(&mut bars, &mut frame, &chord, &chord);
    frame.take_dirty();
    // The bars sink here and there, by a few rows each.
    let before = frame.pixels().to_vec();
    let quieter: Vec<f32> = chord.iter().map(|s| s * 0.5).collect();
    draw(&mut bars, &mut frame, &quieter, &quieter);
    let changed = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(frame.pixels().as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count() as u64;
    let uploaded: u64 = frame.take_dirty().into_iter().map(area).sum();
    assert!(changed > 0);
    assert!(
        uploaded <= 2 * changed,
        "{uploaded} uploaded for {changed} changed"
    );
}

#[test]
fn bars_say_they_draw_rectangles_and_the_others_pixels() {
    // The page paints a visual that does as a few rectangles a bar, rather than upload the pixels of its changes, which come in hundreds a frame.
    assert!(Bars::new().draws_bars());
    assert!(!Rdft::new().draws_bars());
}
