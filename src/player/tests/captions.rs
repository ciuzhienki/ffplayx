//! Subtitle files picked for what plays: what each says when it loads, the names they show under, and what cannot load.

use super::*;

fn ready(p: Player) -> bool {
    p.loaded_entry.peek().is_some() && !*p.loading.peek()
}

/// Whether the latest notice names `name`.
fn told(p: Player, name: &str) -> bool {
    p.notice
        .peek()
        .as_ref()
        .is_some_and(|n| n.text.contains(name))
}

fn labels(p: Player) -> Vec<String> {
    p.subtitles.peek().iter().map(|t| t.label.clone()).collect()
}

const TWO_LINES: &str =
    "1\n00:00:01,000 --> 00:00:02,000\nOne\n\n2\n00:00:03,000 --> 00:01:04,000\nTwo\n";

#[test]
fn picked_subtitles_say_their_lines_and_take_names_of_their_own() {
    let mut h = Harness::new();
    h.act(|p| p.cycle_caption());
    assert_eq!(h.notice(), "no subtitles: load an .srt or .vtt file");

    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);

    let first = h.media.write("lines.srt", TWO_LINES);
    h.add(vec![first.clone()]);
    h.run_until("the subtitles load", |p| p.subtitles.peek().len() == 1);
    assert_eq!(h.notice(), "subtitles lines.srt: 2 lines, 00:01 to 01:04");
    h.act(|p| assert_eq!(*p.caption.peek(), Some(0)));

    // A file of the same name elsewhere shows under a name of its own; the same file again is skipped.
    std::fs::create_dir_all(h.media.path("other")).unwrap();
    let second = h.media.write("other/lines.srt", TWO_LINES);
    h.add(vec![second, first]);
    h.run_until("the second file loads", |p| p.subtitles.peek().len() == 2);
    h.run_for(100);
    h.act(|p| assert_eq!(labels(p), ["lines.srt", "lines.srt (2)"]));

    // A file without a line fails as SubRip, and loads as WebVTT, which may have none.
    let broken = h.media.write("empty.srt", "");
    h.add(vec![broken]);
    h.run_until("the empty SubRip file is told", |p| told(p, "empty.srt"));
    assert_eq!(h.notice(), "subtitle empty.srt: no cues in empty.srt");
    let empty = h.media.write("empty.vtt", "WEBVTT\n");
    h.add(vec![empty]);
    h.run_until("the empty WebVTT file is told", |p| told(p, "empty.vtt"));
    assert_eq!(h.notice(), "subtitles empty.vtt: no lines found");

    // The track that shows walks through them all, then off.
    h.act(|p| p.select_caption(None));
    for expected in ["lines.srt", "lines.srt (2)", "empty.vtt", "subtitles off"] {
        h.act(|p| p.cycle_caption());
        assert_eq!(h.notice(), expected);
    }
}

#[test]
fn a_subtitle_file_that_cannot_be_read_says_why() {
    let mut h = Harness::new();
    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    let gone = h.media.write("gone.srt", TWO_LINES);
    std::fs::remove_file(&gone).unwrap();
    h.act(|p| {
        let id = p.playlist.peek().current().map(|e| e.id).unwrap();
        p.add_subtitle(id, String::new(), gone, true);
    });
    h.run_until("the failure is told", |p| told(p, "gone.srt"));
    assert!(
        h.notice().starts_with("subtitle gone.srt: "),
        "{}",
        h.notice()
    );
    h.act(|p| assert!(p.subtitles.peek().is_empty()));
}
