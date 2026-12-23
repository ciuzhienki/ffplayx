use super::*;
use crate::playlist::Repeat;

fn paths(p: Player) -> Vec<String> {
    p.playlist.peek().items().map(|e| e.path.clone()).collect()
}

#[test]
fn menus_open_on_hover_pin_on_click_and_close() {
    let mut h = Harness::new();
    h.act(|p| {
        p.hover_menu(Menu::Speed);
        assert_eq!(*p.menu.peek(), Some(Menu::Speed));
        p.click_menu(Menu::Speed);
        p.leave_menu(Menu::Speed);
    });
    // A menu that a click pinned stays after the mouse leaves.
    h.run_for(400);
    h.act(|p| {
        assert_eq!(*p.menu.peek(), Some(Menu::Speed));
        p.click_menu(Menu::Speed);
        assert_eq!(*p.menu.peek(), None);
        p.hover_menu(Menu::Info);
        p.leave_menu(Menu::Info);
    });
    h.run_until("a hovered menu closes after the mouse leaves", |p| {
        p.menu.peek().is_none()
    });
    h.act(|p| {
        p.toggle_menu(Menu::Help);
        assert_eq!(*p.menu.peek(), Some(Menu::Help));
        p.toggle_menu(Menu::Help);
        assert_eq!(*p.menu.peek(), None);
        p.open_menu(Menu::Add);
        p.toggle_lock();
        assert!(*p.locked.peek() && p.menu.peek().is_none());
        p.toggle_lock();
        assert!(!*p.locked.peek());
    });
    assert_eq!(h.notice(), "screen unlocked");
}

#[test]
fn settings_are_kept_for_the_next_start() {
    let h = Harness::new();
    h.act(|p| {
        p.set_side(Side::Right);
        p.toggle_shuffle();
    });
    assert_eq!(h.notice(), "shuffle on");
    let settings = std::fs::read_to_string(h.media.path("config/ffplayx/settings")).unwrap();
    assert!(
        settings.contains("ffplayx.playlist-side=right"),
        "{settings}"
    );
    assert!(settings.contains("ffplayx.shuffle=on"), "{settings}");
    let next = h.act(|_| Player::new());
    h.act(|_| {
        assert!(*next.side.peek() == Side::Right);
        assert!(next.playlist.peek().shuffle());
    });
    h.act(|p| p.toggle_shuffle());
    assert_eq!(h.notice(), "shuffle off");
}

#[test]
fn repeat_cycles_and_panels_toggle() {
    let h = Harness::new();
    let notices: Vec<String> = (0..3)
        .map(|_| {
            h.act(|p| p.cycle_repeat());
            h.notice()
        })
        .collect();
    assert_eq!(notices, ["loop on", "repeat one on", "repeat off"]);
    h.act(|p| {
        p.set_repeat(Repeat::One);
        assert_eq!(p.playlist.peek().repeat(), Repeat::One);
        p.toggle_stats();
        assert!(*p.show_stats.peek());
        p.toggle_playlist();
        p.start_deleting();
        p.toggle_playlist();
        assert!(!*p.show_playlist.peek() && p.selection.peek().is_none());
    });
}

#[test]
fn delete_mode_removes_the_chosen_entries() {
    let mut h = Harness::new();
    let tones: Vec<_> = ["a.wav", "b.wav", "c.wav"]
        .iter()
        .map(|name| h.media.tone(name, 2.0))
        .collect();
    h.add(tones.clone());
    h.run_until("the first entry plays", |p| p.loaded_entry.peek().is_some());
    h.add(vec![tones[0].clone()]);
    assert_eq!(h.notice(), "already in the playlist: 1");
    let ids: Vec<u64> = h.act(|p| p.playlist.peek().items().map(|e| e.id).collect());
    h.act(|p| {
        p.start_deleting();
        assert_eq!(p.selection.peek().as_ref().map(|s| s.len()), Some(0));
        p.select_all(true);
        assert_eq!(p.selection.peek().as_ref().map(|s| s.len()), Some(3));
        p.select_all(false);
        p.toggle_selected(ids[0]);
        p.toggle_selected(ids[1]);
        p.toggle_selected(ids[1]);
        p.delete_selected();
        assert_eq!(paths(p).len(), 2);
        assert!(p.selection.peek().is_none());
    });
    assert_eq!(h.notice(), "entries removed: 1");
    h.run_until("the next entry plays in its place", |p| {
        p.loaded_entry.peek().is_some_and(|id| id == ids[1])
    });
    h.act(|p| {
        p.move_item(1, 0);
        assert!(paths(p)[0].ends_with("c.wav"));
        p.start_deleting();
        p.select_all(true);
        p.delete_selected();
        assert!(p.playlist.peek().is_empty());
        assert!(p.loaded_entry.peek().is_none());
        p.delete_selected();
    });
}

#[test]
fn a_playlist_imports_with_relative_entries_and_reports_missing_ones() {
    let mut h = Harness::new();
    let music = h.media.path("music");
    std::fs::create_dir_all(&music).unwrap();
    h.media.tone("music/a.wav", 1.0);
    h.media.write(
        "music/a.srt",
        "1\n00:00:00,000 --> 00:00:01,000\nFrom the side\n",
    );
    let list = h.media.write(
        "music/list.m3u8",
        "#EXTM3U\n#EXTINF:1,Tone A\na.wav\n#EXTINF:1,Gone\nmissing.wav\n",
    );
    h.add(vec![list]);
    h.run_until("the playlist imports", |p| p.playlist.peek().len() == 2);
    assert_eq!(
        h.notice(),
        "entries imported: 2; not found: 1; add their folder, or they are skipped"
    );
    h.run_until("the first entry plays", |p| p.loaded_entry.peek().is_some());
    h.run_until("its subtitles attach", |p| !p.subtitles.peek().is_empty());
    h.act(|p| {
        assert!(*p.show_playlist.peek());
        let first = p.playlist.peek().items().next().map(Entry::name);
        assert_eq!(first.as_deref(), Some("Tone A"));
        // The subtitles named after the file, next to it on disk, show with it.
        assert_eq!(p.subtitles.peek().len(), 1);
    });
    h.run_until("the missing entry is skipped", |p| {
        p.playlist
            .peek()
            .items()
            .nth(1)
            .is_some_and(|e| e.broken.is_some())
    });

    // Adding the folder that holds the missing file finds it.
    h.media.tone("missing.wav", 1.0);
    h.add(vec![h.media.path("missing.wav")]);
    assert_eq!(h.notice(), "missing files found: 1");
}

#[test]
fn tags_and_covers_are_read_and_subtitle_files_join_what_plays() {
    let mut h = Harness::new();
    let song = h.media.tagged_flac("song.flac");
    h.add(vec![song]);
    h.run_until("the tags are read", |p| {
        p.playlist
            .peek()
            .current()
            .is_some_and(|e| e.meta().is_some())
    });
    h.run_until("the cover shows", |p| p.cover.peek().is_some());
    h.act(|p| {
        let name = p.playlist.peek().current().map(Entry::name);
        assert_eq!(name.as_deref(), Some("Band – Song"));
        let data = p.cover_data.peek().lock().unwrap().clone();
        assert_eq!(data.map(|(_, mime, _)| mime).as_deref(), Some("image/png"));
    });
    let subtitles = h
        .media
        .write("song.srt", "1\n00:00:00,000 --> 00:00:01,000\nSung\n");
    h.add(vec![subtitles]);
    assert_eq!(h.notice(), "subtitle files added: 1");
    h.run_until("the subtitles attach", |p| !p.subtitles.peek().is_empty());

    h.act(|p| {
        p.clear();
        assert!(p.playlist.peek().is_empty() && p.cover.peek().is_none());
    });
    h.add(vec![h.media.write("notes.txt", "not media\n")]);
    assert!(h.notice().starts_with("files skipped: 1"), "{}", h.notice());
    let message = h.act(|p| p.message.peek().as_ref().map(|m| m.text.clone()));
    assert_eq!(message.as_deref(), Some("no playable files found"));
}

#[test]
fn only_the_cover_that_shows_is_kept_and_the_next_track_brings_its_own() {
    let mut h = Harness::new();
    let songs = ["a.flac", "b.flac"].map(|name| h.media.tagged_flac(name));
    let tone = h.media.tone("c.wav", 1.0);
    h.add([songs.to_vec(), vec![tone]].concat());
    h.run_until("all tags are read", |p| {
        p.playlist.peek().items().all(|e| e.meta().is_some())
    });
    let ids = h.act(|p| {
        let list = p.playlist.peek();
        assert!(list.items().all(|e| e.meta().unwrap().cover.is_none()));
        list.items().map(|e| e.id).collect::<Vec<_>>()
    });
    for (position, id) in [(1, ids[1]), (0, ids[0])] {
        h.act(|p| p.jump(position));
        h.run_until("the cover of the track shows", |p| {
            p.cover.peek().as_ref().map(|(id, _)| *id) == Some(id)
        });
        let kept = h.act(|p| p.cover_data.peek().lock().unwrap().as_ref().map(|c| c.0));
        assert_eq!(kept, Some(id));
    }
    h.act(|p| p.jump(2));
    h.act(|p| {
        assert!(p.cover.peek().is_none(), "a track without a cover");
        assert!(p.cover_data.peek().lock().unwrap().is_none());
    });
}

#[test]
fn a_web_address_is_added_once_and_skipped_when_it_cannot_open() {
    let mut h = Harness::new();
    h.act(|p| {
        assert!(!p.add_url("not an address"));
        assert!(p.add_url("http://127.0.0.1:9/a.mp3"));
    });
    assert_eq!(h.notice(), "added http://127.0.0.1:9/a.mp3");
    h.act(|p| assert!(p.add_url("http://127.0.0.1:9/a.mp3")));
    assert_eq!(
        h.notice(),
        "already in the playlist: http://127.0.0.1:9/a.mp3"
    );
    h.run_until("the address fails", |p| p.message.peek().is_some());
}

#[test]
fn of_several_playlists_the_first_imports_and_the_others_are_said_to_be_skipped() {
    let mut h = Harness::new();
    h.media.tone("a.wav", 1.0);
    let first = h.media.write("first.m3u8", "#EXTM3U\na.wav\n");
    let second = h.media.write("second.m3u8", "#EXTM3U\na.wav\na.wav\n");
    h.add(vec![first, second]);
    h.run_until("the first playlist imports", |p| {
        p.playlist.peek().len() == 1
    });
    assert_eq!(h.notice(), "playlists skipped: 1; only the first one opens");
}
