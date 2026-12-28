use super::*;
use crate::viz::low_band::LowBand;
use crate::viz::phosphor::FULL_GLOW;
use crate::viz::spectrum::{Analyzer, Bands, LOG_MIN_HZ, Scale};
use std::f64::consts::TAU;

const RATE: f32 = 44100.0;

fn tone(hz: f64, amplitude: f64, len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (amplitude * (TAU * hz * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect()
}

fn mono(samples: &[f32]) -> Samples<'_> {
    Samples {
        left: samples,
        right: samples,
        sample_rate: RATE,
    }
}

fn brightness(frame: &Frame, x: u32, y: u32) -> u8 {
    frame.get(x, y).into_iter().max().unwrap_or(0)
}

#[test]
fn a_large_screen_draws_fewer_pixels_in_its_proportions() {
    let visual = Persistence::new();
    assert_eq!(visual.frame_size(800, 450), (800, 450));
    assert_eq!(visual.frame_size(1920, 1080), (960, 540));
    assert_eq!(visual.frame_size(3840, 2160), (960, 540));
    assert_eq!(visual.frame_size(2560, 1440), (853, 480));
    assert_eq!(visual.frame_size(0, 0), (0, 0));
}

#[test]
fn levels_rise_in_decibels() {
    let height = 97;
    let top = Persistence::row(255.0, height).unwrap();
    assert!((top - 96.0 * (1.0 - 18.0 / 96.0)).abs() < 1e-3, "{top}");
    // Each tenfold of level, 40 dB, takes the same rows.
    let step = |level: f32| top - Persistence::row(level, height).unwrap();
    assert!((step(25.5) - 40.0).abs() < 1e-3);
    assert!((step(255.0 / 10f32.sqrt()) - 20.0).abs() < 1e-3);
    // The bottom lies 96 dB below the top, 78 dB below level 255.
    // Past the edges, the trace goes on out of the picture.
    assert!(Persistence::row(2.0, height).unwrap() < 0.0);
    assert_eq!(Persistence::row(0.0, height), None);
    assert!(Persistence::row(1e6, height).unwrap() > 96.0);
}

#[test]
fn a_steady_tone_glows_white_at_its_pitch_and_loudness_and_fades_after() {
    let (width, height) = (300, 1024);
    let mut visual = Persistence::new();
    let len = visual.window_len(width, height, RATE);
    let samples = tone(1000.0, 0.05, len);
    let mut frame = Frame::new(width, height);
    for _ in 0..50 {
        visual.draw(mono(&samples), Persistence::DEFAULT_PERIOD, &mut frame);
    }
    // The steady trace glows white all along; the tone is its highest point, scaled by its height (~74% up).
    let (y, x) = (0..height)
        .flat_map(|y| (0..width).map(move |x| (y, x)))
        .find(|&(y, x)| brightness(&frame, x, y) > 160)
        .unwrap();
    // 1000 Hz is 5.6 of the 10.1 octaves from 20 Hz up to the 22 kHz of 1024 bins.
    let top = 1024.0 * visual.spectrum.high.bin_hz(height, RATE);
    let octaves = (1000.0f64 / 20.0).ln() / (top / 20.0).ln();
    assert!(
        (f64::from(x) / f64::from(width) - octaves).abs() < 0.01,
        "x {x}, expected {}",
        octaves * f64::from(width)
    );
    // As high as its level, 7 dB below where FFplay turns white.
    let level = visual.spectrum.high.analyze_fine(mono(&samples), height)[0]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    assert!((160.0..180.0).contains(&level), "{level}");
    let expected = (height - 1) as f32 - Persistence::row(level, height).unwrap();
    assert!(
        (y as f32 - expected).abs() <= 2.0,
        "row {y}, expected {expected}"
    );
    // Paused, nothing fades; playing silence, the glow dims.
    let silence = vec![0.0; len];
    let before = brightness(&frame, x, y);
    visual.draw(mono(&silence), 0.0, &mut frame);
    assert_eq!(brightness(&frame, x, y), before);
    for _ in 0..150 {
        visual.draw(mono(&silence), Persistence::DEFAULT_PERIOD, &mut frame);
    }
    assert!(
        brightness(&frame, x, y) < before / 2,
        "{}",
        brightness(&frame, x, y)
    );
}

#[test]
fn each_channel_glows_in_its_ffplay_color() {
    let (width, height) = (200, 512);
    let mut visual = Persistence::new();
    let len = visual.window_len(width, height, RATE);
    let samples = tone(1000.0, 0.05, len);
    let silence = vec![0.0; len];
    let mut frame = Frame::new(width, height);
    let right_only = Samples {
        left: &silence,
        right: &samples,
        sample_rate: RATE,
    };
    for _ in 0..20 {
        visual.draw(right_only, Persistence::DEFAULT_PERIOD, &mut frame);
    }
    let lit: Vec<[u8; 3]> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| frame.get(x, y))
        .filter(|c| c[1] > 0)
        .collect();
    assert!(lit.len() > 100, "{}", lit.len());
    assert!(
        lit.iter().all(|&[r, g, b]| r == 0 && b == g / 2),
        "{:?}",
        lit.first()
    );
    let peak = lit.iter().map(|c| c[1]).max().unwrap_or(0);
    assert!(peak > 60, "peak green={peak}");
}

#[test]
fn brightness_and_overlay_opacity_fade_toward_the_bottom() {
    let (width, height) = (1, 100);
    let mut screen = Phosphor::default();
    screen.fit(width, height);
    for ch in 0..2 {
        screen.deposit(ch, 0, 0, height - 1, FULL_GLOW);
    }
    let mut frame = Frame::new(width, height);
    screen.paint(&mut frame);

    let top = brightness(&frame, 0, 0);
    let mid = brightness(&frame, 0, height / 2);
    let bottom = brightness(&frame, 0, height - 1);
    assert!(top >= 250, "top={top}");
    assert!(mid.abs_diff(top / 2) <= 2, "mid={mid}, top={top}");
    assert!(bottom <= 3, "bottom={bottom}");

    // When overlaid via `brightness_to_alpha`, lower rows become proportionally more transparent.
    let mut rgba = frame.pixels().to_vec();
    crate::viz::brightness_to_alpha(&mut rgba);
    let alpha = |y: u32| rgba[y as usize * 4 + 3];
    assert_eq!(alpha(0), top);
    assert_eq!(alpha(height / 2), mid);
    assert_eq!(alpha(height - 1), bottom);
}

#[test]
fn the_trace_joins_neighboring_columns_and_a_steep_step_glows_less() {
    let (width, height) = (2, 50);
    let mut bands = Bands::default();
    bands.update(Scale::Linear, width, 2, 10.0);
    let mut screen = Phosphor::default();
    screen.fit(width, height);
    // Level 255 then a level 40 dB lower, which the second column joins to the first.
    Persistence::trace(&mut screen, 0, (width, height), |x| {
        bands.value(x, &[255.0, 25.5])
    });
    let glow = screen.channel(0);
    let column = |x: usize| -> Vec<f32> { (0..height as usize).map(|y| glow[y * 2 + x]).collect() };
    let lit = column(1).iter().filter(|&&g| g > 0.0).count();
    assert!(lit > 15, "{lit} rows");
    let one = column(0).iter().copied().fold(0.0, f32::max);
    let each = column(1).iter().copied().fold(0.0, f32::max);
    assert_eq!(one, DEPOSIT);
    assert!((each * lit as f32 - DEPOSIT).abs() < 1e-4);
}

#[test]
fn fine_levels_are_the_levels_of_ffplay_before_rounding() {
    let height = 128;
    let mut analyzer = Analyzer::new();
    let len = analyzer.window_len(height, RATE);
    let samples = tone(3000.0, 0.4, len);
    let fine = analyzer.analyze_fine(mono(&samples), height).clone();
    let whole = analyzer.analyze(mono(&samples), height).clone();
    for (f, w) in fine[0].iter().zip(&whole[0]) {
        assert_eq!((*f as i64).min(255) as u8, *w);
    }
    let mut bands = Bands::default();
    bands.update(Scale::Log, 40, height, analyzer.bin_hz(height, RATE));
    for i in 0..40 {
        let rounded: Vec<u8> = fine[0].iter().map(|&f| f.min(255.0) as u8).collect();
        // Each of two blended levels rounds down by less than one, and their blend by a half.
        let (fine, whole) = (
            bands.value(i, &fine[0]).min(255.0),
            f32::from(bands.level(i, &rounded)),
        );
        assert!((fine - whole).abs() < 1.5, "{fine} vs {whole}");
    }
}

#[test]
fn low_frequencies_resolve_close_bass_tones_with_calibrated_levels_and_no_aliasing() {
    let (width, height) = (960, 540);
    let mut visual = Persistence::new().with_reference_height(Some(1080));
    let len = visual.window_len(width, height, RATE);

    // Two close bass tones (40 Hz and 55 Hz) that a single 4096-sample FFplay window blurs together.
    let mix: Vec<f32> = (0..len)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            (0.08 * (TAU * 40.0 * t).sin() + 0.08 * (TAU * 55.0 * t).sin()) as f32
        })
        .collect();
    let mut frame = Frame::new(width, height);
    for _ in 0..30 {
        visual.draw(mono(&mix), Persistence::DEFAULT_PERIOD, &mut frame);
    }

    let top_hz =
        f64::from(visual.spectrum.high.bins(height)) * visual.spectrum.high.bin_hz(height, RATE);
    let x_of = |hz: f64| {
        (((hz / LOG_MIN_HZ).ln() / (top_hz / LOG_MIN_HZ).ln()) * f64::from(width)).round() as u32
    };
    let peak_row = |center_x: u32| -> u32 {
        let mut best = 0u32;
        for x in center_x.saturating_sub(3)..=(center_x + 3).min(width - 1) {
            for y in 0..height {
                if brightness(&frame, x, y) > 150 {
                    best = best.max(height - 1 - y);
                    break;
                }
            }
        }
        best
    };
    let row_40 = peak_row(x_of(40.0));
    let row_47 = peak_row(x_of(47.0));
    let row_55 = peak_row(x_of(55.0));
    assert!(
        row_40 > row_47 + 20 && row_55 > row_47 + 20,
        "expected distinct 40 Hz ({row_40}) and 55 Hz ({row_55}) peaks above 47 Hz valley ({row_47})"
    );

    // A steady tone on a short-window bin in the 250-500 Hz crossover matches the FFplay fine level to 0 dB (avoiding short-window scalloping loss between bins).
    let bin_hz = visual.spectrum.high.bin_hz(height, RATE);
    let mid = tone(32.0 * bin_hz, 0.05, len);
    let hi_peak = visual.spectrum.high.analyze_fine(mono(&mid), height)[0]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    let low_peak = visual
        .spectrum
        .low
        .analyze(mono(&mid), visual.spectrum.high.bins(height))[0]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    assert!(
        (hi_peak - low_peak).abs() / hi_peak < 0.03,
        "crossover level mismatch: hi={hi_peak} vs low={low_peak}"
    );

    // A loud tone near the decimation rate (6200 Hz at 44.1 kHz / 7 = 6300 Hz) must not alias into 100 Hz.
    let alias_tone = tone(6200.0, 0.5, len);
    let leaked = visual
        .spectrum
        .low
        .analyze(mono(&alias_tone), visual.spectrum.high.bins(height))[0]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    let reference = tone(100.0, 0.5, len);
    let true_peak = visual
        .spectrum
        .low
        .analyze(mono(&reference), visual.spectrum.high.bins(height))[0]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    let rejection_db = 40.0 * (true_peak / leaked.max(1e-9)).log10();
    assert!(
        rejection_db > 55.0,
        "expected > 55 dB alias rejection, got {rejection_db:.1} dB (leaked={leaked}, true={true_peak})"
    );

    // High sample rates stay within tap limits, low sample rates skip decimation, and short buffers do not panic.
    assert!(LowBand::window_len(96_000.0) <= 24_576);
    assert!(LowBand::window_len(8_000.0) > 0);
    let short = tone(100.0, 0.1, 256);
    visual.draw(
        Samples {
            left: &short,
            right: &short,
            sample_rate: 8_000.0,
        },
        Persistence::DEFAULT_PERIOD,
        &mut frame,
    );
}

#[test]
fn faded_glow_goes_out_and_dark_rows_are_left_alone() {
    let (width, height) = (200, 256);
    let mut visual = Persistence::new();
    let len = visual.window_len(width, height, RATE);
    let samples = tone(1000.0, 0.05, len);
    let silence = vec![0.0; len];
    let mut frame = Frame::new(width, height);
    frame.take_dirty();
    visual.draw(mono(&samples), Persistence::DEFAULT_PERIOD, &mut frame);
    // The first picture paints every row, the black ones too.
    assert_eq!(frame.take_dirty(), [frame.bounds()]);
    visual.draw(mono(&samples), Persistence::DEFAULT_PERIOD, &mut frame);
    let dirty = frame.take_dirty();
    assert_eq!(dirty.len(), 1);
    assert!(dirty[0].height < height, "{:?}", dirty[0]);

    // Some 10 seconds after the sound stops, the glow is out, exactly zero rather than subnormal, and nothing is painted.
    for _ in 0..180 {
        visual.draw(
            mono(&silence),
            f64::from(crate::viz::pacing::MAX_COLUMNS_PER_DRAW) * Persistence::DEFAULT_PERIOD,
            &mut frame,
        );
    }
    for ch in 0..2 {
        assert!(visual.screen.channel(ch).iter().all(|&g| g == 0.0));
    }
    assert!(
        frame
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3] == [0, 0, 0])
    );
    frame.take_dirty();
    visual.draw(mono(&silence), Persistence::DEFAULT_PERIOD, &mut frame);
    assert!(frame.take_dirty().is_empty());

    // A restart paints everything again, as the frame may have been cleared or kept.
    visual.reset();
    visual.draw(mono(&silence), Persistence::DEFAULT_PERIOD, &mut frame);
    assert_eq!(frame.take_dirty(), [frame.bounds()]);
}

#[test]
fn sparse_traces_upload_the_lit_runs_and_clear_them_after_fading() {
    let mut screen = Phosphor::default();
    let mut frame = Frame::new(641, 360);
    screen.fit(641, 360);
    screen.paint(&mut frame);
    frame.take_dirty();
    screen.deposit(0, 0, 1, 1, 2.0);
    screen.deposit(1, 640, 355, 355, 2.0);
    for lit in [true, false] {
        if !lit {
            screen.fade(20.0);
        }
        screen.paint(&mut frame);
        let dirty = frame.take_dirty();
        assert_eq!(dirty.len(), 2);
        for (x, y) in [(0, 1), (640, 355)] {
            assert!(dirty.iter().any(|r| r.x <= x
                && x < r.x + r.width
                && r.y == y
                && r.width <= 32
                && r.height == 1));
            assert_eq!(brightness(&frame, x, y) > 0, lit);
        }
    }
    screen.paint(&mut frame);
    assert!(frame.take_dirty().is_empty());
}

#[test]
fn a_trace_past_an_edge_leaves_the_picture_without_a_line_along_it() {
    for level in [1e6, 1e-3] {
        let mut screen = Phosphor::default();
        screen.fit(3, 97);
        // The middle column is in the picture, its neighbors far past the edge.
        Persistence::trace(
            &mut screen,
            0,
            (3, 97),
            |x| if x == 1 { 255.0 } else { level },
        );
        let glow = screen.channel(0);
        let lit = |x: usize| glow.iter().skip(x).step_by(3).filter(|&&g| g > 0.0).count();
        assert_eq!(lit(0), 0);
        // The line reaches the edge on the way in and out.
        let edge = if level > 255.0 { 0 } else { 96 };
        assert!(glow[3 * edge + 1] > 0.0 && glow[3 * edge + 2] > 0.0);
    }
}
