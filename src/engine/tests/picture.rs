//! What the page gets of a picture: its shape, and the frame of now however long nobody asked for one.

use super::*;

/// Asks for the visuals, which show in place of the picture.
const VISUALS: FrameQuery = FrameQuery {
    show_video: false,
    ..PICTURE
};

/// Returns the width and height that a payload gives.
fn size(payload: &[u8]) -> (u32, u32) {
    let at = |i: usize| u32::from_le_bytes(payload[i..i + 4].try_into().unwrap());
    (at(1), at(5))
}

#[test]
fn a_video_taken_upright_shows_upright() {
    let media = TestMedia::new("engine-turned");
    let path = media.turned_video("turned.mp4", 90);
    let (engine, seq) = open(&path);
    // Its 64 by 48 pixels are 128 by 48 seen, before the turn.
    assert_eq!(engine.snapshot().video_size, Some((48, 128)));
    let large = FrameQuery {
        width: 1000,
        height: 1000,
        ..PICTURE
    };
    // The page turns the planes itself, by three quarters clockwise.
    let planes = wait_for_payload(&engine, large, FRAME_KIND_VIDEO_YUV);
    assert_eq!((size(&planes), planes[9] >> 2), ((128, 48), 3));

    // FFmpeg itself, asked for the first frame, puts the white quarter where the turn takes it.
    let frame = media.path("frame.gray");
    let args = ["-i", path.to_str().unwrap(), "-frames:v", "1"];
    let output = [
        "-f",
        "rawvideo",
        "-pix_fmt",
        "gray",
        frame.to_str().unwrap(),
    ];
    test_media::ffmpeg(&[args.as_slice(), &output].concat());
    let gray = std::fs::read(frame).unwrap();
    // The brightness in the middle of each quarter of a picture, whose pixels take `bytes` each.
    let quarters = |pixels: &[u8], (w, h): (u32, u32), bytes: usize| {
        let at = |x: u32, y: u32| pixels[(y * w + x) as usize * bytes] > 128;
        [
            at(w / 4, h / 4),
            at(w * 3 / 4, h / 4),
            at(w / 4, h * 3 / 4),
            at(w * 3 / 4, h * 3 / 4),
        ]
    };
    let wanted = quarters(&gray, (48, 64), 1);
    assert_eq!(wanted, [false, false, true, false]);

    let rgba = FrameQuery {
        prefer_yuv: false,
        ..large
    };
    let picture = wait_for_payload(&engine, rgba, FRAME_KIND_VIDEO);
    assert_eq!(size(&picture), (48, 128));
    assert_eq!(quarters(&picture[VIDEO_HEADER..], (48, 128), 4), wanted);

    let bmp = engine.preview_bmp(seq, 0.0).unwrap();
    let side = |i: usize| i32::from_le_bytes(bmp[i..i + 4].try_into().unwrap());
    assert_eq!((side(18), side(22)), (47, -126));
    assert_eq!(quarters(&bmp[54..], (47, 126), 4), wanted);
}

#[test]
fn the_picture_of_now_returns_after_the_decoder_slept() {
    let media = TestMedia::new("engine-asleep");
    let (engine, _) = open(&media.gray_ramp("ramp.mkv", 8));
    next_picture(&engine);
    // The page falls silent, and the time for which it may draw runs out.
    engine.visuals.request_draw(&PICTURE, 0.01);
    let asleep = wait_until(&engine, "the sound plays on", |s| s.position > 1.5);
    assert_eq!(asleep.video_queue_len, 0, "nothing is decoded");
    assert_eq!(asleep.frames_dropped, 0, "nor is anything late");
    let first = gray_time(&next_picture(&engine));
    let snap = engine.snapshot();
    assert_near(first, snap.position);
    assert_eq!(snap.frames_dropped, 0);

    // It returns while paused, too.
    engine.visuals.request_draw(&PICTURE, 0.01);
    wait_until(&engine, "the sound plays on", |s| s.position > 3.5);
    engine.pause();
    settle(&engine);
    assert_near(
        gray_time(&next_picture(&engine)),
        engine.snapshot().position,
    );
}

#[test]
fn turning_back_from_the_visuals_shows_the_picture_of_now() {
    let media = TestMedia::new("engine-turn-back");
    let (engine, _) = open(&media.gray_ramp("ramp.mkv", 8));
    next_picture(&engine);
    // Long enough to pass over pictures, and for the decoder to fall asleep.
    for until in [1.5, 5.5] {
        wait_until(&engine, "the sound plays on", |s| {
            engine.next_frame(VISUALS);
            s.position > until
        });
        assert_near(
            gray_time(&next_picture(&engine)),
            engine.snapshot().position,
        );
    }
}

#[test]
fn a_paused_picture_is_drawn_again_as_it_was() {
    let media = TestMedia::new("engine-redraw");
    let (engine, _) = open(&media.gray_ramp("ramp.mkv", 3));
    next_picture(&engine);
    wait_until(&engine, "it plays", |s| s.position > 0.5);
    engine.pause();
    settle(&engine);
    let shown = next_picture(&engine);
    assert_near(gray_time(&shown), engine.snapshot().position);
    // A canvas that lost its picture gets the same frame, and so does one of another kind.
    assert_eq!(gray_time(&next_repaint(&engine)), gray_time(&shown));
    let rgba = FrameQuery {
        prefer_yuv: false,
        ..PICTURE
    };
    let pixels = wait_for_payload(&engine, rgba, FRAME_KIND_VIDEO);
    let gray = f64::from(shown[VIDEO_HEADER] - 16) * 255.0 / 219.0;
    assert!(
        (f64::from(pixels[VIDEO_HEADER]) - gray).abs() < 2.0,
        "{gray}"
    );
    assert_eq!(gray_time(&next_picture(&engine)), gray_time(&shown));
    assert_eq!(engine.next_frame(PICTURE).0, Some(vec![FRAME_KIND_IDLE]));
}

#[test]
fn a_video_paused_before_it_starts_shows_its_first_picture() {
    let media = TestMedia::new("engine-paused-start");
    let path = media.gray_ramp("ramp.mkv", 2);
    let engine = Engine::start().unwrap();
    engine.set_muted(true);
    engine.load(path.to_string_lossy().into_owned());
    engine.pause();
    settle(&engine);
    assert_eq!(gray_time(&next_picture(&engine)), 0.0);
    assert_eq!(engine.snapshot().position, 0.0);
    assert_eq!(engine.next_frame(PICTURE).0, Some(vec![FRAME_KIND_IDLE]));
}

fn next_repaint(engine: &Engine) -> Vec<u8> {
    let query = FrameQuery {
        repaint: true,
        ..PICTURE
    };
    wait_for_payload(engine, query, FRAME_KIND_VIDEO_YUV)
}
