//! A play queue with shuffle and repeat.

pub mod format;

/// Audio and video file extensions the player takes as media.
const MEDIA_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "wav", "aac", "m4a", "opus", "wma", "aiff", "ape", "mka", "webm", "mp4",
    "m4v", "mkv", "mov", "ogv",
];

/// Returns whether `name` has an extension the player lists as media, ignoring case.
pub fn has_media_extension(name: &str) -> bool {
    extension(name).is_some_and(|ext| MEDIA_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// Returns the text after the last dot of the last path component, if any.
pub fn extension(name: &str) -> Option<&str> {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.rsplit_once('.').map(|(_, ext)| ext)
}

/// What happens when a track ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    /// Stop after the last track.
    #[default]
    Off,
    /// Start over after the last track.
    All,
    /// Play the current track again.
    One,
}

impl Repeat {
    /// Returns the next mode in the order off, all, one.
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// A queue of items in play order and the position of the one playing.
///
/// Each item has a sort key, normally its path. Without shuffle, new items are queued in key
/// order, so a folder plays in path order. Toggling shuffle reorders only the items after the
/// current one, so played items keep their place. With shuffle on, each pass after the first
/// gets a new order.
#[derive(Debug)]
pub struct Playlist<T> {
    queue: Vec<(String, T)>,
    /// Position in `queue`; equal to `queue.len()` once playback has finished.
    index: usize,
    shuffle: bool,
    repeat: Repeat,
}

impl<T> Playlist<T> {
    /// Creates an empty playlist; `shuffle` applies to items added later.
    pub fn new(shuffle: bool) -> Self {
        Self {
            queue: Vec::new(),
            index: 0,
            shuffle,
            repeat: Repeat::Off,
        }
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Returns the 0-based position of the current item; `len()` once finished.
    pub fn position(&self) -> usize {
        self.index
    }

    /// Returns the item to play, or `None` once playback has finished.
    pub fn current(&self) -> Option<&T> {
        self.queue.get(self.index).map(|(_, item)| item)
    }

    /// Returns the items in play order.
    pub fn items(&self) -> impl Iterator<Item = &T> {
        self.queue.iter().map(|(_, item)| item)
    }

    /// Returns the items in play order, for updates that keep the order.
    pub fn items_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.queue.iter_mut().map(|(_, item)| item)
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    /// Queues `items` at the end, sorted by key, or shuffled when shuffle is on.
    ///
    /// `random` must return values in [0, 1).
    pub fn append(&mut self, mut items: Vec<(String, T)>, random: &mut impl FnMut() -> f64) {
        items.sort_by(|a, b| a.0.cmp(&b.0));
        if self.shuffle {
            shuffle_in_place(&mut items, random);
        }
        self.queue.extend(items);
    }

    /// Moves to the next item that `playable` accepts, as the `n` key does, skipping the
    /// others; repeat-one does not apply.
    ///
    /// Past the last item, playback finishes, or with repeat-all starts a new pass, which
    /// shuffle reorders. Playback finishes when no item is playable.
    pub fn next_playable(
        &mut self,
        playable: impl Fn(&T) -> bool,
        random: &mut impl FnMut() -> f64,
    ) {
        let from = (self.index + 1).min(self.queue.len());
        if let Some(found) = self.find_playable(from, &playable) {
            self.index = found;
        } else if self.repeat == Repeat::All {
            self.first_playable(playable, random);
        } else {
            self.index = self.queue.len();
        }
    }

    /// Moves to the previous item that `playable` accepts, as the `p` key does; it stays
    /// put when there is none before, and leaves the finished state for the last one.
    pub fn previous_playable(&mut self, playable: impl Fn(&T) -> bool) {
        let before = self.queue.get(..self.index).unwrap_or(&self.queue);
        if let Some(found) = before.iter().rposition(|(_, item)| playable(item)) {
            self.index = found;
        }
    }

    /// Moves on after the current item ends: it stays with repeat-one, and otherwise moves to
    /// the next item that `playable` accepts.
    pub fn advance_playable(
        &mut self,
        playable: impl Fn(&T) -> bool,
        random: &mut impl FnMut() -> f64,
    ) {
        if self.repeat != Repeat::One {
            self.next_playable(playable, random);
        }
    }

    /// Starts a new pass at the first item that `playable` accepts, or finishes when none
    /// does.
    ///
    /// With shuffle on, the pass gets a new order, as `mpv` does when a looping playlist starts
    /// over, and the item that played last does not come first again.
    pub fn first_playable(
        &mut self,
        playable: impl Fn(&T) -> bool,
        random: &mut impl FnMut() -> f64,
    ) {
        if self.shuffle && self.queue.len() > 1 {
            let last = self.index.min(self.queue.len() - 1);
            self.queue.swap(0, last);
            if let Some(rest) = self.queue.get_mut(1..) {
                shuffle_in_place(rest, random);
            }
            // Swapping the last item with a uniform pick from the rest gives every order
            // in which it is not first the same chance.
            let rest = self.queue.len() - 1;
            let j = 1 + ((random() * rest as f64) as usize).min(rest - 1);
            self.queue.swap(0, j);
        }
        self.index = self.find_playable(0, &playable).unwrap_or(self.queue.len());
    }

    /// Returns the position of the first item from `from` on that `playable` accepts.
    fn find_playable(&self, from: usize, playable: &impl Fn(&T) -> bool) -> Option<usize> {
        self.queue
            .iter()
            .skip(from)
            .position(|(_, item)| playable(item))
            .map(|i| from + i)
    }

    /// Makes the item at `position` current.
    pub fn jump(&mut self, position: usize) {
        self.index = position.min(self.queue.len());
    }

    /// Moves the item at `from` to `to`, keeping the same item current.
    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.queue.len() || to >= self.queue.len() || from == to {
            return;
        }
        let item = self.queue.remove(from);
        self.queue.insert(to, item);
        if self.index == from {
            self.index = to;
        } else if from < self.index && to >= self.index {
            self.index -= 1;
        } else if from > self.index && to <= self.index {
            self.index += 1;
        }
    }

    /// Removes every item for which `remove` returns true and returns how many it removed.
    ///
    /// When the current item goes, the next remaining one becomes current.
    pub fn remove_where(&mut self, mut remove: impl FnMut(&T) -> bool) -> usize {
        let before = self.queue.len();
        let mut kept_before_current = 0;
        let mut position = 0;
        self.queue.retain(|(_, item)| {
            let keep = !remove(item);
            if keep && position < self.index {
                kept_before_current += 1;
            }
            position += 1;
            keep
        });
        self.index = kept_before_current;
        before - self.queue.len()
    }

    /// Toggles shuffle and returns the new state.
    ///
    /// Turning it on shuffles the items after the current one; turning it off puts them
    /// back in key order. Items already played keep their place.
    pub fn toggle_shuffle(&mut self, random: &mut impl FnMut() -> f64) -> bool {
        self.shuffle = !self.shuffle;
        let split = (self.index + 1).min(self.queue.len());
        let Some(remaining) = self.queue.get_mut(split..) else {
            return self.shuffle;
        };
        if self.shuffle {
            shuffle_in_place(remaining, random);
        } else {
            remaining.sort_by(|a, b| a.0.cmp(&b.0));
        }
        self.shuffle
    }
}

/// Shuffles `values` uniformly with the Fisher-Yates algorithm.
fn shuffle_in_place<T>(values: &mut [T], random: &mut impl FnMut() -> f64) {
    for i in (1..values.len()).rev() {
        let j = ((random() * (i + 1) as f64) as usize).min(i);
        values.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic stand-in for `Math.random`.
    fn lcg() -> impl FnMut() -> f64 {
        let mut state: u64 = 42;
        move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn list(shuffle: bool) -> Playlist<&'static str> {
        let mut playlist = Playlist::new(shuffle);
        let items = ["c", "a", "d", "b"].map(|s| (s.to_string(), s)).to_vec();
        playlist.append(items, &mut lcg());
        playlist
    }

    fn play_order(playlist: &mut Playlist<&'static str>) -> Vec<&'static str> {
        let mut seen = Vec::new();
        while let Some(&item) = playlist.current() {
            seen.push(item);
            playlist.advance_playable(|_| true, &mut lcg());
        }
        seen
    }

    fn queue(playlist: &Playlist<&'static str>) -> Vec<&'static str> {
        playlist.items().copied().collect()
    }

    #[test]
    fn plays_in_order_or_shuffled_and_restarts_after_finishing() {
        let mut playlist = list(false);
        assert_eq!(play_order(&mut playlist), ["a", "b", "c", "d"]);
        assert!(playlist.current().is_none());
        playlist.first_playable(|_| true, &mut lcg());
        assert_eq!(play_order(&mut playlist), ["a", "b", "c", "d"]);

        let mut playlist = list(true);
        let first = play_order(&mut playlist);
        let mut sorted = first.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, ["a", "b", "c", "d"]);
        assert!(playlist.current().is_none());
        playlist.first_playable(|_| true, &mut lcg());
        assert_ne!(playlist.current(), first.last());
        let mut again = play_order(&mut playlist);
        again.sort_unstable();
        assert_eq!(again, ["a", "b", "c", "d"]);
    }

    #[test]
    fn each_pass_of_a_shuffled_repeating_list_gets_a_new_order() {
        let mut playlist = list(true);
        playlist.set_repeat(Repeat::All);
        let random = &mut lcg();
        let mut passes = Vec::new();
        let mut last = None;
        for _ in 0..20 {
            let mut pass = Vec::new();
            for _ in 0..4 {
                pass.push(*playlist.current().unwrap());
                playlist.advance_playable(|_| true, random);
            }
            // The track that ended a pass does not start the next one.
            assert_ne!(last, Some(pass[0]));
            last = pass.last().copied();
            let mut sorted = pass.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, ["a", "b", "c", "d"]);
            passes.push(pass);
        }
        passes.sort();
        passes.dedup();
        assert!(passes.len() > 1, "every pass played in the same order");
    }

    #[test]
    fn repeat_modes_control_wrapping_and_track_end() {
        assert_eq!(Repeat::Off.cycle(), Repeat::All);
        assert_eq!(Repeat::All.cycle(), Repeat::One);
        assert_eq!(Repeat::One.cycle(), Repeat::Off);

        let mut playlist = list(false);
        playlist.set_repeat(Repeat::All);
        for _ in 0..4 {
            playlist.advance_playable(|_| true, &mut lcg());
        }
        assert_eq!(playlist.current(), Some(&"a"));

        playlist.set_repeat(Repeat::One);
        playlist.advance_playable(|_| true, &mut lcg());
        assert_eq!(playlist.current(), Some(&"a"));
        playlist.next_playable(|_| true, &mut lcg());
        assert_eq!(playlist.current(), Some(&"b"));
    }

    #[test]
    fn finished_playlist_resumes_on_previous_or_append() {
        let mut playlist = list(false);
        let _ = play_order(&mut playlist);
        playlist.previous_playable(|_| true);
        assert_eq!(playlist.current(), Some(&"d"));

        playlist.advance_playable(|_| true, &mut lcg());
        assert!(playlist.current().is_none());
        playlist.append(vec![("e".into(), "e")], &mut lcg());
        assert_eq!(playlist.current(), Some(&"e"));
    }

    #[test]
    fn toggling_shuffle_keeps_played_items_and_reorders_the_rest() {
        let mut playlist = list(false);
        playlist.next_playable(|_| true, &mut lcg());
        assert!(playlist.toggle_shuffle(&mut lcg()));
        assert_eq!(playlist.current(), Some(&"b"));
        assert_eq!(queue(&playlist)[..2], ["a", "b"]);

        assert!(!playlist.toggle_shuffle(&mut lcg()));
        assert_eq!(play_order(&mut playlist), ["b", "c", "d"]);
    }

    #[test]
    fn moving_items_keeps_the_current_item() {
        let mut playlist = list(false);
        playlist.jump(1);
        playlist.move_item(3, 0);
        assert_eq!(queue(&playlist), ["d", "a", "b", "c"]);
        assert_eq!(playlist.current(), Some(&"b"));
        playlist.move_item(2, 3);
        assert_eq!(queue(&playlist), ["d", "a", "c", "b"]);
        assert_eq!(playlist.current(), Some(&"b"));
        playlist.move_item(0, 3);
        assert_eq!(playlist.current(), Some(&"b"));
    }

    #[test]
    fn removing_several_items_keeps_or_advances_the_current_item() {
        let mut playlist = list(false);
        playlist.jump(1);
        assert_eq!(playlist.remove_where(|&s| s == "a" || s == "c"), 2);
        assert_eq!(queue(&playlist), ["b", "d"]);
        assert_eq!(playlist.current(), Some(&"b"));
        // Removing the current item makes the next remaining one current.
        let mut playlist = list(false);
        playlist.jump(1);
        playlist.remove_where(|&s| s == "b" || s == "c");
        assert_eq!(playlist.current(), Some(&"d"));
        // Removing the current last item finishes playback; removing all empties the list.
        playlist.remove_where(|&s| s == "d");
        assert!(playlist.current().is_none());
        playlist.remove_where(|_| true);
        assert!(playlist.is_empty() && playlist.position() == 0);
    }

    #[test]
    fn stepping_skips_items_that_cannot_play() {
        let playable = |s: &&str| *s != "b" && *s != "c";
        let mut playlist = list(false);
        let random = &mut lcg();
        playlist.next_playable(playable, random);
        assert_eq!(playlist.current(), Some(&"d"));
        playlist.previous_playable(playable);
        assert_eq!(playlist.current(), Some(&"a"));
        // Nothing playable before the first item: stay.
        playlist.previous_playable(playable);
        assert_eq!(playlist.current(), Some(&"a"));
        playlist.jump(3);
        playlist.advance_playable(playable, random);
        assert!(playlist.current().is_none());
        // Repeat-all wraps past the skipped items, and finishes when all are skipped.
        playlist.set_repeat(Repeat::All);
        playlist.jump(3);
        playlist.next_playable(playable, random);
        assert_eq!(playlist.current(), Some(&"a"));
        playlist.next_playable(|_| false, random);
        assert!(playlist.current().is_none());
        playlist.first_playable(|s| *s == "c", random);
        assert_eq!(playlist.current(), Some(&"c"));
    }

    #[test]
    fn media_extension_check_ignores_case_and_folders() {
        assert!(has_media_extension("song.FLAC"));
        assert!(has_media_extension("dir.v2/clip.mkv"));
        assert!(!has_media_extension("cover.jpg"));
        assert!(!has_media_extension("my.music/README"));
    }
}
