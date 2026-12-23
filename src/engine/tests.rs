use super::payload::VIDEO_HEADER;
use super::*;
use crate::viz::Rdft;
use std::time::{Duration, Instant};

use test_media::TestMedia;

mod picture;
mod seek;

/// Asks for the picture, as the stage does.
const PICTURE: FrameQuery = FrameQuery {
    width: 64,
    height: 48,
    screen_height: 1080,
    show_video: true,
    prefer_yuv: true,
    hidden: false,
    repaint: false,
    page_ms: None,
    frame_ms: None,
};

/// Writes a 1-second 44.1 kHz stereo WAV with a 1 kHz tone on the left channel.
fn write_test_wav(path: &std::path::Path) {
    let rate = 44_100u32;
    let frames = rate as usize;
    let mut pcm = Vec::with_capacity(frames * 4);
    for i in 0..frames {
        let phase = 2.0 * std::f32::consts::PI * 1000.0 * (i as f32) / (rate as f32);
        let l = (phase.sin() * 20_000.0) as i16;
        let r = 0i16;
        pcm.extend_from_slice(&l.to_le_bytes());
        pcm.extend_from_slice(&r.to_le_bytes());
    }
    let mut body = b"WAVE".to_vec();
    body.extend(b"fmt ");
    body.extend(16u32.to_le_bytes());
    body.extend(1u16.to_le_bytes());
    body.extend(2u16.to_le_bytes());
    body.extend(rate.to_le_bytes());
    body.extend((rate * 4).to_le_bytes());
    body.extend(4u16.to_le_bytes());
    body.extend(16u16.to_le_bytes());
    body.extend(b"data");
    body.extend((pcm.len() as u32).to_le_bytes());
    body.extend(pcm);
    let mut file = b"RIFF".to_vec();
    file.extend((body.len() as u32).to_le_bytes());
    file.extend(body);
    std::fs::write(path, file).unwrap();
}

#[test]
fn decodes_audio_renders_spectrogram_and_probes_metadata() {
    let path = std::env::temp_dir().join(format!("ffplayx-engine-test-{}.wav", std::process::id()));
    write_test_wav(&path);

    let probed = meta::probe(&path).expect("probe wav");
    assert_eq!(probed.sample_rate, Some(44_100));
    assert_eq!(probed.channels, Some(2));
    assert!(probed.duration.is_some_and(|d| (d - 1.0).abs() < 0.05));

    let engine = Engine::start().expect("start engine");
    engine.set_muted(true);
    engine.set_layer("spectrogram", 0, Box::new(Rdft::new()));
    let seq = engine.load(path.to_string_lossy().into_owned());

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut ready = false;
    while Instant::now() < deadline {
        let snap = engine.snapshot();
        if snap.track_seq == seq && snap.ready {
            ready = true;
            assert!(!snap.has_picture);
            assert!((snap.duration - 1.0).abs() < 0.05);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ready, "engine did not become ready in time");

    engine.set_speed(1.5);
    std::thread::sleep(Duration::from_millis(80));
    let (payload, _) = engine.next_frame(FrameQuery {
        width: 120,
        height: 64,
        screen_height: 720,
        prefer_yuv: true,
        ..FrameQuery::default()
    });
    assert!(
        payload
            .as_ref()
            .is_some_and(|p| p.first() == Some(&FRAME_KIND_VISUALS)),
        "expected visual frame payload"
    );

    engine.seek(0.2);
    engine.pause();
    engine.stop();
    drop(engine);
    std::fs::remove_file(&path).or_note("remove the test file");
}

const CLIP_SUBTITLES: usize = 3;

/// Waits up to 10 s for the snapshot of `engine` to pass `done`.
fn wait_until(engine: &Engine, what: &str, done: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snap = engine.snapshot();
        if done(&snap) {
            return snap;
        }
        assert!(Instant::now() < deadline, "{what}: {snap:#?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits up to 10 s for a payload of `kind` from `engine`.
fn wait_for_payload(engine: &Engine, query: FrameQuery, kind: u8) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let (Some(payload), _) = engine.next_frame(query)
            && payload.first() == Some(&kind)
        {
            return payload;
        }
        assert!(Instant::now() < deadline, "no payload of kind {kind}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits for the next picture of `engine`, in planes.
fn next_picture(engine: &Engine) -> Vec<u8> {
    wait_for_payload(engine, PICTURE, FRAME_KIND_VIDEO_YUV)
}

/// Returns the time that the gray of a picture tells in a video of [`TestMedia::gray_ramp`].
fn gray_time(picture: &[u8]) -> f64 {
    (f64::from(picture[VIDEO_HEADER]) - f64::from(TestMedia::GRAY)) / 25.0
}

/// Waits for `engine` to handle the commands sent to it.
fn settle(engine: &Engine) {
    wait_until(engine, "the commands are handled", |s| engine.caught_up(s));
}

/// Checks that `time` is `wanted` within a few frames, which their grays and a busy computer stray.
#[track_caller]
fn assert_near(time: f64, wanted: f64) {
    assert!((time - wanted).abs() < 0.2, "{time} is not near {wanted}");
}

#[test]
fn a_pending_load_keeps_the_frame_loop_awake() {
    let engine = Engine::start().unwrap();
    let query = FrameQuery::default();
    assert_eq!(engine.next_frame(query).0, Some(vec![FRAME_KIND_IDLE]));
    // The idle snapshot stays in place while the server has yet to answer.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    engine.load(format!("http://{}/tone.wav", server.local_addr().unwrap()));
    assert_eq!(engine.next_frame(query).0, None);
    engine.stop();
    drop(server);
    wait_until(&engine, "the load stops", |s| engine.caught_up(s));
    assert_eq!(engine.next_frame(query).0, Some(vec![FRAME_KIND_IDLE]));
}

#[test]
fn the_video_queue_drains_while_drawing_sleeps_and_the_picture_returns() {
    let media = TestMedia::new("engine-background");
    let (engine, _) = open_clip(&media);
    next_picture(&engine);
    engine.visuals.request_draw(&PICTURE, 0.01);
    wait_until(&engine, "the sound plays on", |s| s.position > 0.6);
    let hidden = FrameQuery {
        hidden: true,
        ..PICTURE
    };
    assert_eq!(engine.next_frame(hidden).0, Some(vec![FRAME_KIND_IDLE]));
    assert!(!engine.visuals.picture_awake());
    assert!(engine.is_playing());
    engine.pause();
    wait_until(&engine, "paused in the background", |s| {
        s.paused && engine.caught_up(s)
    });
    // The frame at the pause.
    next_picture(&engine);
    assert_eq!(engine.next_frame(PICTURE).0, Some(vec![FRAME_KIND_IDLE]));
    engine.play();
    next_picture(&engine);
    assert!(engine.visuals.picture_awake());
    engine.visuals.request_draw(&PICTURE, 0.01);
    wait_until(&engine, "the clip ends", |s| s.ended);
    next_picture(&engine);
}

/// Starts a muted engine with the test clip of `media` loaded, and returns it with its sequence id.
fn open_clip(media: &TestMedia) -> (Engine, u64) {
    open(&media.clip("clip.mkv"))
}

/// Starts a muted engine with `path` loaded, which plays, and returns it with its sequence id.
fn open(path: &std::path::Path) -> (Engine, u64) {
    let engine = Engine::start().expect("start engine");
    engine.set_muted(true);
    let seq = engine.load(path.to_string_lossy().into_owned());
    wait_until(&engine, "source ready", |s| s.track_seq == seq && s.ready);
    (engine, seq)
}

#[test]
fn a_clip_tells_its_picture_streams_and_chapters() {
    let media = TestMedia::new("engine-contents");
    let (engine, seq) = open_clip(&media);
    let snap = engine.snapshot();
    assert!(snap.has_picture);
    assert_eq!(snap.video_size, Some((64, 48)));
    assert!(snap.frame_step.is_some_and(|s| (s - 0.1).abs() < 1e-6));
    assert!((snap.duration - 2.0).abs() < 0.1, "{}", snap.duration);

    let contents = &snap.contents;
    let audio: Vec<_> = contents
        .audio
        .iter()
        .map(|t| (t.stream_index, t.label.as_str()))
        .collect();
    assert_eq!(audio, [(1, "eng"), (2, "ger")]);
    let subtitles: Vec<_> = contents
        .subtitles
        .iter()
        .map(|t| (t.stream_index, t.label.as_str()))
        .collect();
    assert_eq!(subtitles, [(CLIP_SUBTITLES, "eng")]);
    let chapters: Vec<_> = contents
        .chapters
        .iter()
        .map(|c| (c.start, c.title.as_str()))
        .collect();
    assert_eq!(chapters, [(0.0, "One"), (1.0, "Two")]);
    assert!(
        contents.info.format.contains("matroska"),
        "{}",
        contents.info.format
    );
    assert_eq!(
        contents.info.streams.len(),
        4,
        "{:?}",
        contents.info.streams
    );

    let bmp = engine.preview_bmp(seq, 1.0).expect("preview");
    assert_eq!(&bmp[..2], b"BM");
    assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 64);
    assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -48);
    assert_eq!(bmp.len(), 54 + 64 * 48 * 4);
    assert!(
        engine.preview_bmp(seq + 1, 1.0).is_none(),
        "a preview of another load"
    );
}

#[test]
fn a_playing_clip_sends_pictures_shows_subtitles_and_ends() {
    let media = TestMedia::new("engine-play");
    let (engine, _) = open_clip(&media);
    engine.play();
    assert_eq!(next_picture(&engine).len(), VIDEO_HEADER + 64 * 48 * 3 / 2);
    let snap = wait_until(&engine, "subtitles show", |s| {
        s.active_cues
            .contains(&(CLIP_SUBTITLES, "Hello".to_string()))
    });
    assert!((0.4..1.6).contains(&snap.position), "{}", snap.position);

    // Without WebGL, the picture comes in RGBA.
    let rgba = FrameQuery {
        prefer_yuv: false,
        ..PICTURE
    };
    let picture = wait_for_payload(&engine, rgba, FRAME_KIND_VIDEO);
    assert_eq!(picture.len(), VIDEO_HEADER + 64 * 48 * 4);
    wait_until(&engine, "clip ends", |s| s.ended);
}

#[test]
fn subtitles_read_ahead_of_playback_for_an_early_delay() {
    let media = TestMedia::new("engine-delay");
    let (engine, _) = open_clip(&media);
    // The cue at 0.5 s shows from 0.1 s, before playback reads it.
    engine.set_subtitle_delay(-0.4);
    engine.play();
    let snap = wait_until(&engine, "early subtitles show", |s| {
        s.active_cues
            .contains(&(CLIP_SUBTITLES, "Hello".to_string()))
    });
    assert!(snap.position < 0.5, "{}", snap.position);
    wait_until(&engine, "early subtitles hide", |s| {
        s.position > 1.2 && s.active_cues.is_empty()
    });
    engine.set_subtitle_delay(0.0);
}

#[test]
fn another_audio_track_speed_seek_and_pause_apply() {
    let media = TestMedia::new("engine-controls");
    let (engine, _) = open_clip(&media);
    engine.set_volume(0.5);
    engine.play();
    wait_until(&engine, "first track plays", |s| {
        s.audio_stream == Some(1) && !s.paused
    });
    engine.select_audio(2);
    wait_until(&engine, "second track plays", |s| s.audio_stream == Some(2));
    engine.set_speed(2.0);
    engine.seek(1.0);
    wait_until(&engine, "seek lands", |s| s.position >= 1.0);
    engine.pause();
    let paused = wait_until(&engine, "pause", |s| s.paused);
    std::thread::sleep(Duration::from_millis(200));
    assert!((engine.snapshot().position - paused.position).abs() < 0.05);
    engine.stop();
    wait_until(&engine, "stop", |s| !s.ready);
}

#[test]
fn a_picture_longer_than_its_sound_plays_to_its_end() {
    let media = TestMedia::new("engine-short-sound");
    let (engine, _) = open(&media.short_sound("short.mkv"));
    let started = Instant::now();
    let snap = wait_until(&engine, "the picture ends", |s| s.ended);
    assert!(snap.position > 2.8, "{}", snap.position);
    // The picture plays on in time rather than all at once.
    assert!(started.elapsed() > Duration::from_millis(2500));
}

#[test]
fn a_picture_far_ahead_of_its_sound_in_the_file_plays() {
    let media = TestMedia::new("engine-interleaved");
    let (engine, _) = open(&media.coarsely_interleaved("chunks.mp4"));
    let snap = wait_until(&engine, "the video ends", |s| s.ended);
    assert!(snap.position > 2.8, "{}", snap.position);
}

#[test]
fn a_picture_keeps_time_over_a_gap_in_its_sound() {
    let media = TestMedia::new("engine-gap");
    let (engine, _) = open(&media.sound_with_a_gap("gap.mkv"));
    let started = Instant::now();
    let snap = wait_until(&engine, "the video ends", |s| s.ended);
    assert!(snap.position > 3.8, "{}", snap.position);
    assert!(started.elapsed() > Duration::from_millis(3500));
}

#[test]
fn changes_of_speed_skip_no_sound() {
    let media = TestMedia::new("engine-speeds");
    let (engine, _) = open(&media.tone("tone.wav", 3.0));
    for rate in [1.1, 1.0, 1.1, 1.0, 1.1, 1.0] {
        std::thread::sleep(Duration::from_millis(100));
        engine.set_speed(rate);
    }
    let snap = wait_until(&engine, "the tone ends", |s| s.ended);
    assert!((snap.position - 3.0).abs() < 0.1, "{}", snap.position);
}

#[test]
fn a_file_that_is_not_media_fails_its_load() {
    let media = TestMedia::new("engine-broken");
    let engine = Engine::start().expect("start engine");
    let broken = media.write("broken.wav", "not audio\n");
    let seq = engine.load(broken.to_string_lossy().into_owned());
    wait_until(&engine, "broken file fails", |s| {
        s.error.as_ref().is_some_and(|(e, _)| *e == seq)
    });
    let missing = media.path("missing.wav");
    let seq = engine.load(missing.to_string_lossy().into_owned());
    wait_until(&engine, "missing file fails", |s| {
        s.error.as_ref().is_some_and(|(e, _)| *e == seq)
    });
}
