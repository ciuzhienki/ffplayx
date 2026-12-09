//! What the components show for the state of the player, rendered as HTML.

use super::*;
use crate::bar::{AddMenu, Bar, TopBar, UrlDialog};
use crate::overlay::{Alerts, Captions};
use crate::panel::PlaylistPanel;

/// Returns the opening tag of the element that `label` names, as `aria-label` does.
fn tag<'a>(html: &'a str, label: &str) -> &'a str {
    let at = html
        .find(&format!("aria-label=\"{label}\""))
        .unwrap_or_else(|| panic!("no element labeled {label} in {html}"));
    let start = html.get(..at).and_then(|s| s.rfind('<')).unwrap();
    let end = at + html.get(at..).and_then(|s| s.find('>')).unwrap();
    html.get(start..=end).unwrap()
}

fn ready(p: Player) -> bool {
    p.loaded_entry.peek().is_some() && !*p.loading.peek()
}

#[test]
fn the_bar_follows_what_plays_and_opens_its_menus() {
    let mut h = Harness::showing(|| rsx! { Bar {} });
    let html = h.html();
    assert!(tag(&html, "Play").contains("disabled=true"));
    assert!(html.contains("00:00 / --:--"), "{html}");

    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    let html = h.html();
    assert!(!tag(&html, "Pause").contains("disabled"));
    assert!(html.contains("/ 00:03"), "{html}");

    h.act(|p| {
        p.toggle_mute();
        p.set_speed(1.5);
        p.open_menu(Menu::Speed);
    });
    let html = h.html();
    assert!(tag(&html, "Mute").contains("aria-pressed=\"true\""));
    assert!(tag(&html, "Speed: 1.5x").contains("aria-expanded=\"true\""));
    assert!(
        html.contains("class=\"popup"),
        "the speed menu shows: {html}"
    );

    h.act(|p| p.open_menu(Menu::Visuals));
    let html = h.html();
    assert!(tag(&html, "Visuals").contains("aria-expanded=\"true\""));
    assert!(html.contains("Hide video"), "{html}");

    h.act(|p| p.open_menu(Menu::Captions));
    let html = h.html();
    assert!(html.contains("Load subtitles"), "{html}");
}

#[test]
fn the_top_bar_names_the_track_and_opens_details_and_help() {
    let mut h = Harness::showing(|| rsx! { TopBar {} });
    let song = h.media.tagged_flac("song.flac");
    let tone = h.media.tone("tone.wav", 0.4);
    h.add(vec![song, tone]);
    h.run_until("the tags are read", |p| {
        p.playlist
            .peek()
            .current()
            .is_some_and(|e| e.meta().is_some())
    });
    let html = h.html();
    assert!(
        html.contains("Band – Song") && html.contains("1 / 2"),
        "{html}"
    );
    for label in ["Playlist", "Track details", "Help", "Minimize", "Close"] {
        tag(&html, label);
    }

    h.act(|p| p.open_menu(Menu::Info));
    h.run_until("the cover shows", |p| p.cover.peek().is_some());
    let html = h.html();
    for detail in ["Album", "3 / 12", "mono", "44.1 kHz", "alt=\"Cover\""] {
        assert!(html.contains(detail), "no {detail} in {html}");
    }

    h.act(|p| p.open_menu(Menu::Help));
    let html = h.html();
    assert!(html.contains("FFplayx"), "{html}");
    assert_eq!(html.matches("<dt>").count(), crate::keys::ALL.len());

    h.act(|p| p.jump(1));
    h.run_until("the playlist ends", |p| {
        p.playlist.peek().current().is_none()
    });
    let html = h.html();
    assert!(
        html.contains("Finished") && html.contains("– / 2"),
        "{html}"
    );
}

#[test]
fn the_playlist_panel_lists_entries_skips_and_choices() {
    let mut h = Harness::showing(|| rsx! { PlaylistPanel {} });
    assert!(h.html().contains("Empty"));

    let broken = h.media.write("0-broken.wav", "not audio\n");
    let first = h.media.tone("1-first.wav", 3.0);
    let second = h.media.tone("2-second.wav", 3.0);
    h.add(vec![broken, first, second]);
    h.run_until("the first good entry plays", |p| {
        p.playlist.peek().position() == 1 && ready(p)
    });
    let html = h.html();
    for name in ["0-broken", "1-first", "2-second", "skipped: "] {
        assert!(html.contains(name), "no {name} in {html}");
    }

    let first_id = h.act(|p| p.playlist.peek().items().nth(1).map(|e| e.id).unwrap());
    h.act(|p| {
        p.start_deleting();
        p.toggle_selected(first_id);
    });
    // The entry that cannot play is chosen to start with.
    let html = h.html();
    assert!(
        html.contains("Chosen: 2") && html.contains("Select all"),
        "{html}"
    );
    h.act(|p| p.delete_selected());
    let html = h.html();
    assert!(
        !html.contains("0-broken") && !html.contains("1-first"),
        "{html}"
    );
}

#[test]
fn a_playlist_with_missing_files_says_so_in_the_panel() {
    let mut h = Harness::showing(|| rsx! { PlaylistPanel {} });
    h.media.tone("a.wav", 1.0);
    let list = h.media.write("list.m3u8", "#EXTM3U\na.wav\ngone.wav\n");
    h.add(vec![list]);
    h.run_until("the playlist imports", |p| p.playlist.peek().len() == 2);
    let html = h.html();
    assert!(html.contains("Files not found: 1"), "{html}");
    assert!(html.contains("Add their folder"), "{html}");
}

#[test]
fn the_overlays_show_notices_messages_and_captions() {
    let mut h = Harness::showing(|| {
        rsx! {
            Alerts {}
            Captions {}
        }
    });
    let html = h.html();
    assert!(html.contains("class=\"captions\" hidden=true"), "{html}");

    h.act(|p| p.cycle_ab_loop());
    let html = h.html();
    assert!(html.contains("open something to play first"), "{html}");

    let clip = h.media.clip("clip.mkv");
    h.add(vec![clip]);
    h.run_until("the cue shows", |p| p.current_caption() == "Hello");
    let html = h.html();
    assert!(html.contains(">Hello</div>"), "{html}");

    h.add(vec![h.media.write("notes.txt", "not media\n")]);
    h.act(|p| p.clear());
    h.add(vec![h.media.write("more.txt", "not media\n")]);
    let html = h.html();
    assert!(html.contains("no playable files found"), "{html}");
}

#[test]
fn the_end_of_the_playlist_is_said_to_a_screen_reader_alone() {
    let mut h = Harness::showing(|| rsx! { Alerts {} });
    let tone = h.media.tone("tone.wav", 0.4);
    h.add(vec![tone]);
    h.run_until("the playlist ends", |p| p.playlist.peek().finished());
    let html = h.html();
    assert!(
        html.contains("class=\"announce\">The playlist has played to its end</span>"),
        "{html}"
    );
    assert!(
        !html.contains("class=\"message"),
        "nothing stays in sight: {html}"
    );

    h.act(|p| p.play());
    h.run_until("it plays again", |p| !p.playlist.peek().finished());
    assert!(!h.html().contains("announce"));
}

#[test]
fn the_add_menu_and_the_address_dialog_offer_their_choices() {
    let mut h = Harness::showing(|| {
        rsx! {
            AddMenu {}
            UrlDialog {}
        }
    });
    let html = h.html();
    for choice in ["Files", "Folder", "URL"] {
        assert!(html.contains(choice), "no {choice} in {html}");
    }
    h.act(|p| p.open_menu(Menu::Url));
    let html = h.html();
    tag(&html, "Web address");
}

#[test]
fn the_statistics_show_the_sections_of_what_plays() {
    let mut h = Harness::showing(|| rsx! { crate::stats::Stats {} });
    let tone = h.media.tone("tone.wav", 3.0);
    h.add(vec![tone]);
    h.run_until("tone ready", ready);
    let html = h.html();
    tag(&html, "Statistics");
    assert!(
        html.contains("<h3>Source</h3>") && html.contains("tone.wav"),
        "{html}"
    );
}
