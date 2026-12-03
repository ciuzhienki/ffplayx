//! Editing the playlist: order, delete mode, clearing, shuffle, repeat, and the side it
//! floats on.

use std::collections::BTreeSet;

use dioxus::prelude::*;

use super::storage::{SHUFFLE_KEY, SIDE_KEY};
use super::{Entry, Menu, Player, Side};
use crate::hooks::random;
use crate::i18n::t;
use crate::playlist::{Playlist, Repeat};
#[cfg(feature = "web")]
use ffplayx::noted::OrNote;

impl Player {
    pub fn move_item(mut self, from: usize, to: usize) {
        self.playlist.write().move_item(from, to);
    }

    /// Enters delete mode, where rows are chosen before they are removed together. Entries
    /// that could not play start chosen.
    pub fn start_deleting(mut self) {
        let broken = self
            .playlist
            .peek()
            .items()
            .filter(|e| e.broken.is_some())
            .map(|e| e.id)
            .collect();
        self.selection.set(Some(broken));
    }

    pub fn stop_deleting(mut self) {
        self.selection.set(None);
    }

    /// Selects or deselects the entry `id` in delete mode.
    pub fn toggle_selected(mut self, id: u64) {
        if let Some(chosen) = self.selection.write().as_mut()
            && !chosen.remove(&id)
        {
            chosen.insert(id);
        }
    }

    /// Chooses every entry in delete mode, or none.
    pub fn select_all(mut self, all: bool) {
        let ids: BTreeSet<u64> = if all {
            self.playlist.peek().items().map(|e| e.id).collect()
        } else {
            BTreeSet::new()
        };
        if self.selection.peek().is_some() {
            self.selection.set(Some(ids));
        }
    }

    /// Removes the chosen entries and leaves delete mode.
    pub fn delete_selected(mut self) {
        let Some(chosen) = self.selection.take() else {
            return;
        };
        let current = self.playlist.peek().current().map(|e| e.id);
        let removed = self
            .playlist
            .write()
            .remove_where(|e| chosen.contains(&e.id));
        if removed == 0 {
            return;
        }
        self.say(t!("entries removed: {count}", count = removed));
        if self.playlist.peek().is_empty() {
            self.clear();
        } else if current.is_some_and(|id| chosen.contains(&id)) {
            // The next remaining entry took the removed one's place.
            let skip = self
                .playlist
                .peek()
                .current()
                .is_some_and(|e| !e.playable());
            if skip {
                self.playlist
                    .write()
                    .next_playable(Entry::playable, &mut random);
            }
            self.load_current();
        }
    }

    /// Stops playback and empties the playlist.
    pub fn clear(mut self) {
        #[cfg(feature = "web")]
        {
            if let Some(media) = self.video.peek().as_ref() {
                media.pause().or_note("pause the media");
                media
                    .remove_attribute("src")
                    .or_note("remove the media's source");
                media.load();
            }
            self.source.set(None);
        }
        #[cfg(feature = "desktop")]
        {
            if let Some(engine) = self.engine.peek().as_ref() {
                engine.stop();
            }
            self.video_size.set(None);
            self.active_seq.set(0);
            self.paused.set(true);
            self.active_cues.set(Vec::new());
        }
        self.loaded_entry.set(None);
        let shuffle = self.playlist.peek().shuffle();
        self.playlist.set(Playlist::new(shuffle));
        self.subtitles.set(Vec::new());
        self.caption.set(None);
        self.message.set(None);
        self.selection.set(None);
        if *self.menu.peek() == Some(Menu::Info) {
            self.close_menu();
        }
        self.has_picture.set(false);
        self.sync_layers();
        self.cover.set(None);
        self.position.set(0.0);
        self.duration.set(f64::NAN);
    }

    /// Moves the playlist to `side` and remembers it for the next visit.
    pub fn set_side(mut self, side: Side) {
        self.side.set(side);
        self.save_item(SIDE_KEY, side.name());
    }

    /// Shows or hides the playlist; hiding it leaves delete mode.
    pub fn toggle_playlist(mut self) {
        let show = !*self.show_playlist.peek();
        self.show_playlist.set(show);
        if !show {
            self.selection.set(None);
        }
    }

    /// Shows or hides the statistics panel.
    pub fn toggle_stats(mut self) {
        let show = !*self.show_stats.peek();
        self.show_stats.set(show);
    }

    pub fn toggle_shuffle(mut self) {
        let on = self.playlist.write().toggle_shuffle(&mut random);
        self.save_item(SHUFFLE_KEY, if on { "on" } else { "off" });
        self.say(if on {
            t!("shuffle on")
        } else {
            t!("shuffle off")
        });
    }

    pub fn set_repeat(mut self, repeat: Repeat) {
        self.playlist.write().set_repeat(repeat);
        self.say(match repeat {
            Repeat::Off => t!("repeat off"),
            Repeat::All => t!("loop on"),
            Repeat::One => t!("repeat one on"),
        });
    }

    /// Moves to the next repeat mode: off, loop all, repeat one.
    pub fn cycle_repeat(self) {
        let repeat = self.playlist.peek().repeat();
        self.set_repeat(repeat.cycle());
    }
}
