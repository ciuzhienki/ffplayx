use super::*;
use crate::player::entry::AttachedSubtitle;

fn ready(p: Player) -> bool {
    p.loaded_entry.peek().is_some() && !*p.loading.peek()
}

#[test]
fn an_added_clip_plays_with_its_streams_subtitles_and_chapters() {
    let mut h = Harness::new();
    let clip = h.media.clip("clip.mkv");
    h.add(vec![clip]);
    assert_eq!(h.notice(), "files added: 1");
    h.run_until("clip ready", |p| {
        ready(p) && *p.has_picture.peek() && p.subtitles.peek().len() == 2
    });
    h.act(|p| {
        assert_eq!(*p.video_size.peek(), Some((64, 48)));
        assert!((*p.duration.peek() - 2.0).abs() < 0.1);
        let labels: Vec<_> = p.subtitles.peek().iter().map(|t| t.label.clone()).collect();
        // The subtitles next to the clip come first, and show, then those inside it.
        assert_eq!(labels, ["Subtitles", "eng"]);
        assert_eq!(*p.caption.peek(), Some(0));
    });
    h.run_until("the cue of the file shows", |p| {
        p.current_caption() == "Hello"
    });
    h.act(|p| p.cycle_caption());
    assert_eq!(h.notice(), "eng");
    // Going back before the cue leaves it time to show however slowly the test runs.
    h.act(|p| p.seek_to(0.3));
    h.run_until("the cue inside the clip shows", |p| {
        p.current_caption() == "Hello"
    });
    // The rest takes place paused, so the clip does not end first.
    h.act(|p| p.toggle_pause());
    h.act(|p| p.cycle_caption());
    assert_eq!(h.notice(), "subtitles off");
    h.act(|p| assert_eq!(p.current_caption(), ""));
    h.act(|p| p.select_caption(Some(1)));

    h.act(|p| p.shift_subtitles(true));
    assert_eq!(h.notice(), "subtitle delay: +0.1 s");
    h.act(|p| p.cycle_audio());
    assert_eq!(h.notice(), "audio track 2 of 2: ger");
    h.run_until("the other track plays", |p| {
        *p.audio_stream.peek() == Some(2)
    });

    h.act(|p| p.step_chapter(true));
    assert_eq!(h.notice(), "chapter 2 of 2: Two");
    h.run_until("the chapter starts", |p| p.live_position() >= 1.0);
    h.act(|p| p.step_chapter(true));
    assert_eq!(h.notice(), "no chapter after this one");
    // Near the start of a chapter, going back goes to the one before.
    h.act(|p| p.step_chapter(false));
    assert_eq!(h.notice(), "chapter 1 of 2: One");

    h.act(|p| p.step_frame(false));
    h.run_until("a frame step pauses", |p| *p.paused.peek());
    h.act(|p| {
        let sections = p.stats("requests=50.0 draws=50 empty=0.0 fps=60 fetch=1 mode=video");
        let titles: Vec<_> = sections.iter().map(|s| s.title).collect();
        assert_eq!(titles, ["Source", "Playback", "Visuals"]);
        let text: Vec<String> = sections.iter().flat_map(|s| s.lines.clone()).collect();
        assert!(text.iter().any(|l| l.contains("clip.mkv")), "{text:#?}");
        assert!(text.iter().any(|l| l.contains("Two")), "{text:#?}");
        assert!(
            text.iter()
                .any(|l| l == "50.0 requests/s, 50.0 draws/s, 0.0 empty/s"),
            "{text:#?}"
        );
        assert!(
            text.iter().any(|l| l == "60.0 animation frames/s"),
            "{text:#?}"
        );
    });

    h.act(|p| p.toggle_pause());
    h.run_until("the clip ends", |p| p.loaded_entry.peek().is_none());
}

#[test]
fn a_subtitle_file_read_after_the_tracks_inside_the_clip_comes_before_them() {
    let mut h = Harness::new();
    let clip = h.media.clip("clip.mkv");
    h.add(vec![clip]);
    h.run_until("clip ready", |p| ready(p) && p.subtitles.peek().len() == 2);
    // The track inside the clip shows, by choice, when a file read slowly comes in.
    h.act(|p| p.select_caption(Some(1)));
    h.act(|p| {
        let id = p.playlist.peek().current().map(|e| e.id);
        p.add_attached_subtitle(
            id.expect("the clip plays"),
            AttachedSubtitle::Text {
                name: "late.srt".into(),
                body: "1\n00:00:00,000 --> 00:00:01,000\nLate\n".into(),
            },
        );
    });
    h.act(|p| {
        let labels: Vec<_> = p.subtitles.peek().iter().map(|t| t.label.clone()).collect();
        assert_eq!(labels, ["Subtitles", "late.srt", "eng"]);
        assert_eq!(*p.caption.peek(), Some(2));
    });
}

#[test]
fn the_controls_change_volume_speed_and_position() {
    let mut h = Harness::new();
    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    h.act(|p| {
        p.step_volume(false);
        assert_eq!(*p.volume.peek(), 0.95);
        p.toggle_mute();
        assert!(*p.muted.peek());
        p.step_volume(true);
        assert!(!*p.muted.peek(), "a louder volume unmutes");
        assert_eq!(*p.volume.peek(), 0.05);
        p.set_volume(2.0);
        assert_eq!(*p.volume.peek(), 1.0);

        p.set_speed(1.5);
        assert_eq!(h.notice(), "speed 1.5x");
        p.step_speed(false);
        assert!(*p.speed.peek() < 1.5);
        p.apply_speed(100.0);
        assert_eq!(*p.speed.peek(), crate::speed::MAX);
        p.apply_speed(1.0);

        p.seek_fraction(0.5);
        assert!((*p.position.peek() - 1.5).abs() < 0.01);
        p.seek(-10.0);
        assert_eq!(*p.position.peek(), 0.0);
        p.seek(10.0);
        assert!((*p.position.peek() - 3.0).abs() < 0.01);
        p.seek_to(0.0);
        p.step_frame(true);
    });
    assert_eq!(h.notice(), "frames step only in videos");
}

#[test]
fn an_ab_loop_needs_half_a_second_and_turns_off_on_the_third_press() {
    let mut h = Harness::new();
    let tone = h.media.tone("tone.wav", 4.0);
    h.act(|p| p.cycle_ab_loop());
    assert_eq!(h.notice(), "open something to play first");
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    h.act(|p| p.cycle_ab_loop());
    assert!(h.notice().starts_with("A at"), "{}", h.notice());
    h.act(|p| p.cycle_ab_loop());
    assert!(
        h.notice().starts_with("an A-B loop needs at least"),
        "{}",
        h.notice()
    );
    h.run_until("half a second passes", |p| *p.position.peek() >= 1.0);
    h.act(|p| p.cycle_ab_loop());
    assert!(h.notice().starts_with("looping"), "{}", h.notice());
    let end = h.act(|p| p.ab_loop.peek().and_then(|l| l.end)).unwrap();
    // By where the engine plays, as the position shown may still be where B was marked.
    h.run_until("playback reaches B", |p| p.live_position() >= end - 0.1);
    h.run_until("the loop jumps back to A", |p| {
        p.live_position() < end - 0.3
    });
    h.act(|p| assert!(p.loaded_entry.peek().is_some(), "the tone still plays"));
    h.act(|p| p.cycle_ab_loop());
    assert_eq!(h.notice(), "A-B loop off");
}

#[test]
fn a_playlist_moves_on_skips_what_cannot_play_and_ends() {
    let mut h = Harness::new();
    let broken = h.media.write("0-broken.wav", "not audio\n");
    let first = h.media.tone("1-first.wav", 0.4);
    let second = h.media.tone("2-second.wav", 0.4);
    h.add(vec![broken, first, second]);
    h.run_until("the broken entry is skipped", |p| {
        p.playlist
            .peek()
            .items()
            .next()
            .is_some_and(|e| e.broken.is_some())
    });
    assert!(h.notice().starts_with("skipped "), "{}", h.notice());
    h.run_until("the second entry plays", |p| {
        p.playlist.peek().position() == 2 && ready(p)
    });
    h.act(|p| p.go(Step::Previous));
    h.run_until("the first entry plays again", |p| {
        p.playlist.peek().position() == 1
    });
    h.act(|p| p.jump(2));
    h.run_until("the playlist ends", |p| {
        p.playlist.peek().current().is_none() && *p.paused.peek()
    });
    h.act(|p| p.play());
    h.run_until("it starts over", |p| p.playlist.peek().current().is_some());
}

#[test]
fn nothing_playable_fails_and_a_missing_file_is_skipped() {
    let mut h = Harness::new();
    let broken = h.media.write("broken.wav", "not audio\n");
    h.add(vec![broken]);
    h.run_until("everything failed", |p| p.message.peek().is_some());
    let text = h.act(|p| p.message.peek().as_ref().map(|m| m.text.clone()).unwrap());
    assert!(
        text.starts_with("nothing in the playlist can play"),
        "{text}"
    );
    h.act(|p| p.play());
    assert!(
        h.notice().starts_with("nothing in the playlist can play"),
        "{}",
        h.notice()
    );

    let gone = h.media.tone("gone.wav", 1.0);
    let kept = h.media.tone("kept.wav", 1.0);
    h.add(vec![gone.clone(), kept]);
    std::fs::remove_file(&gone).unwrap();
    h.act(|p| p.jump(1));
    h.run_until("the moved file is skipped", |p| {
        p.playlist
            .peek()
            .items()
            .nth(1)
            .is_some_and(|e| e.broken.is_some())
    });
    assert!(
        h.notice().contains("moved, renamed, or deleted"),
        "{}",
        h.notice()
    );
}

#[test]
fn a_shuffled_repeating_playlist_where_nothing_plays_stops_in_its_order() {
    let mut h = Harness::new();
    h.act(|p| {
        p.toggle_shuffle();
        p.set_repeat(crate::playlist::Repeat::All);
    });
    let broken = (0..4)
        .map(|i| h.media.write(&format!("{i}-broken.wav"), "not audio\n"))
        .collect();
    h.add(broken);
    let order = h.act(|p| {
        p.playlist
            .peek()
            .items()
            .map(|e| e.path.clone())
            .collect::<Vec<_>>()
    });
    h.run_until("everything failed", |p| p.message.peek().is_some());
    h.act(|p| {
        let now: Vec<_> = p.playlist.peek().items().map(|e| e.path.clone()).collect();
        assert_eq!(now, order);
        assert!(p.playlist.peek().current().is_none() && *p.paused.peek());
        assert!(p.playlist.peek().items().all(|e| e.broken.is_some()));
    });
}

#[test]
fn a_finished_playlist_keeps_its_last_entry_for_a_seek_or_a_step_back() {
    let mut h = Harness::new();
    let clip = h.media.clip("clip.mkv");
    h.add(vec![clip]);
    h.run_until("clip ready", |p| ready(p) && *p.has_picture.peek());
    let id = h.act(|p| *p.loaded_entry.peek());
    h.run_until("the playlist finishes", |p| p.playlist.peek().finished());
    h.act(|p| assert_eq!(*p.ended_entry.peek(), id));

    // A step back shows the last frame of the clip, paused, as the current entry again.
    h.act(|p| p.step_frame(false));
    h.act(|p| {
        assert!(!p.playlist.peek().finished());
        assert_eq!(*p.loaded_entry.peek(), id);
        assert!(*p.paused.peek());
        assert!(*p.position.peek() > 1.5, "{}", *p.position.peek());
    });

    // Played on from there, the clip ends the playlist again.
    h.act(|p| p.play());
    h.run_until("the playlist finishes again", |p| {
        p.playlist.peek().finished()
    });

    // Play, as Space, the play button, or a click on the stage, first shows the clip again where it stopped, and then starts the playlist over.
    h.act(|p| {
        p.toggle_pause();
        assert!(!p.playlist.peek().finished());
        assert_eq!(*p.loaded_entry.peek(), id);
        assert!(*p.paused.peek());
        p.toggle_pause();
    });
    h.run_until("the playlist starts over", |p| {
        p.loaded_entry.peek().is_some() && !*p.paused.peek() && *p.position.peek() < 1.0
    });
    h.run_until("the playlist finishes a third time", |p| {
        p.playlist.peek().finished()
    });

    // A seek goes back into it too, where it asks.
    h.act(|p| p.seek_to(0.5));
    h.act(|p| {
        assert!(!p.playlist.peek().finished());
        assert_eq!(*p.loaded_entry.peek(), id);
    });
    h.run_until("the picture is at the seek", |p| {
        (*p.position.peek() - 0.5).abs() < 0.2
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_minimized_window_advances_the_playlist_without_rendering() {
    let h = Harness::minimized();
    let first = h.media.tone("1.wav", 0.35);
    let second = h.media.tone("2.wav", 0.35);
    let third = h.media.tone("3.wav", 3.0);
    h.add(vec![first, second, third]);

    h.run_minimized_until("the third track plays without any DOM updates", |p| {
        p.playlist.peek().position() == 2 && ready(p) && p.live_position() > 0.1
    });
    h.act(|p| assert!(!*p.paused.peek()));
}

#[cfg(target_os = "linux")]
#[test]
fn a_minimized_window_keeps_looping_between_a_and_b() {
    let h = Harness::minimized();
    h.add(vec![h.media.tone("loop.wav", 8.0)]);
    h.run_minimized_until("tone ready", ready);
    h.act(|p| {
        p.seek_to(0.1);
        p.cycle_ab_loop();
        p.seek_to(0.9);
        p.cycle_ab_loop();
    });
    h.run_minimized_until("playback approaches B", |p| p.live_position() > 0.65);
    h.run_minimized_until("playback returns to A", |p| p.live_position() < 0.4);
    h.act(|p| assert!(!*p.paused.peek()));
}

#[test]
fn a_loop_whose_end_is_the_end_of_the_track_goes_on() {
    let mut h = Harness::new();
    let tone = h.media.tone("tone.wav", 1.5);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    // B past the end, so that the track ends before playback reaches it.
    h.act(|mut p| {
        p.ab_loop.set(Some(crate::player::AbLoop {
            start: 0.5,
            end: Some(9.0),
        }));
    });
    let seq = h.act(|p| *p.active_seq.peek());
    for _ in 0..2 {
        h.run_until("playback nears the end", |p| p.live_position() >= 1.3);
        h.run_until("the loop starts over", |p| {
            (0.4..1.2).contains(&p.live_position())
        });
    }
    h.act(|p| {
        assert_eq!(*p.active_seq.peek(), seq, "the track was loaded again");
        assert!(p.ab_loop.peek().is_some() && !*p.paused.peek());
    });
}

#[test]
fn a_frame_step_after_a_pause_shows_the_next_frame_and_back() {
    let mut h = Harness::new();
    let clip = h.media.clip("clip.mkv");
    h.add(vec![clip]);
    h.run_until("clip ready", |p| ready(p) && *p.has_picture.peek());
    let step = h.act(|p| p.frame_step.peek().unwrap());
    h.run_until("a frame shows", |p| {
        p.shown_frame().is_some_and(|t| t > 0.2)
    });
    h.act(|p| p.pause());
    let settled = |p: Player| *p.paused.peek() && p.shown_frame().is_some();
    h.run_until("the pause is done", settled);
    let first = h.act(|p| p.shown_frame().unwrap());
    for (forward, frames) in [(true, 1.0), (true, 2.0), (false, 1.0), (false, 0.0)] {
        h.act(|p| p.step_frame(forward));
        let due = first + frames * step;
        h.run_until("the step shows its frame", |p| {
            p.shown_frame()
                .is_some_and(|t| (t - due).abs() < step / 4.0)
        });
    }
}
