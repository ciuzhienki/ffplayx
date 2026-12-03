//! The audio streams and the chapters of the source that plays, on desktop, where FFmpeg
//! reads them; browsers tell neither.

use dioxus::prelude::*;

use super::Player;
use crate::i18n::t;

/// How far into a chapter going back returns to its start rather than to the one before.
const CHAPTER_RESTART: f64 = 3.0;

impl Player {
    /// Plays the next audio stream of the source, after the last the first.
    pub fn cycle_audio(self) {
        let tracks = self.contents.peek().audio.clone();
        if tracks.len() < 2 {
            self.say(t!("no other audio track"));
            return;
        }
        let current = *self.audio_stream.peek();
        let at = tracks
            .iter()
            .position(|t| Some(t.stream_index) == current)
            .map_or(0, |i| (i + 1) % tracks.len());
        let Some(track) = tracks.get(at) else {
            return;
        };
        if let Some(engine) = self.engine.peek().as_ref() {
            engine.select_audio(track.stream_index);
            self.wake_poll();
        }
        self.say(t!(
            "audio track {index} of {count}: {label}",
            index = at + 1,
            count = tracks.len(),
            label = track.label.as_str()
        ));
    }

    /// Goes to the start of the next chapter, or of this one or the one before it.
    pub fn step_chapter(self, forward: bool) {
        let chapters = self.contents.peek().chapters.clone();
        if chapters.is_empty() {
            self.say(t!("no chapters"));
            return;
        }
        let starts: Vec<f64> = chapters.iter().map(|c| c.start).collect();
        let target = chapter_to(&starts, self.live_position(), forward);
        let Some(chapter) = chapters.get(target) else {
            self.say(t!("no chapter after this one"));
            return;
        };
        self.seek_to(chapter.start);
        let title = if chapter.title.is_empty() {
            crate::player::format_time(chapter.start)
        } else {
            chapter.title.clone()
        };
        self.say(t!(
            "chapter {index} of {count}: {title}",
            index = target + 1,
            count = chapters.len(),
            title
        ));
    }
}

/// Returns the index of the chapter to go to from `now` among chapters starting at `starts`:
/// the next one, or back to the start of this one, or, near its start, of the one before.
/// The index is past the last chapter when there is no next one.
fn chapter_to(starts: &[f64], now: f64, forward: bool) -> usize {
    // The chapter that plays: the last that starts before now.
    let current = starts.iter().rposition(|&start| start <= now + 0.01);
    match (current, forward) {
        (Some(i), true) => i + 1,
        (None, _) => 0,
        (Some(i), false) if starts.get(i).is_some_and(|&s| now - s > CHAPTER_RESTART) => i,
        (Some(i), false) => i.saturating_sub(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTS: [f64; 3] = [0.0, 60.0, 120.0];

    #[test]
    fn forward_goes_to_the_next_chapter_or_past_the_last() {
        assert_eq!(chapter_to(&STARTS, 10.0, true), 1);
        assert_eq!(chapter_to(&STARTS, 60.0, true), 2);
        assert_eq!(chapter_to(&STARTS, 130.0, true), 3);
    }

    #[test]
    fn back_restarts_the_chapter_unless_it_just_started() {
        assert_eq!(chapter_to(&STARTS, 90.0, false), 1);
        assert_eq!(chapter_to(&STARTS, 61.0, false), 0);
        assert_eq!(chapter_to(&STARTS, 1.0, false), 0);
    }
}
