//! The state of playback that the decoding thread keeps for the player to poll.

use super::media::Contents;
use super::problems::{Failure, Warning};

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub track_seq: u64,
    pub ready: bool,
    pub paused: bool,
    pub ended: bool,
    pub position: f64,
    pub duration: f64,
    pub has_picture: bool,
    /// The width and height at which the picture is seen, unscaled.
    pub video_size: Option<(u32, u32)>,
    pub video_queue_len: usize,
    pub audio_queued_frames: usize,
    pub contents: Contents,
    pub audio_stream: Option<usize>,
    /// The time between two frames of the picture, in seconds; `None` without a picture, or when the video does not give its frame rate.
    pub frame_step: Option<f64>,
    /// The time of the frame of the picture that shows, in seconds.
    pub shown: Option<f64>,
    pub active_cues: Vec<(usize, String)>,
    /// How many frames of the picture were passed over, late, since the source opened.
    pub frames_dropped: u64,
    /// The time of the frame shown last less the clock, in seconds.
    pub av_diff: Option<f64>,
    /// Why the load of this sequence id cannot play.
    pub error: Option<(u64, Failure)>,
    /// What the load of each sequence id lacks, or why it stopped, until the player takes them.
    pub warnings: Vec<(u64, Warning)>,
    pub audio_warning: Option<String>,
    /// How many commands the decoding thread has handled.
    pub handled: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            track_seq: 0,
            ready: false,
            paused: true,
            ended: false,
            position: 0.0,
            duration: f64::NAN,
            has_picture: false,
            video_size: None,
            video_queue_len: 0,
            audio_queued_frames: 0,
            contents: Contents::default(),
            audio_stream: None,
            frame_step: None,
            shown: None,
            active_cues: Vec::new(),
            frames_dropped: 0,
            av_diff: None,
            error: None,
            warnings: Vec::new(),
            audio_warning: None,
            handled: 0,
        }
    }
}

impl Snapshot {
    pub(super) fn playing(&self) -> bool {
        self.ready && !self.paused && !self.ended
    }

    /// Forgets the source for that of the load `seq`, but nothing that concerns more than one source.
    pub(super) fn reset(&mut self, seq: u64) {
        *self = Self {
            track_seq: seq,
            warnings: std::mem::take(&mut self.warnings),
            audio_warning: self.audio_warning.take(),
            handled: self.handled,
            ..Self::default()
        };
    }

    /// A cue usually spans hundreds of decoding steps. Keep its storage until it disappears.
    pub(super) fn show_cues<'a>(&mut self, cues: impl IntoIterator<Item = (usize, &'a str)>) {
        let mut count = 0;
        for (stream, text) in cues {
            if let Some((index, line)) = self.active_cues.get_mut(count) {
                *index = stream;
                if line != text {
                    text.clone_into(line);
                }
            } else {
                self.active_cues.push((stream, text.to_owned()));
            }
            count += 1;
        }
        self.active_cues.truncate(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_source_keeps_only_what_concerns_all_of_them() {
        let mut snap = Snapshot {
            track_seq: 1,
            ready: true,
            paused: false,
            position: 7.0,
            warnings: vec![(1, Warning::NoSound("broken".into()))],
            audio_warning: Some("no device".into()),
            handled: 5,
            ..Snapshot::default()
        };
        snap.reset(2);
        assert_eq!((snap.track_seq, snap.handled), (2, 5));
        assert!(!snap.playing() && snap.position == 0.0 && snap.duration.is_nan());
        assert_eq!(
            (snap.warnings.len(), snap.audio_warning.is_some()),
            (1, true)
        );
    }

    #[test]
    fn unchanged_cues_keep_their_storage_and_ended_cues_leave() {
        let mut snap = Snapshot::default();
        snap.show_cues([(1, "first"), (2, "second")]);
        let line = snap.active_cues[0].1.as_ptr();
        snap.show_cues([(1, "first")]);
        assert_eq!(snap.active_cues, [(1, "first".into())]);
        assert_eq!(snap.active_cues[0].1.as_ptr(), line);
        snap.show_cues([(3, "next")]);
        assert_eq!(snap.active_cues, [(3, "next".into())]);
        snap.show_cues([]);
        assert!(snap.active_cues.is_empty());
    }
}
