//! What the command line opens: files and folders with their subtitles, playlists, web addresses, and the settings of this start.

use super::remote::serve;
use super::*;
use crate::cli::{Action, Launch, parse};
use crate::playlist::Repeat;

fn launch(args: &[String]) -> Launch {
    match parse(args) {
        Action::Run(launch) => launch,
        Action::Print(text) | Action::Fail(text) => panic!("{args:?}: {text}"),
        Action::Register(add) => panic!("{args:?}: register {add}"),
    }
}

fn arg(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn files_open_with_their_subtitles_addresses_and_settings() {
    let mut h = Harness::new();
    let site = serve(h.media.path(""));
    let tone = h.media.tone("a.wav", 3.0);
    h.media.tone("b.wav", 1.0);
    let srt = "1\n00:00:00,000 --> 00:00:01,000\nHi\n";
    let local = h.media.write("a.srt", srt);
    h.media.write("b.srt", srt);
    let notes = h.media.write("notes.txt", "not media\n");
    let args = [
        arg(&tone),
        "-c".into(),
        arg(&local),
        "-c".into(),
        format!("{site}/b.srt"),
        arg(&notes),
        format!("{site}/b.wav"),
        "-c".into(),
        format!("{site}/b.srt"),
        "-c".into(),
        format!("{site}/gone.srt"),
        "ftp://example.com/c.wav".into(),
        "-s".into(),
        "1.5".into(),
        "-v".into(),
        "50".into(),
        "-r".into(),
        "one".into(),
        "-V".into(),
        "bars".into(),
        "-t".into(),
        "0.5".into(),
    ];
    h.act(|p| p.open_cli(launch(&args)));
    h.act(|p| {
        assert_eq!(*p.speed.peek(), 1.5);
        assert_eq!(*p.volume.peek(), 0.5);
        assert_eq!(p.visuals.peek().shown.len(), 1);
    });
    h.run_until("the files open", |p| p.playlist.peek().len() == 2);
    let notice = h.notice();
    for problem in ["files skipped: 1", "HTTP 404", "cannot play ftp://"] {
        assert!(notice.contains(problem), "no {problem} in {notice}");
    }
    let (paths, subtitles, repeat) = h.act(|p| {
        let list = p.playlist.peek();
        let paths: Vec<String> = list.items().map(|e| e.path.clone()).collect();
        let subtitles: Vec<usize> = list.items().map(|e| e.subtitles.len()).collect();
        (paths, subtitles, list.repeat())
    });
    assert_eq!(paths, [arg(&tone), format!("{site}/b.wav")]);
    assert_eq!(subtitles, [2, 1]);
    assert_eq!(repeat, Repeat::One);
    h.run_until("the first file plays from where asked", |p| {
        p.loaded_entry.peek().is_some() && *p.position.peek() >= 0.5
    });
}

#[test]
fn a_playlist_opens_from_a_file_given_either_way() {
    let mut h = Harness::new();
    h.media.tone("a.wav", 1.0);
    let list = h
        .media
        .write("list.m3u8", "#EXTM3U\n#EXTINF:1,Tone A\na.wav\n");
    h.act(|p| p.open_cli(launch(&["-p".into(), arg(&list), "-S".into()])));
    h.run_until("the playlist opens", |p| p.playlist.peek().len() == 1);
    let (name, shuffle) = h.act(|p| {
        let list = p.playlist.peek();
        (list.items().next().map(Entry::name), list.shuffle())
    });
    assert_eq!(name.as_deref(), Some("Tone A"));
    assert!(shuffle);

    let mut h = Harness::new();
    h.media.tone("a.wav", 1.0);
    let list = h.media.write("list.m3u8", "#EXTM3U\na.wav\n");
    std::fs::create_dir(h.media.path("subs")).unwrap();
    let sub = h
        .media
        .write("subs/a.srt", "1\n00:00:00,000 --> 00:00:01,000\nHi\n");
    h.act(|p| p.open_cli(launch(&[arg(&list), arg(&sub)])));
    h.run_until("the playlist opens", |p| p.playlist.peek().len() == 1);
    // A subtitle file given as a target, named after an entry, shows with it wherever it lies.
    h.run_until("the subtitles attach", |p| !p.subtitles.peek().is_empty());
}

#[test]
fn nothing_to_open_from_the_command_line_says_why() {
    let mut h = Harness::new();
    let notes = h.media.write("notes.txt", "not media\n");
    let unreadable = h.media.path("list.m3u8");
    std::fs::write(&unreadable, [0xff, 0xfe, 0x00]).unwrap();
    h.act(|p| p.open_cli(launch(&["-p".into(), arg(&unreadable), arg(&notes)])));
    h.run_until("the start fails", |p| p.message.peek().is_some());
    let text = h.act(|p| p.message.peek().as_ref().map(|m| m.text.clone()).unwrap());
    assert!(text.contains("cannot import the playlist"), "{text}");
    assert!(text.contains("files skipped: 1"), "{text}");

    // Only web addresses go the way of a shared link.
    let mut h = Harness::new();
    let site = serve(h.media.path(""));
    h.act(|p| p.open_cli(launch(&[format!("{site}/none.wav")])));
    h.run_until("the address is added", |p| p.playlist.peek().len() == 1);
    h.run_until("it cannot play", |p| {
        p.playlist
            .peek()
            .items()
            .next()
            .is_some_and(|e| e.broken.is_some())
    });
}

#[test]
fn of_several_playlists_on_the_command_line_the_first_imports() {
    let mut h = Harness::new();
    h.media.tone("a.wav", 1.0);
    let first = h.media.write("first.m3u8", "#EXTM3U\na.wav\n");
    let second = h.media.write("second.m3u8", "#EXTM3U\na.wav\na.wav\n");
    let third = h.media.write("third.m3u8", "#EXTM3U\na.wav\n");
    h.act(|p| {
        p.open_cli(launch(&[
            "-p".into(),
            arg(&first),
            arg(&second),
            arg(&third),
        ]))
    });
    h.run_until("the first playlist imports", |p| {
        p.playlist.peek().len() == 1
    });
    assert_eq!(h.notice(), "playlists skipped: 2; only the first one opens");
}
