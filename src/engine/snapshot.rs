//! The state of playback that the decoding thread keeps for the player to poll.

use super::media::Contents;
use super::problems::{Failure, Warning};

/// Playback state snapshot polled by the UI.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub track_seq: u64,
    pub ready: bool,
    pub paused: bool,
    pub ended: bool,
    pub position: f64,
    pub duration: f64,
    pub has_picture: bool,
    pub video_size: Option<(u32, u32)>,
    pub video_queue_len: usize,
    pub audio_queued_frames: usize,
    /// The subtitle and audio streams and the chapters of the source.
    pub contents: Contents,
    /// The audio stream that plays.
    pub audio_stream: Option<usize>,
    /// The time between two frames of the picture, in seconds; `None` without a picture,
    /// or when the video does not give its frame rate.
    pub frame_step: Option<f64>,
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
            active_cues: Vec::new(),
            frames_dropped: 0,
            av_diff: None,
            error: None,
            warnings: Vec::new(),
            audio_warning: None,
        }
    }
}
