//! What a load does alike on both platforms: forgetting the last track, and taking what the new one tells of itself.

use dioxus::prelude::*;

use super::{Player, format_time};
use crate::i18n::t;

impl Player {
    /// Forgets what belongs to the track before, but its picture, and shows the cover of the new one.
    pub(super) fn reset_track(mut self) {
        self.subtitles.set(Vec::new());
        self.caption.set(None);
        self.subtitle_delay.set(0.0);
        if self.ab_loop.peek().is_some() {
            self.ab_loop.set(None);
        }
        self.show_cover();
    }

    /// Ends the wait for a new source once it plays, and with it the skips and errors before it; later calls, as after seeks and stalls, change nothing about them.
    pub(super) fn end_loading(mut self) {
        if !*self.loading.peek() {
            return;
        }
        self.loading.set(false);
        if !self.skipped.peek().is_empty() {
            self.skipped.set(Vec::new());
        }
        if self.message.peek().is_some() {
            self.message.set(None);
        }
    }

    pub(super) fn set_has_picture(mut self, on: bool) {
        if on != *self.has_picture.peek() {
            self.has_picture.set(on);
            self.sync_layers();
        }
    }

    /// Takes the length that the new source gives, for its entry too, and jumps to the start asked for. That start belongs to the first track that loads, so one that is missing or cannot play passes it on.
    pub(super) fn take_duration(mut self, duration: f64) {
        self.duration.set(duration);
        let position = self.playlist.peek().position();
        let known = Some(duration).filter(|d| d.is_finite());
        let changed = |e: &super::Entry| known.is_some() && e.duration != known;
        let changed = self
            .playlist
            .peek()
            .items()
            .nth(position)
            .is_some_and(changed);
        if changed && let Some(entry) = self.playlist.write().items_mut().nth(position) {
            entry.duration = known;
        }
        let start = *self.pending_start.peek();
        let Some(start) = start else {
            return;
        };
        self.pending_start.set(None);
        if known.is_none() {
            self.warn(t!("this media has no known length to jump in"));
        } else if start >= duration {
            self.warn(t!(
                "start time {time} is past the end of the track ({length})",
                time = format_time(start),
                length = format_time(duration)
            ));
        } else {
            self.seek_to(start);
        }
    }
}
