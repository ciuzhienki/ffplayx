//! Exact and fast seeks, on a video with a key frame each 2 s.

use super::*;

/// Waits for playback to leave `from` once the commands are handled, and returns where it went.
fn moved_from(engine: &Engine, from: f64) -> f64 {
    settle(engine);
    wait_until(engine, "playback moves", |s| {
        (s.position - from).abs() > 1e-3
    })
    .position
}

/// Returns the earliest position of `engine` over the `ms` milliseconds after it handles the commands sent to it.
fn earliest_over(engine: &Engine, ms: u64) -> f64 {
    settle(engine);
    let end = Instant::now() + Duration::from_millis(ms);
    let mut earliest = f64::INFINITY;
    while Instant::now() < end {
        earliest = earliest.min(engine.snapshot().position);
        std::thread::sleep(Duration::from_millis(5));
    }
    earliest
}

#[test]
fn an_exact_seek_plays_from_the_target_rather_than_its_key_frame() {
    let media = TestMedia::new("engine-exact-seek");
    let (engine, _) = open(&media.keyed_video("keyed.mkv", false));
    engine.seek(3.5);
    let earliest = earliest_over(&engine, 400);
    assert!(earliest >= 3.5 - 1e-6, "went back to {earliest}");
    assert!(moved_from(&engine, 3.5) > 3.5);
}

#[test]
fn playing_after_a_paused_seek_starts_at_the_target() {
    let media = TestMedia::new("engine-paused-seek");
    let (engine, _) = open(&media.keyed_video("keyed.mkv", false));
    engine.next_frame(PICTURE);
    engine.pause();
    // The picture at the target shows while paused.
    engine.seek(3.5);
    next_picture(&engine);
    engine.play();
    let earliest = earliest_over(&engine, 400);
    assert!(earliest >= 3.5 - 1e-6, "went back to {earliest}");
    wait_until(&engine, "the video ends", |s| s.ended);
}

#[test]
fn a_fast_seek_lands_on_a_key_frame_on_its_side_of_playback() {
    let media = TestMedia::new("engine-fast-seek");
    let (engine, _) = open(&media.keyed_video("keyed.mkv", false));
    // Forward from near 0 s to 1.5 s: the key frame at 2 s, not the one at 0 s.
    engine.seek_fast(1.5);
    let landed = moved_from(&engine, 1.5);
    assert!((1.9..2.5).contains(&landed), "landed at {landed}");

    // Back from 4.5 s to 3 s: the key frame at 2 s, not the one at 4 s.
    engine.seek(4.5);
    wait_until(&engine, "the exact seek plays", |s| s.position > 4.5);
    engine.seek_fast(3.0);
    let landed = moved_from(&engine, 3.0);
    assert!((1.9..2.5).contains(&landed), "landed at {landed}");

    // From 4.5 s, no key frame lies ahead, so FFmpeg refuses the fast seek, which is exact instead.
    engine.seek(4.5);
    wait_until(&engine, "the exact seek plays", |s| s.position > 4.5);
    engine.seek_fast(5.5);
    let earliest = earliest_over(&engine, 200);
    assert!(earliest >= 5.5 - 1e-6, "went back to {earliest}");
}

#[test]
fn a_fast_seek_is_exact_without_a_picture_or_while_paused() {
    let media = TestMedia::new("engine-fast-exact");
    let tone = media.tone("tone.wav", 4.0);
    let (engine, _) = open(&tone);
    engine.seek_fast(1.234);
    let earliest = earliest_over(&engine, 200);
    assert!(earliest >= 1.234 - 1e-6, "went back to {earliest}");

    let (engine, _) = open(&media.keyed_video("keyed.mkv", false));
    engine.pause();
    engine.seek_fast(3.5);
    wait_until(&engine, "the paused seek lands", |s| {
        s.paused && s.position == 3.5
    });
    engine.play();
    let earliest = earliest_over(&engine, 300);
    assert!(earliest >= 3.5 - 1e-6, "went back to {earliest}");
}

#[test]
fn a_video_without_sound_plays_from_the_target() {
    let media = TestMedia::new("engine-silent-seek");
    let (engine, _) = open(&media.keyed_video("silent.mkv", true));
    engine.next_frame(PICTURE);
    engine.seek(3.5);
    let earliest = earliest_over(&engine, 300);
    assert!(earliest >= 3.5 - 1e-6, "went back to {earliest}");
    wait_until(&engine, "the video plays on", |s| s.position > 4.0);
}

#[test]
fn an_exact_seek_to_the_end_ends_the_source() {
    let media = TestMedia::new("engine-seek-end");
    let (engine, _) = open(&media.keyed_video("keyed.mkv", false));
    let duration = engine.snapshot().duration;
    engine.seek(duration);
    wait_until(&engine, "the video ends", |s| s.ended);
}

#[test]
fn a_paused_seek_far_from_its_key_frame_shows_the_frame_there() {
    let media = TestMedia::new("engine-long-seek");
    let (engine, _) = open(&media.gray_ramp("ramp.mkv", 8));
    engine.next_frame(PICTURE);
    engine.pause();
    settle(&engine);
    // The first picture, which the pause had drawn, may still wait for the page.
    engine.seek(7.0);
    settle(&engine);
    let mut time = gray_time(&next_picture(&engine));
    if time < 1.0 {
        time = gray_time(&next_picture(&engine));
    }
    assert_near(time, 7.0);
}

#[test]
fn a_source_whose_timestamps_start_later_plays_from_zero() {
    let media = TestMedia::new("engine-late-start");
    let (engine, _) = open(&media.gray_ramp_from("late.mkv", 3, 90));
    let first = engine.snapshot();
    assert_near(first.position, 0.0);
    assert!((first.contents.info.start - 90.0).abs() < 0.1);
    assert_near(
        gray_time(&next_picture(&engine)),
        engine.snapshot().position,
    );
    engine.pause();
    engine.seek(2.0);
    settle(&engine);
    assert_near(engine.snapshot().position, 2.0);
    assert_near(gray_time(&next_picture(&engine)), 2.0);
    engine.play();
    let end = wait_until(&engine, "the video ends", |s| s.ended).position;
    assert_near(end, 3.0);
}
