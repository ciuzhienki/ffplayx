//! The visuals over the sound: which show, over a video too, how the statistics tell of them, and what a start keeps of them.

use super::*;
use crate::visual::Visual;
use ffplayx::engine::FrameQuery;

fn ready(p: Player) -> bool {
    p.loaded_entry.peek().is_some() && !*p.loading.peek()
}

/// Asks the engine for a frame of visuals, as the page does on an animation frame, with the frame of the display that it estimates, if any.
fn draw_with(p: Player, frame_ms: Option<f64>) {
    draw_sized(p, frame_ms, (320, 180));
}

fn draw_sized(p: Player, frame_ms: Option<f64>, (width, height): (u32, u32)) {
    if let Some(engine) = p.engine.peek().as_ref() {
        engine.next_frame(FrameQuery {
            width,
            height,
            screen_height: 1080,
            show_video: false,
            prefer_yuv: false,
            last_video_seq: 0,
            page_ms: None,
            frame_ms,
        });
    }
}

fn draw(p: Player) {
    draw_with(p, None);
}

/// The lines of the section of the statistics titled `title`.
fn section(p: Player, title: &str) -> Vec<String> {
    p.stats("")
        .into_iter()
        .find(|s| s.title == title)
        .map(|s| s.lines)
        .unwrap_or_default()
}

#[test]
fn visuals_switch_on_and_off_and_the_statistics_tell_of_them() {
    let mut h = Harness::new();
    h.act(|p| assert_eq!(section(p, "Visuals"), ["none"]));
    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    h.act(|p| {
        assert_eq!(p.shown_visuals(), [Visual::Spectrogram]);
        assert!(!p.picture_shown());
    });
    // Bars go on, then off.
    h.act(|p| p.click_visual(Visual::Bars));
    h.act(|p| assert_eq!(p.shown_visuals(), [Visual::Spectrogram, Visual::Bars]));
    h.run_until("both layers are told", |p| {
        draw(p);
        let lines = section(p, "Visuals");
        lines.iter().any(|l| l.starts_with("spectrogram: "))
            && lines.iter().any(|l| l.starts_with("bars: "))
            && lines.iter().any(|l| l.starts_with("spectrum of "))
            && lines
                .iter()
                .any(|l| l == "a column every 20.0 ms, until the frame of the display is known")
    });
    // Once the page knows a 144 Hz display, a column spans three of its frames.
    h.act(|p| draw_with(p, Some(1000.0 / 144.0)));
    h.act(|p| {
        let lines = section(p, "Visuals");
        assert!(
            lines
                .iter()
                .any(|l| l == "a column every 3 frames of the display, 20.8 ms"),
            "{lines:?}"
        );
    });
    h.act(|p| p.click_visual(Visual::Bars));
    h.act(|p| p.click_visual(Visual::Spectrogram));
    h.act(|p| assert!(p.shown_visuals().is_empty()));
    let stats =
        h.act(|p| p.stats("requests=72.0 draws=60 empty=12.0 fetch=2 fps=59.9 mode=visuals"));
    let visuals = stats.iter().find(|s| s.title == "Visuals").unwrap();
    assert!(
        visuals
            .lines
            .iter()
            .any(|l| l == "72.0 requests/s, 60.0 draws/s, 12.0 empty/s")
            && visuals.lines.iter().any(|l| l.starts_with("fetch 2 ms"))
            && visuals.lines.iter().any(|l| l == "59.9 animation frames/s"),
        "{:?}",
        visuals.lines
    );

    // What shows is kept for the next start.
    h.act(|p| p.click_visual(Visual::Bars));
    let next = h.act(|_| Player::new());
    h.act(|_| assert_eq!(next.visuals.peek().shown, [Visual::Bars]));
}

#[test]
fn a_visual_takes_the_place_of_the_other_of_its_group() {
    let mut h = Harness::new();
    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    h.act(|p| p.click_visual(Visual::Reassigned));
    h.run_until("reassignment uses the output rate", |p| {
        draw(p);
        let lines = section(p, "Visuals");
        lines.iter().any(|l| l.starts_with("reassigned: "))
            && lines.iter().any(|l| l.contains("Hz audio, last draw"))
            && !lines.iter().any(|l| l.contains("drawn for"))
    });
    h.act(|p| p.click_visual(Visual::Bars));
    h.act(|p| p.click_visual(Visual::Persistence));
    h.act(|p| {
        assert_eq!(p.shown_visuals(), [Visual::Reassigned, Visual::Persistence]);
    });
    // The reassigned spectrogram keeps the full time axis. Persistence scales both axes.
    h.run_until("the new layers are told", |p| {
        draw_sized(p, None, (1920, 1080));
        let lines = section(p, "Visuals");
        lines
            .iter()
            .any(|l| l.starts_with("reassigned: 1920x720, "))
            && lines
                .iter()
                .any(|l| l.starts_with("persistence: 960x540, "))
            && lines
                .iter()
                .any(|l| l.contains("Hz audio, persistence drawn for "))
            && !lines
                .iter()
                .any(|l| l.starts_with("spectrogram") || l.starts_with("bars"))
    });
    let next = h.act(|_| Player::new());
    h.act(|_| assert_eq!(next.visuals.peek().format(), "reassigned,persistence"));

    // Spectrogram and vectorscope likewise take the slots of their groups.
    h.act(|p| p.click_visual(Visual::Spectrogram));
    h.act(|p| p.click_visual(Visual::Vectorscope));
    h.act(|p| {
        assert_eq!(
            p.shown_visuals(),
            [Visual::Spectrogram, Visual::Vectorscope]
        );
    });
    h.run_until("spectrogram and vectorscope are told", |p| {
        draw_sized(p, None, (1920, 1080));
        let lines = section(p, "Visuals");
        lines
            .iter()
            .any(|l| l.starts_with("spectrogram: 1920x1080, "))
            && lines
                .iter()
                .any(|l| l.starts_with("vectorscope: 960x540, "))
            && !lines
                .iter()
                .any(|l| l.starts_with("reassigned") || l.starts_with("persistence"))
    });

    h.act(|p| p.click_visual(Visual::Waves));
    h.run_until("the oscilloscope replaces the vectorscope", |p| {
        draw_sized(p, None, (1920, 1080));
        let lines = section(p, "Visuals");
        lines.iter().any(|l| l.starts_with("waves: 960x540, "))
            && !lines.iter().any(|l| l.starts_with("vectorscope: "))
    });
    let next = h.act(|_| Player::new());
    h.act(|_| assert_eq!(next.visuals.peek().format(), "spectrogram,waves"));
    h.act(|p| p.click_visual(Visual::Spectrogram));
    h.run_until("the oscilloscope alone reports a trace", |p| {
        draw(p);
        let lines = section(p, "Visuals");
        lines.iter().any(|l| l.starts_with("a trace every "))
            && !lines.iter().any(|l| l.starts_with("spectrum of "))
    });
    for visual in [Visual::Stereo, Visual::Chroma] {
        h.act(|p| p.click_visual(visual));
        h.run_until("history below the oscilloscope", |p| {
            draw(p);
            let lines = section(p, "Visuals");
            p.shown_visuals() == [visual, Visual::Waves]
                && lines.iter().any(|l| l.starts_with(visual.key()))
                && lines.iter().any(|l| l.starts_with("waves: "))
                && !lines.iter().any(|l| l.starts_with("spectrum of "))
        });
    }
}

#[test]
fn a_video_hides_the_visuals_unless_they_go_over_it() {
    let mut h = Harness::new();
    let clip = h.media.clip("clip.mkv");
    h.add(vec![clip]);
    h.run_until("clip ready", |p| ready(p) && *p.has_picture.peek());
    h.act(|p| {
        assert!(p.picture_shown());
        assert!(p.shown_visuals().is_empty());
        p.toggle_visuals_on_videos();
    });
    h.act(|p| {
        assert!(!p.picture_shown());
        assert_eq!(p.shown_visuals(), [Visual::Spectrogram]);
    });
    let next = h.act(|_| Player::new());
    h.act(|_| assert!(*next.visuals_on_videos.peek()));
}

#[test]
fn a_jump_needs_a_known_length_and_a_file_is_added_once() {
    let mut h = Harness::new();
    h.act(|p| p.seek_fraction(0.5));
    assert_eq!(h.notice(), "this media has no known length to jump in");

    let first = h.media.tone("first.wav", 3.0);
    let second = h.media.tone("second.wav", 3.0);
    h.add(vec![first.clone()]);
    h.run_until("the first tone is ready", ready);
    h.act(|p| p.seek_fraction(0.5));
    h.run_until("playback jumps halfway", |p| p.live_position() >= 1.4);
    h.add(vec![first, second]);
    assert_eq!(h.notice(), "files added: 1; already in the playlist: 1");
}
