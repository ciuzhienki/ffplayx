use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use super::*;
use crate::engine::payload::{FRAME_KIND_VIDEO, LAYER_MODE_BARS_OPAQUE, LAYER_MODE_RECTS};
use crate::viz::{Bars, Frame, Rdft, Samples};

const QUERY: FrameQuery = FrameQuery {
    width: 320,
    height: 200,
    screen_height: 1080,
    show_video: false,
    prefer_yuv: true,
    hidden: false,
    repaint: false,
    page_ms: None,
    frame_ms: None,
};

/// Records the settings that the host passes on.
struct Spy(Arc<Mutex<Vec<String>>>);

impl Visualizer for Spy {
    fn window_len(&self, width: u32, _height: u32, _sample_rate: f32) -> usize {
        width as usize
    }

    fn draw(&mut self, _samples: Samples<'_>, _elapsed: f64, _frame: &mut Frame) {}

    fn set_reference_height(&mut self, height: Option<u32>) {
        self.0.lock().unwrap().push(format!("height {height:?}"));
    }

    fn set_reference_rate(&mut self, rate: Option<f32>) {
        self.0.lock().unwrap().push(format!("rate {rate:?}"));
    }

    fn reset(&mut self) {}
}

fn tap_with_tone() -> SampleTap {
    let tap = SampleTap::new(48_000);
    for i in 0..4096 {
        let s = (i as f32 * 0.1).sin() * 0.5;
        tap.push_frame(s, s);
    }
    tap
}

/// Asks for the picture rather than for the visuals.
const VIDEO: FrameQuery = FrameQuery {
    show_video: true,
    ..QUERY
};

const HIDDEN: FrameQuery = FrameQuery {
    hidden: true,
    ..VIDEO
};

#[test]
fn only_a_visible_request_renews_the_background_time() {
    let mut host = VisualHost::new();
    assert!(host.request_draw(&VIDEO, 60.0));
    host.origin -= Duration::from_secs(45);
    assert!(host.request_draw(&HIDDEN, 300.0));
    assert!(host.is_watched() && !host.is_seen());
    host.origin -= Duration::from_secs(20);
    assert!(
        !host.picture_awake(),
        "the decoder sleeps even if no request arrives"
    );
    assert!(!host.request_draw(&HIDDEN, 300.0));
    assert!(!host.is_watched());
    assert!(host.request_draw(&VIDEO, 300.0));
    assert!(host.picture_awake() && host.is_watched() && host.is_seen());
}

#[test]
fn the_decoder_sleeps_a_little_after_the_page_turns_to_the_visuals() {
    let mut host = VisualHost::new();
    assert!(host.request_draw(&VIDEO, 600.0));
    assert!(host.request_draw(&QUERY, 600.0));
    host.origin -= Duration::from_secs(2);
    assert!(host.picture_awake() && !host.is_watched());
    host.origin -= Duration::from_secs(2);
    assert!(!host.picture_awake());
    // The next source shows its first picture at once, unless the page may not draw at all.
    host.wake_picture();
    assert!(host.picture_awake());
    host.origin -= Duration::from_secs(600);
    host.wake_picture();
    assert!(!host.picture_awake());
}

#[test]
fn restoring_a_window_repaints_the_paused_picture_and_bars_once() {
    let host = VisualHost::new();
    let tap = tap_with_tone();
    host.set_layer("spectrogram", 0, Box::new(Rdft::new()));
    host.set_layer("bars", 1, Box::new(Bars::new()));
    for ms in [1000.0, 1020.0] {
        host.next_payload(
            FrameQuery {
                page_ms: Some(ms),
                ..QUERY
            },
            true,
            &tap,
        );
    }
    assert_eq!(host.next_payload(QUERY, false, &tap).0, None);
    let query = FrameQuery {
        repaint: true,
        ..QUERY
    };
    let frame = host.next_payload(query, false, &tap).0.unwrap();
    assert_eq!(&frame[..2], &[FRAME_KIND_VISUALS, 2]);
    let offset = 2 + 13 + 16; // The frame, layer, and rectangle headers.
    let pixels = &frame[offset..offset + (QUERY.width * QUERY.height * 4) as usize];
    assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[0] != 0));
    assert_eq!(host.next_payload(QUERY, false, &tap).0, None);
}

#[test]
fn screen_height_propagates_and_bars_use_compact_vector_payload() {
    let host = VisualHost::new();
    let tap = tap_with_tone();
    host.set_layer("spectrogram", 0, Box::new(Rdft::new()));
    host.set_layer("bars", 1, Box::new(Bars::new()));
    host.set_screen_height(1080);
    assert_eq!(host.screen_height(), Some(1080));

    let (first, wait_ms) = host.next_payload(QUERY, true, &tap);
    let first = first.expect("initial");
    assert!(first[0] == FRAME_KIND_VISUALS && first.len() < 4096 && wait_ms > 0);
    // An immediate re-poll inside the 20 ms period skips drawing and asks to wait.
    let (skipped, skip_wait) = host.next_payload(QUERY, true, &tap);
    assert!(skipped.is_none() && skip_wait > 0);
    sleep(Duration::from_millis(25));
    let (drawn, _) = host.next_payload(QUERY, true, &tap);
    let drawn = drawn.expect("frame after 20 ms period");
    assert_eq!((drawn[0], drawn[1]), (FRAME_KIND_VISUALS, 2));
    host.set_next_video_due(Some(1.0 / 24.0));
    let (_, video_wait) = host.next_payload(VIDEO, true, &tap);
    assert!(video_wait >= 25, "expected ~33 ms wait, got {video_wait}");
}

#[test]
fn a_spectrogram_over_bars_sends_its_pixels_with_brightness_as_alpha() {
    let host = VisualHost::new();
    let tap = tap_with_tone();
    host.set_layer("bars", 0, Box::new(Bars::new()));
    host.set_layer("spectrogram", 1, Box::new(Rdft::new()));
    host.next_payload(QUERY, true, &tap);
    sleep(Duration::from_millis(25));
    let (drawn, _) = host.next_payload(QUERY, true, &tap);
    let drawn = drawn.expect("frame after 20 ms period");
    assert_eq!(drawn[1], 2);
    assert_eq!(drawn[3], LAYER_MODE_BARS_OPAQUE);
    // Each bar takes 13 bytes after the 13 of the layer's header.
    let bars = usize::from(u16::from_le_bytes([drawn[13], drawn[14]]));
    let next = 2 + 13 + bars * 13;
    assert_eq!(&drawn[next..next + 2], [1, LAYER_MODE_RECTS]);
    // The rectangle's pixels follow its 16-byte position: a lit pixel is opaque as it was bright, at full brightness.
    let pixels = drawn[next + 13 + 16..].as_chunks::<4>().0;
    assert!(pixels.iter().any(|p| p[3] > 0));
    for p in pixels {
        let brightest = p[..3].iter().copied().max().unwrap();
        assert_eq!(brightest, if p[3] == 0 { 0 } else { 255 }, "{p:?}");
    }
}

/// Publishes a picture of 640 by 480 pixels, whose payload is `payload`.
fn publish(host: &VisualHost, payload: &[u8]) {
    let view = host.view(Shape::SQUARE, (640, 480));
    host.publish_video(view, payload.to_vec());
}

#[test]
fn a_picture_is_drawn_again_only_when_the_page_needs_it() {
    let host = VisualHost::new();
    let tap = SampleTap::new(48_000);
    let lost = FrameQuery {
        repaint: true,
        ..VIDEO
    };
    let needs = |query, playing| {
        assert_eq!(host.next_payload(query, playing, &tap).0, None);
        host.needs_video(&query, playing)
    };
    assert!(!needs(lost, false), "no picture was due yet");

    publish(&host, b"1");
    assert!(host.next_payload(VIDEO, true, &tap).0.is_some());
    assert!(!needs(VIDEO, true) && !needs(VIDEO, false));
    // The canvas lost its picture.
    assert!(needs(lost, true) && host.is_drawing_video());
    assert!(!needs(lost, true), "asked for once");
    publish(&host, b"2");
    assert!(!host.is_drawing_video());
    assert!(host.next_payload(lost, true, &tap).0.is_some());

    // Another size: the next frame brings it while the video plays.
    let smaller = FrameQuery {
        width: 160,
        height: 100,
        ..VIDEO
    };
    assert!(!needs(smaller, true));
    assert!(needs(smaller, false));
    publish(&host, b"3");
    assert!(host.next_payload(smaller, false, &tap).0.is_some());
    assert!(!needs(smaller, false));

    // Playback went on while the page showed something else.
    publish(&host, b"4");
    host.pass_over_video();
    assert!(!host.needs_video(&QUERY, true));
    assert!(needs(smaller, true), "an old picture is not shown");
    host.pass_over_video();
    assert!(host.is_drawing_video(), "the page goes on waiting");
    host.clear_video();
    assert!(!needs(lost, false));
}

#[test]
fn each_video_picture_is_sent_once() {
    let host = VisualHost::new();
    let tap = SampleTap::new(48_000);
    let video = FrameQuery {
        prefer_yuv: false,
        ..VIDEO
    };
    assert_eq!(host.next_payload(video, true, &tap), (None, 0));
    assert!(host.wants_video() && !host.prefer_yuv());
    assert_eq!(host.target_video_size(), (320, 200));

    publish(&host, &[FRAME_KIND_VIDEO, 1]);
    let (picture, _) = host.next_payload(video, false, &tap);
    assert_eq!(picture, Some(vec![FRAME_KIND_VIDEO, 1]));
    assert_eq!(host.next_payload(video, false, &tap).0, None);

    publish(&host, &[FRAME_KIND_VIDEO, 2]);
    host.clear_video();
    assert_eq!(host.next_payload(video, false, &tap).0, None);

    // What the visuals ask for leaves the picture as it is.
    let visuals = FrameQuery { width: 9, ..QUERY };
    host.next_payload(visuals, false, &tap);
    assert!(!host.wants_video() && !host.prefer_yuv());
    assert_eq!(host.target_video_size(), (320, 200));

    // Paused playback has no next picture to wait for.
    host.set_next_video_due(Some(1.0));
    assert_eq!(host.next_payload(video, false, &tap).1, 0);
    host.set_next_video_due(Some(f64::NAN));
    assert_eq!(host.next_payload(video, true, &tap).1, 0);
}

#[test]
fn video_bounds_stay_within_a_sane_range() {
    let host = VisualHost::new();
    let tap = SampleTap::new(48_000);
    let tiny = FrameQuery {
        width: 1,
        height: 1,
        ..VIDEO
    };
    host.next_payload(tiny, false, &tap);
    assert_eq!(host.target_video_size(), (64, 64));
    let huge = FrameQuery {
        width: 10_000,
        height: 10_000,
        ..tiny
    };
    host.next_payload(huge, false, &tap);
    assert_eq!(host.target_video_size(), (3840, 2160));
}

#[test]
fn layers_are_replaced_listed_and_removed_in_order() {
    let host = VisualHost::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    host.set_screen_height(900);
    host.set_layer("top", 2, Box::new(Spy(log.clone())));
    host.set_layer("bottom", 1, Box::new(Spy(log.clone())));
    host.set_layer("top", 3, Box::new(Spy(log.clone())));
    assert!(host.has_layer("top") && host.has_layer("bottom"));

    host.next_payload(QUERY, false, &SampleTap::new(48_000));
    let stats = host.layer_stats(48_000.0);
    let keys: Vec<_> = stats.iter().map(|s| (s.key.as_str(), s.window)).collect();
    assert_eq!(keys, [("bottom", 320), ("top", 320)]);

    log.lock().unwrap().clear();
    host.set_screen_height(1080);
    host.set_screen_height(0);
    host.set_screen_height(720);
    host.set_reference_rate(Some(44_100.0));
    let calls = log.lock().unwrap().clone();
    assert_eq!(
        calls,
        [
            "height Some(720)",
            "height Some(720)",
            "rate Some(44100.0)",
            "rate Some(44100.0)"
        ]
    );

    host.remove_layer("top");
    assert!(!host.has_layer("top"));
    assert_eq!(host.layer_stats(48_000.0).len(), 1);
}

#[test]
fn paused_layers_clear_once_and_restart_clears_again() {
    let host = VisualHost::new();
    let tap = SampleTap::new(48_000);
    host.set_layer("spectrogram", 0, Box::new(Rdft::new()));
    let (cleared, wait_ms) = host.next_payload(QUERY, false, &tap);
    let cleared = cleared.expect("a new layer clears its canvas");
    assert_eq!(
        (cleared[1], cleared[3], cleared[12]),
        (1, LAYER_MODE_RECTS, 1)
    );
    assert_eq!(wait_ms, 0);
    assert_eq!(host.next_payload(QUERY, false, &tap), (None, 0));

    host.restart_layers();
    assert!(host.next_payload(QUERY, false, &tap).0.is_some());
    // A hidden canvas has nothing to draw, yet clears what it showed.
    let hidden = FrameQuery {
        width: 0,
        height: 0,
        ..QUERY
    };
    assert!(host.next_payload(hidden, false, &tap).0.is_some());
}

#[test]
fn draws_step_by_the_clock_of_the_page_where_it_says() {
    let start = Instant::now();
    let later = start + Duration::from_millis(17);
    assert_eq!(Tick::Page(1016.5).since(Tick::Page(1000.0)), Some(0.0165));
    assert_eq!(
        Tick::Arrival(later).since(Tick::Arrival(start)),
        Some(0.017)
    );
    // A frame of the same time, or a switch of clocks, does not step.
    assert_eq!(Tick::Page(1000.0).since(Tick::Page(1000.0)), None);
    assert_eq!(Tick::Page(1000.0).since(Tick::Arrival(start)), None);
    assert_eq!(Tick::Arrival(later).since(Tick::Page(1000.0)), None);
}

/// Records the seconds that each draw advances.
struct Steps(Arc<Mutex<Vec<f64>>>);

impl Visualizer for Steps {
    fn window_len(&self, width: u32, _height: u32, _sample_rate: f32) -> usize {
        width as usize
    }

    fn draw(&mut self, _samples: Samples<'_>, elapsed: f64, _frame: &mut Frame) {
        self.0.lock().unwrap().push(elapsed);
    }

    fn reset(&mut self) {}
}

#[test]
fn the_page_clock_steps_the_draws_however_soon_the_requests_come() {
    let host = VisualHost::new();
    let tap = tap_with_tone();
    let steps = Arc::new(Mutex::new(Vec::new()));
    host.set_layer("steps", 0, Box::new(Steps(steps.clone())));
    // Requests that come at once, for animation frames a period apart, each draw a period on.
    for ms in [1000.0, 1020.0, 1040.0, 1060.0] {
        let query = FrameQuery {
            page_ms: Some(ms),
            ..QUERY
        };
        host.next_payload(query, true, &tap);
    }
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert!(steps.iter().all(|s| (s - 0.02).abs() < 1e-9), "{steps:?}");
}

#[test]
fn after_a_pause_the_columns_wait_for_the_sound() {
    let host = VisualHost::new();
    let tap = tap_with_tone();
    let steps = Arc::new(Mutex::new(Vec::new()));
    host.set_layer("steps", 0, Box::new(Steps(steps.clone())));
    let ask = |ms: f64, playing| {
        let query = FrameQuery {
            page_ms: Some(ms),
            ..QUERY
        };
        host.next_payload(query, playing, &tap);
        steps.lock().unwrap().len()
    };
    ask(1000.0, true);
    assert_eq!(ask(1020.0, true), 1);
    ask(1040.0, false);
    // The device has yet to take more sound.
    assert_eq!([2000.0, 2020.0, 2040.0].map(|ms| ask(ms, true)), [1; 3]);
    tap.push_frame(0.5, 0.5);
    assert_eq!([2060.0, 2080.0, 2100.0].map(|ms| ask(ms, true)), [1, 2, 3]);
}

#[test]
fn columns_lock_to_the_frame_of_the_display_for_every_layer() {
    let host = VisualHost::new();
    let tap = tap_with_tone();
    let first = Arc::new(Mutex::new(Vec::new()));
    host.set_layer("first", 0, Box::new(Steps(first.clone())));
    let frame = 1000.0 / 60.0;
    let ask = |i: u32| {
        let query = FrameQuery {
            page_ms: Some(1000.0 + f64::from(i) * frame),
            frame_ms: Some(frame),
            ..QUERY
        };
        host.next_payload(query, true, &tap);
    };
    for i in 0..4 {
        ask(i);
    }
    // A layer added later takes the period too.
    let later = Arc::new(Mutex::new(Vec::new()));
    host.set_layer("later", 1, Box::new(Steps(later.clone())));
    for i in 4..8 {
        ask(i);
    }
    let period = frame / 1000.0;
    let first = first.lock().unwrap().clone();
    let later = later.lock().unwrap().clone();
    assert!(first.len() >= 5, "a column each frame: {first:?}");
    assert!(!later.is_empty(), "{later:?}");
    for step in first.iter().chain(&later) {
        assert!((step - period).abs() < 1e-9, "{first:?} {later:?}");
    }
    assert_eq!(host.column(), (period, Some(1)));
}
