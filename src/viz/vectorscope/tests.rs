use std::f64::consts::TAU;

use super::*;

const RATE: f32 = 44100.0;

fn tone(hz: f64, amplitude: f64, phase: f64, len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (amplitude * (TAU * hz * i as f64 / f64::from(RATE) + phase).sin()) as f32)
        .collect()
}

fn lit_pixels(frame: &Frame) -> Vec<(u32, u32, [u8; 3])> {
    (0..frame.height())
        .flat_map(|y| (0..frame.width()).map(move |x| (x, y)))
        .map(|(x, y)| (x, y, frame.get(x, y)))
        .filter(|&(_, _, c)| c.into_iter().max().unwrap_or(0) > 0)
        .collect()
}

#[test]
fn points_are_linear_cartesian_and_shade_matches_three_stacked_strokes() {
    assert_eq!(Vectorscope::point(0.0, 0.0), Some((0.0, 0.0)));
    assert_eq!(Vectorscope::point(0.5, -0.25), Some((0.5, -0.25)));
    assert_eq!(Vectorscope::point(f32::NAN, 0.5), None);
    assert_eq!(Vectorscope::point(0.5, f32::INFINITY), None);

    // The core stroke, 1 pixel wide, is full white; halos 3 and 4 pixels wide at 0.3 alpha give 0.51 (130) 1 pixel away, 0.15 (38) 2 pixels away, and 0 past 2.5 pixels.
    assert_eq!(Vectorscope::shade(0.0), 255);
    assert_eq!(Vectorscope::shade(1.0), 130);
    assert_eq!(Vectorscope::shade(4.0), 38);
    assert_eq!(Vectorscope::shade(MAX_DIST_SQ), 0);
    assert_eq!(Vectorscope::shade(100.0), 0);
}

#[test]
fn mono_and_out_of_phase_draw_white_diagonals_and_clear_on_silence() {
    let (width, height) = (101, 101);
    let mut visual = Vectorscope::new();
    let len = visual.window_len(width, height, RATE);
    let wave = tone(440.0, 0.5, 0.0, len);
    let inverted: Vec<f32> = wave.iter().map(|&s| -s).collect();
    let silence = vec![0.0; len];

    // Mono (+L right, +R up) draws along the `/` diagonal (`x + y == width - 1`) with a halo of 2 pixels in monochrome white.
    let mut mono = Frame::new(width, height);
    visual.draw(
        Samples {
            left: &wave,
            right: &wave,
            sample_rate: RATE,
        },
        Vectorscope::DEFAULT_PERIOD,
        &mut mono,
    );
    let lit = lit_pixels(&mono);
    assert!(lit.len() > 100, "{}", lit.len());
    assert!(
        lit.iter()
            .all(|&(x, y, [r, g, b])| (x + y).abs_diff(width - 1) <= 4 && r == g && g == b)
    );
    // Center pixel sits on the line (full white) and pixels 1 to 2 pixels away carry the softer halo.
    assert_eq!(mono.get(50, 50), [255, 255, 255]);
    assert!(mono.get(51, 51)[0] > 0 && mono.get(51, 51)[0] < 255);

    // Paused, the picture stays frozen.
    let before = mono.pixels().to_vec();
    visual.draw(
        Samples {
            left: &silence,
            right: &silence,
            sample_rate: RATE,
        },
        0.0,
        &mut mono,
    );
    assert_eq!(mono.pixels(), before.as_slice());

    // Silence on the next period clears the frame immediately (no multi-frame afterglow).
    visual.draw(
        Samples {
            left: &silence,
            right: &silence,
            sample_rate: RATE,
        },
        Vectorscope::DEFAULT_PERIOD,
        &mut mono,
    );
    assert!(lit_pixels(&mono).is_empty());
    // A second silent period stays clear without marking dirty.
    mono.take_dirty();
    visual.draw(
        Samples {
            left: &silence,
            right: &silence,
            sample_rate: RATE,
        },
        Vectorscope::DEFAULT_PERIOD,
        &mut mono,
    );
    assert!(mono.take_dirty().is_empty());

    // Out-of-phase sound (`L == -R`) draws along the `\` diagonal (`x == y`).
    visual.reset();
    let mut anti = Frame::new(width, height);
    visual.draw(
        Samples {
            left: &wave,
            right: &inverted,
            sample_rate: RATE,
        },
        Vectorscope::DEFAULT_PERIOD,
        &mut anti,
    );
    let lit = lit_pixels(&anti);
    assert!(lit.len() > 100, "{}", lit.len());
    assert!(
        lit.iter()
            .all(|&(x, y, [r, g, b])| x.abs_diff(y) <= 4 && r == g && g == b)
    );
}

#[test]
fn each_channel_draws_along_its_own_axis_in_monochrome_white() {
    let (width, height) = (101, 101);
    let mut visual = Vectorscope::new();
    let len = visual.window_len(width, height, RATE);
    let wave = tone(440.0, 0.5, 0.0, len);
    let silence = vec![0.0; len];

    // Left channel only lies horizontal along the middle row (`y == 50`).
    let mut left_frame = Frame::new(width, height);
    visual.draw(
        Samples {
            left: &wave,
            right: &silence,
            sample_rate: RATE,
        },
        Vectorscope::DEFAULT_PERIOD,
        &mut left_frame,
    );
    let left_lit = lit_pixels(&left_frame);
    assert!(left_lit.len() > 100, "{}", left_lit.len());
    assert!(
        left_lit
            .iter()
            .all(|&(_, y, [r, g, b])| y.abs_diff(50) <= 2 && r == g && g == b),
        "{:?}",
        left_lit.first()
    );
    assert_eq!(left_frame.get(70, 50), [255, 255, 255]);
    assert_eq!(left_frame.get(70, 51), [130, 130, 130]);
    assert_eq!(left_frame.get(70, 52), [38, 38, 38]);
    assert_eq!(left_frame.get(70, 53), [0, 0, 0]);

    // Right channel only stands vertical along the middle column (`x == 50`).
    visual.reset();
    let mut right_frame = Frame::new(width, height);
    visual.draw(
        Samples {
            left: &silence,
            right: &wave,
            sample_rate: RATE,
        },
        Vectorscope::DEFAULT_PERIOD,
        &mut right_frame,
    );
    let right_lit = lit_pixels(&right_frame);
    assert!(right_lit.len() > 100, "{}", right_lit.len());
    assert!(
        right_lit
            .iter()
            .all(|&(x, _, [r, g, b])| x.abs_diff(50) <= 2 && r == g && g == b),
        "{:?}",
        right_lit.first()
    );
    assert_eq!(right_frame.get(50, 30), [255, 255, 255]);
    assert_eq!(right_frame.get(51, 30), [130, 130, 130]);
    assert_eq!(right_frame.get(52, 30), [38, 38, 38]);
    assert_eq!(right_frame.get(53, 30), [0, 0, 0]);
}

#[test]
fn quadrature_stereo_draws_a_circle_and_handles_edge_cases() {
    let mut visual = Vectorscope::new();
    assert_eq!(visual.frame_size(1920, 1080), (960, 540));
    visual.set_period(0.01);
    let len = visual.window_len(101, 101, RATE);
    // The trace draws one period.
    assert_eq!(len, (0.01 * f64::from(RATE)).ceil() as usize);

    let left = tone(440.0, 0.5, 0.0, len);
    let right = tone(440.0, 0.5, std::f64::consts::FRAC_PI_2, len);
    let mut frame = Frame::new(101, 101);
    visual.draw(
        Samples {
            left: &left,
            right: &right,
            sample_rate: RATE,
        },
        0.01,
        &mut frame,
    );
    // A radius-25 circle around (50, 50) leaves the center dark and lights the ring.
    assert_eq!(frame.get(50, 50), [0, 0, 0]);
    for (x, y) in [(75, 50), (25, 50), (50, 25), (50, 75)] {
        let [r, g, b] = frame.get(x, y);
        assert!(r >= 250 && r == g && g == b, "({x}, {y}) = [{r}, {g}, {b}]");
    }

    // Isolated finite samples, DC offsets, off-screen spikes, empty frames, and stalls do not panic.
    let mut empty = Frame::new(0, 0);
    visual.draw(
        Samples {
            left: &left,
            right: &right,
            sample_rate: RATE,
        },
        0.01,
        &mut empty,
    );
    let spiky_l = [f32::NAN, 0.5, f32::INFINITY, -100.0, 100.0, 0.2, 0.2];
    let spiky_r = [0.0, 0.5, 0.0, -100.0, 100.0, -0.2, -0.2];
    visual.draw(
        Samples {
            left: &spiky_l,
            right: &spiky_r,
            sample_rate: RATE,
        },
        1.0,
        &mut frame,
    );
    assert_eq!(frame.get(75, 25), [255, 255, 255]);
    assert_eq!(frame.get(60, 60), [255, 255, 255]);
}

#[test]
fn only_the_area_of_the_trace_and_the_one_before_is_painted() {
    let (width, height) = (201, 201);
    let mut visual = Vectorscope::new();
    let len = visual.window_len(width, height, RATE);
    let quiet = tone(440.0, 0.1, 0.0, len);
    let silence = vec![0.0; len];
    let left_only = |left| Samples {
        left,
        right: &silence,
        sample_rate: RATE,
    };
    let mut frame = Frame::new(width, height);
    frame.take_dirty();
    // The first picture is painted whole.
    visual.draw(left_only(&quiet), Vectorscope::DEFAULT_PERIOD, &mut frame);
    assert_eq!(frame.take_dirty(), [frame.bounds()]);
    // A horizontal trace 20 pixels long each way, and 2.5 pixels of glow around it.
    visual.draw(left_only(&quiet), Vectorscope::DEFAULT_PERIOD, &mut frame);
    let dirty = frame.take_dirty();
    assert_eq!(dirty.len(), 1);
    let rect = dirty[0];
    assert!(rect.width <= 2 * 20 + 7 && rect.height <= 7, "{rect:?}");

    // A wider trace, then the right channel alone: the vertical trace is painted with the horizontal one it replaces, which goes dark.
    let loud = tone(440.0, 0.5, 0.0, len);
    visual.draw(left_only(&loud), Vectorscope::DEFAULT_PERIOD, &mut frame);
    frame.take_dirty();
    let right_only = Samples {
        left: &silence,
        right: &quiet,
        sample_rate: RATE,
    };
    visual.draw(right_only, Vectorscope::DEFAULT_PERIOD, &mut frame);
    let rect = frame.take_dirty()[0];
    assert!(rect.width > 2 * 50 && rect.height > 2 * 10, "{rect:?}");
    let lit = lit_pixels(&frame);
    assert!(!lit.is_empty());
    assert!(
        lit.iter().all(|&(x, _, _)| x.abs_diff(100) <= 3),
        "{:?}",
        lit.first()
    );

    // After a restart, which may have cleared the frame or kept it, the picture is painted whole again, with sound and without.
    for samples in [right_only, left_only(&silence)] {
        visual.reset();
        visual.draw(samples, Vectorscope::DEFAULT_PERIOD, &mut frame);
        assert_eq!(frame.take_dirty(), [frame.bounds()]);
    }
}

#[test]
fn tight_stroke_bounds_cover_every_lit_pixel() {
    let mut scope = Vectorscope::new();
    let size = (61, 47);
    for (from, to) in [
        ((1.5, 8.3), (59.5, 9.3)),
        ((40.0, 40.0), (40.1, 0.25)),
        ((-2.0, 0.0), (62.0, 46.0)),
        ((6.3, 7.9), (6.3, 7.9)),
    ] {
        scope.fit(size.0, size.1);
        scope.trace_segment(from, to, size);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let (rx, ry) = (x as f32 - from.0, y as f32 - from.1);
                let t = ((rx * dx + ry * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
                let expected = Vectorscope::shade((rx - t * dx).powi(2) + (ry - t * dy).powi(2));
                let actual = Vectorscope::shade(scope.dist_sq[(y * size.0 + x) as usize]);
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "at ({x},{y}) {actual} vs {expected}"
                );
            }
        }
    }
}
