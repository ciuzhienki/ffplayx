//! What goes wrong in the engine, for the player to say: a source that cannot open, and the warnings of one that plays with less than it has, or stops early.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ffmpeg::format::context::Input;
use ffmpeg_next as ffmpeg;

/// How long a read of a web address waits for the server before it fails, in seconds.
pub const NETWORK_TIMEOUT_S: u64 = 15;

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The server sent nothing for [`NETWORK_TIMEOUT_S`].
    TimedOut,
    /// A newer request took the place of the source; there is nothing to say.
    Superseded,
    Other(String),
}

impl From<ffmpeg::Error> for Failure {
    fn from(err: ffmpeg::Error) -> Self {
        match err {
            ffmpeg::Error::Exit => Self::Superseded,
            ffmpeg::Error::Other { errno } if errno == ffmpeg::util::error::ETIMEDOUT => {
                Self::TimedOut
            }
            err => Self::Other(err.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// Reading failed partway, so the source ends here.
    Stopped(Failure),
    /// The picture cannot be decoded, so only the sound plays.
    NoPicture(String),
    /// The sound cannot be decoded, so only the picture plays.
    NoSound(String),
    /// The subtitle stream of this index cannot be decoded, so it shows nothing.
    NoSubtitles(usize, String),
    /// The audio stream of this index cannot be decoded, so the one before plays on.
    AudioStream(usize, String),
    /// The source cannot move to the time asked for, so it plays on from where it was.
    Seek(String),
}

/// Which load the player wants now, so that one still opening can stop: FFmpeg asks while it waits for a server, and the decoding thread cannot read commands then.
#[derive(Clone, Default)]
pub(super) struct Wanted(Arc<AtomicU64>);

impl Wanted {
    /// Asks for the load `seq`; 0 asks for none.
    pub(super) fn set(&self, seq: u64) {
        self.0.store(seq, Ordering::Relaxed);
    }

    /// Returns what FFmpeg calls to know whether to stop reading for the load `seq`.
    fn stop_unless(&self, seq: u64) -> impl FnMut() -> bool + Send + 'static {
        let wanted = Arc::clone(&self.0);
        move || wanted.load(Ordering::Relaxed) != seq
    }
}

pub(super) fn open_input(source: &str, wanted: &Wanted, seq: u64) -> Result<Input, Failure> {
    ffmpeg::format::input_with_interrupt_and_dictionary(
        &source,
        wanted.stop_unless(seq),
        timeout_options(),
    )
    .map_err(Failure::from)
}

pub(super) fn open_input_alone(source: &str) -> Result<Input, Failure> {
    ffmpeg::format::input_with_dictionary(&source, timeout_options()).map_err(Failure::from)
}

fn timeout_options() -> ffmpeg::Dictionary<'static> {
    let mut options = ffmpeg::Dictionary::new();
    options.set("rw_timeout", &(NETWORK_TIMEOUT_S * 1_000_000).to_string());
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_errors_become_failures() {
        assert_eq!(Failure::from(ffmpeg::Error::Exit), Failure::Superseded);
        let timeout = ffmpeg::Error::Other {
            errno: ffmpeg::util::error::ETIMEDOUT,
        };
        assert_eq!(Failure::from(timeout), Failure::TimedOut);
        let other = Failure::from(ffmpeg::Error::InvalidData);
        assert_eq!(
            other,
            Failure::Other(ffmpeg::Error::InvalidData.to_string())
        );
    }
}
