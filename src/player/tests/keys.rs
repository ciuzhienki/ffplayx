//! The keyboard shortcuts act on the player; those that open a file dialog or change the window are left out, as tests have neither.

use super::*;
use crate::keys::{KeyPress, handle};

fn press(h: &Harness, key: &str, shift: bool) -> bool {
    let event = KeyPress {
        key: key.to_string(),
        ctrl: false,
        alt: false,
        meta: false,
        shift,
        typing: false,
    };
    h.act(|p| handle(p, &event))
}

#[test]
fn keys_with_a_modifier_or_while_typing_belong_to_the_host() {
    let h = Harness::new();
    for event in [
        KeyPress {
            key: " ".into(),
            ctrl: true,
            alt: false,
            meta: false,
            shift: false,
            typing: false,
        },
        KeyPress {
            key: "m".into(),
            ctrl: false,
            alt: false,
            meta: false,
            shift: false,
            typing: true,
        },
    ] {
        assert!(!h.act(|p| handle(p, &event)));
    }
    assert!(!press(&h, "q", false));
    assert!(!h.act(|p| *p.muted.peek()));
}

#[test]
fn keys_toggle_panels_and_escape_closes_the_latest() {
    let h = Harness::new();
    assert!(press(&h, "?", false));
    assert_eq!(h.act(|p| *p.menu.peek()), Some(Menu::Help));
    assert!(press(&h, "`", false));
    assert!(press(&h, "Escape", false));
    assert_eq!(h.act(|p| *p.menu.peek()), None);
    assert!(press(&h, "Escape", false));
    assert!(!h.act(|p| *p.show_stats.peek()));
    assert!(press(&h, "l", false));
    assert!(h.act(|p| *p.show_playlist.peek()));
    h.act(|p| p.start_deleting());
    assert!(press(&h, "Escape", false));
    assert!(h.act(|p| p.selection.peek().is_none()));
    assert!(press(&h, "Escape", false));
    assert!(!h.act(|p| *p.show_playlist.peek()));

    for (key, menu) in [("u", Menu::Url), ("h", Menu::Help)] {
        assert!(press(&h, key, false));
        assert_eq!(h.act(|p| *p.menu.peek()), Some(menu));
    }
    // Details need something loaded.
    assert!(!press(&h, "i", false));
}

#[test]
fn keys_control_what_plays() {
    let mut h = Harness::new();
    let clip = h.media.clip("clip.mkv");
    let tone = h.media.tone("tone.wav", 1.0);
    h.add(vec![clip, tone]);
    h.run_until("clip ready", |p| {
        p.loaded_entry.peek().is_some() && !*p.loading.peek() && *p.has_picture.peek()
    });

    assert!(press(&h, "m", false));
    assert!(h.act(|p| *p.muted.peek()));
    assert!(press(&h, "M", false));
    assert!(!h.act(|p| *p.muted.peek()), "letters act in either case");
    let notices: Vec<String> = ["r", "s", "z", "x", "a", "c"]
        .into_iter()
        .map(|key| {
            assert!(press(&h, key, false), "{key}");
            h.notice()
        })
        .collect();
    assert_eq!(
        notices,
        [
            "loop on",
            "shuffle on",
            "subtitle delay: -0.1 s",
            "subtitle delay: +0.0 s",
            "audio track 2 of 2: ger",
            "eng"
        ]
    );

    assert!(press(&h, "ArrowUp", false) && press(&h, "ArrowDown", false));
    assert!(press(&h, "]", false));
    assert!(h.act(|p| *p.speed.peek() > 1.0));
    assert!(press(&h, "[", false) && press(&h, "Backspace", false));
    assert_eq!(h.act(|p| *p.speed.peek()), 1.0);

    assert!(press(&h, " ", false));
    assert!(h.act(|p| *p.paused.peek()));
    assert!(press(&h, "3", false));
    assert!((h.act(|p| *p.position.peek()) - 0.6).abs() < 0.01);
    assert!(press(&h, "PageDown", true));
    assert_eq!(h.notice(), "chapter 2 of 2: Two");
    assert!(press(&h, "PageUp", true));
    assert_eq!(h.notice(), "chapter 1 of 2: One");
    assert!(press(&h, ".", false) && press(&h, ",", false));
    assert!(press(&h, "ArrowRight", false) && press(&h, "ArrowLeft", true));
    assert_eq!(h.act(|p| *p.position.peek()), 0.0);
    assert!(press(&h, "Home", false));
    assert!(press(&h, "b", false));
    assert!(h.notice().starts_with("A at"), "{}", h.notice());
    assert!(press(&h, "i", false));
    assert_eq!(h.act(|p| *p.menu.peek()), Some(Menu::Info));

    assert!(press(&h, "PageDown", false));
    h.run_until("the next entry plays", |p| {
        p.playlist.peek().position() == 1
    });
    assert!(press(&h, "PageUp", false));
    h.run_until("the clip plays again", |p| {
        p.playlist.peek().position() == 0
    });
    assert!(press(&h, "End", false));
    h.run_until("the clip ends and the tone plays", |p| {
        p.playlist.peek().position() == 1
    });
}

#[test]
fn arrow_keys_jump_to_a_key_frame_rather_than_decode_up_to_the_time() {
    let mut h = Harness::new();
    let video = h.media.keyed_video("keyed.mkv", false);
    h.add(vec![video]);
    h.run_until("video ready", |p| {
        p.loaded_entry.peek().is_some() && !*p.loading.peek() && *p.has_picture.peek()
    });
    assert!(press(&h, "ArrowRight", false));
    h.run_for(300);
    // The key frames are at 0 s, 2 s, and 4 s: none follows 5 s, so the jump takes the last one, still ahead of where playback was.
    let landed = h.act(|p| p.live_position());
    assert!((3.9..4.6).contains(&landed), "landed at {landed}");
}
