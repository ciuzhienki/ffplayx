use std::f32::consts::TAU;

use super::*;

const RATE: f32 = 48_000.0;
const STEP: f64 = 0.02;

fn stereo<'a>(left: &'a [f32], right: &'a [f32]) -> Samples<'a> {
    Samples {
        left,
        right,
        sample_rate: RATE,
    }
}

#[test]
fn a_bass_note_stays_centered_even_when_its_cycle_is_longer_than_the_sweep() {
    let mut visual = Waves::new();
    let mut frame = Frame::new(199, 101);
    let len = visual.window_len(199, 101, RATE);
    for hz in [32.7, 41.2, 55.0] {
        visual.reset();
        for i in 0..12 {
            let bass: Vec<_> = (0..len)
                .map(|j| (TAU * hz * (j + 800 * i) as f32 / RATE).sin() * 0.8)
                .collect();
            visual.draw(stereo(&bass, &bass), STEP, &mut frame);
            assert!(frame.get(99, 50)[0] > 190, "{hz} Hz, sweep {i}");
        }
    }
}

#[test]
fn a_tone_stays_put_across_frames_even_with_several_rising_crossings_per_cycle() {
    let mut trigger = Trigger::default();
    let len = Waves::new().window_len(320, 180, RATE);
    assert_eq!(len, 2881);
    let span = sweep(RATE);
    // The second harmonic adds a crossing of its own. Taking the last crossing alone would flip between two different shapes.
    let mut reference = None;
    for end in 0..30 {
        let tone: Vec<_> = (0..len)
            .map(|i| {
                let phase = TAU * 137.0 * (i + end * 800) as f32 / RATE;
                0.4 * phase.sin() + 0.5 * (phase * 2.0).sin()
            })
            .collect();
        let start = trigger.start(&tone, span);
        let middle = start + span as f32 / 2.0;
        assert!(sample(&tone, middle).abs() < 0.0001);
        assert!(sample(&tone, middle + 1.0) > 0.0);
        let shape = trigger.previous.unwrap();
        let first = reference.get_or_insert(shape);
        for (&a, &b) in first.iter().zip(&shape) {
            assert!((a - b).abs() < 0.001, "frame {end}, {a} vs {b}");
        }
    }
}

#[test]
fn the_two_channels_share_a_trigger_and_overlap_in_white() {
    let mut visual = Waves::new();
    let mut frame = Frame::new(200, 101);
    let len = visual.window_len(200, 101, RATE);
    let tone: Vec<_> = (0..len)
        .map(|i| 0.6 * (TAU * 100.0 * i as f32 / RATE + 0.5).sin())
        .collect();
    let opposite: Vec<_> = tone.iter().map(|s| -s).collect();
    visual.draw(stereo(&tone, &opposite), STEP, &mut frame);
    let [r, g, b] = frame.get(100, 50);
    assert!(r > 150 && r == g && g == b);
    // A quarter cycle later the two channels are on opposite sides of zero.
    let [r, g, b] = frame.get(125, 20);
    assert!(r > 150 && g == 0 && b == r / 2);
    assert_eq!(frame.get(125, 80), [0, r, b]);

    visual.reset();
    visual.draw(stereo(&tone, &tone), STEP, &mut frame);
    assert!(
        frame
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&[r, g, b, a]| r == g && g == b && a == 255)
    );
    assert_eq!(frame.get(125, 80), [0; 3]);
}

#[test]
fn a_single_sample_survives_a_narrow_screen_and_only_playback_fades_the_glow() {
    let mut visual = Waves::new();
    let mut frame = Frame::new(18, 101);
    let silence = [0.0; 1921];
    let mut impulse = silence;
    impulse[1703] = 1.0;
    visual.draw(stereo(&silence, &impulse), STEP, &mut frame);
    let green = frame.get(13, 0)[1];
    assert!(green > 0);
    assert!(
        frame
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&[r, g, b, _]| r == 0 && b == g / 2)
    );
    frame.take_dirty();
    let quiet = stereo(&silence, &silence);
    visual.draw(quiet, 0.0, &mut frame);
    assert!(frame.take_dirty().is_empty());
    assert_eq!(frame.get(13, 0)[1], green);
    visual.draw(quiet, STEP, &mut frame);
    assert!((1..green).contains(&frame.get(13, 0)[1]));
    for _ in 0..12 {
        visual.draw(quiet, STEP, &mut frame);
    }
    assert!(
        frame
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&p| p == [0, 0, 0, 255])
    );
    frame.take_dirty();
    visual.draw(quiet, STEP, &mut frame);
    assert!(frame.take_dirty().is_empty());
}

#[test]
fn uploads_cover_every_pixel_that_changes_as_a_trace_fades() {
    let mut visual = Waves::new();
    let mut frame = Frame::new(503, 269);
    let len = visual.window_len(frame.width(), frame.height(), RATE);
    let tone: Vec<_> = (0..len)
        .map(|i| (TAU * 247.0 * i as f32 / RATE).sin())
        .collect();
    let silence = vec![0.0; len];
    let mut displayed = frame.clone();
    for i in 0..16 {
        frame.take_dirty();
        let signal = if i < 3 { &tone } else { &silence };
        visual.draw(stereo(signal, &silence), STEP, &mut frame);
        for rect in frame.take_dirty() {
            for y in rect.y..rect.y + rect.height {
                for x in rect.x..rect.x + rect.width {
                    displayed.set(x, y, frame.get(x, y));
                }
            }
        }
        assert!(displayed.pixels() == frame.pixels(), "frame {i}");
    }
}

#[test]
fn a_wave_over_full_scale_leaves_the_picture_without_a_line_along_the_edge() {
    let mut visual = Waves::new();
    let mut frame = Frame::new(200, 101);
    // One cycle a sweep, which rises through zero in the middle.
    let tone: Vec<f32> = (0..4800)
        .map(|i| 3.0 * (std::f32::consts::TAU * 50.0 * i as f32 / 48_000.0).sin())
        .collect();
    visual.draw(stereo(&tone, &tone), STEP, &mut frame);
    // At the crest and the trough the wave is far outside.
    for x in [50, 150] {
        assert!((0..101).all(|y| frame.get(x, y) == [0; 3]), "{x}");
    }
    // Between them it crosses the whole picture.
    for y in 0..101 {
        assert!((80..120).any(|x| frame.get(x, y)[0] > 0), "{y}");
    }
}
