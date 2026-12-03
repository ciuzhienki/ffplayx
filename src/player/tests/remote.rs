//! What the command line asks to open: playlists and subtitles at web addresses, which a server in the test serves from the media folder.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;

use super::*;
use crate::address::Requested;
use crate::player::entry::AttachedSubtitle;
use crate::player::{Entry, web_address};
use crate::playlist::Repeat;

/// Serves the files of `dir` over HTTP on a port of its own until the test ends, and returns its address; FFmpeg seeks with `Range` requests, which it answers too.
pub(super) fn serve(dir: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut from = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() <= 2 {
                    break;
                }
                if let Some(range) = header.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    from = range.split('-').next().unwrap().trim().parse().unwrap_or(0);
                }
            }
            let path = request.split_whitespace().nth(1).unwrap_or("/");
            let file = dir.join(path.trim_start_matches('/'));
            let mut stream = &stream;
            match std::fs::read(&file) {
                Ok(body) => {
                    let total = body.len();
                    let part = body.get(from..).unwrap_or_default();
                    let head = if from == 0 {
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n")
                    } else {
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{total}\r\n",
                            part.len(),
                            total - 1
                        )
                    };
                    let head = format!("{head}Accept-Ranges: bytes\r\nConnection: close\r\n\r\n");
                    // A client that has what it needs may close first.
                    stream.write_all(head.as_bytes()).ok();
                    stream.write_all(part).ok();
                }
                Err(_) => {
                    stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .ok();
                }
            }
        }
    });
    address
}

#[test]
fn web_addresses_get_a_scheme_and_need_a_host() {
    assert_eq!(
        web_address(" example.com/a song.mp3 ").as_deref(),
        Ok("https://example.com/a%20song.mp3")
    );
    assert_eq!(
        web_address("localhost:8000/a.mp3").as_deref(),
        Ok("https://localhost:8000/a.mp3")
    );
    assert!(web_address("").is_err());
    assert!(
        web_address("word")
            .unwrap_err()
            .starts_with("not a web address")
    );
    assert!(
        web_address("ftp://example.com/a.mp3")
            .unwrap_err()
            .starts_with("cannot play ftp://")
    );
}

#[test]
fn a_requested_playlist_and_media_open_with_their_subtitles_and_settings() {
    let mut h = Harness::new();
    let site = serve(h.media.path(""));
    h.media.tone("a.wav", 4.0);
    h.media.tone("b.wav", 1.0);
    h.media.write(
        "list.m3u8",
        "#EXTM3U\n#EXTINF:1,Tone A\na.wav\n#EXTINF:1,Tone B\nsub/../b.wav\n",
    );
    h.media
        .write("b.srt", "1\n00:00:00,000 --> 00:00:01,000\nFrom afar\n");
    let local = h
        .media
        .write("local.srt", "1\n00:00:00,000 --> 00:00:01,000\nNear\n");
    let requested = Requested {
        playlist: Some(format!("{site}/list.m3u8")),
        media: vec![
            (
                format!("{site}/b.wav"),
                vec![
                    format!("{site}/b.srt"),
                    local.to_string_lossy().into_owned(),
                    format!("{site}/gone.srt"),
                ],
            ),
            ("ftp://example.com/c.wav".into(), Vec::new()),
        ],
        start: Some(0.5),
        repeat: Some(Repeat::All),
        speed: Some(1.5),
        volume: Some(0.5),
        problems: vec!["volume: louder than it starts".into()],
        ..Requested::default()
    };
    h.act(|p| p.open_requested(requested));
    h.act(|p| {
        assert_eq!(*p.speed.peek(), 1.5);
        assert_eq!(*p.volume.peek(), 0.5);
    });
    h.run_until("the playlist opens", |p| p.playlist.peek().len() == 2);
    let notice = h.notice();
    for problem in [
        "volume: louder than it starts",
        "HTTP 404",
        "cannot play ftp://",
    ] {
        assert!(notice.contains(problem), "no {problem} in {notice}");
    }
    let (paths, subtitles, repeat) = h.act(|p| {
        let list = p.playlist.peek();
        let paths: Vec<String> = list.items().map(|e| e.path.clone()).collect();
        let subtitles: Vec<AttachedSubtitle> = list
            .items()
            .nth(1)
            .map(|e| e.subtitles.clone())
            .unwrap_or_default();
        (paths, subtitles, list.repeat())
    });
    assert_eq!(paths, [format!("{site}/a.wav"), format!("{site}/b.wav")]);
    assert_eq!(subtitles.len(), 2, "the file and the one from the server");
    assert!(
        subtitles
            .iter()
            .any(|s| matches!(s, AttachedSubtitle::Text { name, .. } if name == "b.srt"))
    );
    assert_eq!(repeat, Repeat::All);
    h.run_until("the first entry plays from where asked", |p| {
        p.loaded_entry.peek().is_some() && *p.position.peek() >= 0.5
    });
    let name = h.act(|p| p.playlist.peek().current().map(Entry::name));
    assert_eq!(name.as_deref(), Some("Tone A"));
}

#[test]
fn a_request_with_nothing_to_open_says_why() {
    let mut h = Harness::new();
    let site = serve(h.media.path(""));
    h.act(|p| {
        p.open_requested(Requested {
            problems: vec!["speed: not a number".into()],
            ..Requested::default()
        });
    });
    assert_eq!(h.notice(), "speed: not a number");

    h.act(|p| {
        p.open_requested(Requested {
            playlist: Some(format!("{site}/none.m3u8")),
            ..Requested::default()
        });
    });
    h.run_until("the import fails", |p| p.message.peek().is_some());
    let text = h.act(|p| p.message.peek().as_ref().map(|m| m.text.clone()).unwrap());
    assert!(text.contains("HTTP 404"), "{text}");
}
