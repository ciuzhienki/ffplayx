use super::*;
use crate::viz::Rdft;
use std::f64::consts::TAU;

const RATE: f32 = 44100.0;
const PITCH: u32 = BAR_WIDTH + GAP;

fn sine(len: usize, cycles: f64, amplitude: f64) -> Vec<f32> {
    (0..len)
        .map(|i| (amplitude * (TAU * cycles * i as f64 / len as f64).sin()) as f32)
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
fn log_scale_puts_a_tone_by_its_octave() {
    // 512 bins of 44100 / 1024 Hz reach 22050 Hz. One bin is above 20 Hz, so the axis
    // starts at one bin, and bin 15 is ln 15 / ln 512 of the way across.
    let (n, height) = (200, 512);
    let mut bars = Bars::new().with_scale(Scale::Log);
    let width = n * PITCH;
    let len = bars.window_len(width, height, RATE);
    let tone = sine(len, 15.0, 0.01);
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

/// Returns the rows from the bottom that are lit in column `x`.
fn lit_rows(frame: &Frame, x: u32) -> u32 {
    (0..frame.height())
        .filter(|&y| frame.get(x, y) != [0, 0, 0])
        .count() as u32
}

#[test]
fn bars_lay_the_spectrogram_column_on_its_side() {
    // One bar per bin: 64 bars over 64 bins.
    let height = 64;
    let width = 64 * PITCH;
    assert_eq!(Bars::count(width), 64);
    let len = Bars::new().window_len(width, height, RATE);
    let left = sine(len, 10.0, 0.2);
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
    let level = column.get(0, height - 1 - 10)[0];
    assert!((100..250).contains(&level), "level {level}");

    let mut frame = Frame::new(width, height);
    draw(&mut Bars::new(), &mut frame, &left, &silence);
    let x = 10 * PITCH;
    let rows = u32::from(level) * height / 255;
    // The bar and its peak marker right above it.
    assert_eq!(lit_rows(&frame, x), rows + CAP_ROWS);
    // The top row is red, at the brightness of its level; the marker has the
    // color of the spectrogram for the bin.
    let top = frame.get(x, height - rows);
    assert!(
        top[0].abs_diff(level) <= 4 && top[1] == 0 && top[2] == top[0] / 2,
        "{top:?}"
    );
    assert_eq!(
        frame.get(x, height - 1 - rows),
        column.get(0, height - 1 - 10)
    );
    // The gap between bars stays dark.
    assert_eq!(lit_rows(&frame, x + BAR_WIDTH), 0);
}

#[test]
fn bars_sink_smoothly_while_the_peak_holds() {
    let (width, height) = (PITCH, 255);
    let mut bars = Bars::new();
    let len = bars.window_len(width, height, RATE);
    let tone = sine(len, 3.0, 0.05);
    let silence = vec![0.0; len];
    let mut frame = Frame::new(width, height);
    draw(&mut bars, &mut frame, &tone, &tone);
    // With 255 rows, a bar is as many rows tall as its level.
    let before = Bars::look(&bars.bars[0], height).heights[0];
    assert!((9..250).contains(&before), "{before}");
    assert_eq!(lit_rows(&frame, 0), before + CAP_ROWS);
    draw(&mut bars, &mut frame, &silence, &silence);
    let look = Bars::look(&bars.bars[0], height);
    // 400 levels per second for 20 ms is 8 levels.
    assert_eq!(look.heights, [before - 8; 2]);
    assert_eq!(look.cap.map(|c| c.0), Some(before));
    assert_eq!(lit_rows(&frame, 0), before - 8 + CAP_ROWS);
}

#[test]
fn later_draws_upload_only_rows_that_changed() {
    let (width, height) = (4 * PITCH, 64);
    let mut bars = Bars::new();
    let len = bars.window_len(width, height, RATE);
    let tone = sine(len, 3.0, 0.5);
    let mut frame = Frame::new(width, height);
    frame.take_dirty();
    draw(&mut bars, &mut frame, &tone, &tone);
    assert_eq!(frame.take_dirty(), [frame.bounds()]);
    // The same input while the peak holds changes nothing.
    draw(&mut bars, &mut frame, &tone, &tone);
    assert!(frame.take_dirty().is_empty());
    // Silence lowers the bars, and only the rows they left are uploaded.
    let silence = vec![0.0; len];
    draw(&mut bars, &mut frame, &silence, &silence);
    let dirty = frame.take_dirty();
    assert!(!dirty.is_empty());
    assert!(
        dirty
            .iter()
            .all(|r| r.height <= 8 && r.y + r.height <= height)
    );
    // The frame matches a drawing of the current state from scratch.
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
