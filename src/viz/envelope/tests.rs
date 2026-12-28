use super::*;

fn input<'a>(left: &'a [f32], right: &'a [f32]) -> Samples<'a> {
    Samples {
        left,
        right,
        sample_rate: 48_000.0,
    }
}

fn brightness(frame: &Frame, x: u32, y: u32) -> u8 {
    frame.get(x, y).into_iter().max().unwrap()
}

#[test]
fn the_left_channel_draws_above_the_middle_and_the_right_below() {
    let mut visual = Envelope::new();
    let mut frame = Frame::new(200, 201);
    let len = visual.window_len(200, 201, 48_000.0);
    // One period of 20 ms, and an RMS window of 30 ms behind its only column.
    assert_eq!(len, 1440);
    let mut left = vec![0.0; len];
    left[len - 360..].fill(-1.0);
    let right = vec![0.25; len];
    visual.draw(input(&left, &right), 0.02, &mut frame);
    // Full scale fills the half up to the edge. Left peaks there, with an RMS of 0.5. Right is steady.
    let at = |y| brightness(&frame, 0, y);
    assert!(at(0) >= at(1) && at(1) > 0);
    // The line along the band, the edge of the band, the waveform, and the band, which darkens toward the middle.
    assert!(at(50) > at(57) && at(57) > at(90) && at(57) > at(2) && at(2) > at(40));
    assert!(at(40) > 0);
    let [r, g, b] = frame.get(0, 125);
    assert!(g > r && g > b && g > 190, "{:?}", [r, g, b]);
    assert_eq!(frame.get(0, 131), [0; 3]);
    for y in 0..100 {
        assert!(frame.get(0, y)[0] >= frame.get(0, y)[1]);
        assert!(frame.get(0, 200 - y)[1] >= frame.get(0, 200 - y)[0]);
    }
    assert_eq!(frame.get(1, 100), [0; 3]);
}

#[test]
fn the_peak_follows_the_samples_with_nothing_held_up_to_the_edge_of_the_picture() {
    let visual = Envelope::new();
    let timing = visual.timing(1920, 48_000.0);
    let peak = |channel: &[f32]| measure(channel, &timing).peak;
    assert_eq!(peak(&[0.0, -0.8]), 0.8);
    // The hit has left the samples of this column, but not yet the longer window of the RMS.
    let mut ended = [0.8; 1440];
    ended[1440 - timing.peak..].fill(0.0);
    let level = measure(&ended, &timing);
    assert_eq!(level.peak, 0.0);
    assert!(level.rms > 0.7);
    // Levels over full scale stay as they are.
    assert_eq!(peak(&[3.0]), 3.0);
    let broken = measure(&[f32::NAN, f32::INFINITY], &timing);
    assert_eq!((broken.peak, broken.rms), (0.0, 0.0));
}

#[test]
fn pause_keeps_the_strip_and_reset_drops_its_last_stroke() {
    let mut visual = Envelope::new();
    let mut frame = Frame::new(1, 80);
    let signal = [1.0; 1440];
    let silent = [0.0; 1440];
    visual.draw(input(&signal, &signal), 0.02, &mut frame);
    assert_ne!(frame.get(0, 40), [0; 3]);
    frame.take_dirty();
    visual.draw(input(&silent, &silent), 0.0, &mut frame);
    assert!(frame.take_dirty().is_empty());
    assert_ne!(frame.get(0, 40), [0; 3]);
    visual.reset();
    visual.draw(input(&[], &[]), 0.02, &mut frame);
    assert!((0..80).all(|y| frame.get(0, y) == [0; 3]));
}

#[test]
fn the_oldest_sample_of_a_period_survives_rounding_and_narrow_windows() {
    for width in [1, 301, 960, 1920] {
        let mut visual = Envelope::new();
        visual.set_period(1.0 / 60.0);
        let mut frame = Frame::new(width, 201);
        let len = visual.window_len(width, 201, 44_100.0);
        let mut channel = vec![0.0; len];
        channel[len - 735] = 1.0;
        visual.draw(
            Samples {
                left: &channel,
                right: &channel,
                sample_rate: 44_100.0,
            },
            1.0 / 60.0,
            &mut frame,
        );
        for y in [1, 199] {
            assert!(brightness(&frame, 0, y) > 100, "{width}");
        }
    }
}
