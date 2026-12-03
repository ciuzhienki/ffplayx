//! Reading the subtitle streams of a source ahead of playback, so that they can show earlier
//! than their time, as VLC shows them with a negative subtitle delay.
//!
//! Playback reads a subtitle packet only when it reaches it in the source, next to the sound
//! and picture of the same time; a cue due a few seconds before then would come too late. A
//! thread of its own opens the source a second time with every other stream discarded, and
//! reads it ahead: with cues minutes apart, reaching the next one reads minutes of the file,
//! which would hold up the sound if the decoding thread did it.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};

use ffmpeg::format::context::Input;
use ffmpeg::{Discard, Packet};
use ffmpeg_next as ffmpeg;

use super::media::{OpenedMedia, SubStream};
use super::subtitles::{self, EmbeddedCue, EmbeddedTrack};
use crate::noted::OrNote;

/// The reading thread of a source; it stops once this is dropped.
pub(super) struct SubtitleAhead {
    shared: Arc<(Mutex<Wanted>, Condvar)>,
}

/// What playback asks of the reading thread, and what it found.
struct Wanted {
    /// Read packets up to this time, in seconds.
    until: f64,
    /// Start reading again from this time.
    seek: Option<f64>,
    /// Cues read and not taken yet.
    found: Vec<EmbeddedCue>,
    stop: bool,
}

impl SubtitleAhead {
    /// Starts reading the text subtitle `tracks` of `source` from `from` seconds, or returns
    /// `None` without any.
    pub(super) fn open(source: &str, tracks: &[EmbeddedTrack], from: f64) -> Option<Self> {
        if tracks.is_empty() {
            return None;
        }
        let shared = Arc::new((
            Mutex::new(Wanted {
                until: from,
                seek: Some(from),
                found: Vec::new(),
                stop: false,
            }),
            Condvar::new(),
        ));
        let source = source.to_string();
        let wanted: Vec<usize> = tracks.iter().map(|t| t.stream_index).collect();
        let thread_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("ffplayx-subtitles".into())
            .spawn(move || {
                if let Some(mut reader) = Reader::open(&source, &wanted) {
                    reader.run(&thread_shared);
                }
            })
            .ok()?;
        Some(Self { shared })
    }

    /// Starts reading again from `to` seconds, as after a seek.
    pub(super) fn seek(&self, to: f64) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut wanted) = lock.lock() {
            wanted.seek = Some(to);
            wanted.until = to;
            wanted.found.clear();
        }
        wake.notify_one();
    }

    /// Asks for the cues up to `until` seconds, and adds those read so far to `cues` unless
    /// playback has decoded them already.
    fn take(&self, until: f64, cues: &mut Vec<EmbeddedCue>) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut wanted) = lock.lock() {
            wanted.until = until;
            for cue in wanted.found.drain(..) {
                if !cues.iter().any(|c| same_cue(c, &cue)) {
                    cues.push(cue);
                }
            }
        }
        wake.notify_one();
    }
}

impl Drop for SubtitleAhead {
    fn drop(&mut self) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut wanted) = lock.lock() {
            wanted.stop = true;
        }
        wake.notify_one();
    }
}

/// The second reading of a source, which the thread owns.
struct Reader {
    input: Input,
    decoders: HashMap<usize, SubStream>,
    /// The time of the newest packet read, in seconds.
    read_to: f64,
    eof: bool,
}

impl Reader {
    fn open(source: &str, wanted: &[usize]) -> Option<Self> {
        let mut input = ffmpeg::format::input(&source).ok()?;
        let mut decoders = HashMap::new();
        for index in 0..input.nb_streams() as usize {
            let Some(mut stream) = input.stream_mut(index) else {
                continue;
            };
            if !wanted.contains(&index) {
                // SAFETY: the stream belongs to `input`, which outlives this write.
                unsafe { (*stream.as_mut_ptr()).discard = Discard::All.into() };
                continue;
            }
            let time_base = stream.time_base();
            if let Ok(context) =
                ffmpeg::codec::context::Context::from_parameters(stream.parameters())
                && let Ok(decoder) = context.decoder().subtitle()
            {
                decoders.insert(index, SubStream { time_base, decoder });
            }
        }
        (!decoders.is_empty()).then_some(Self {
            input,
            decoders,
            read_to: f64::NEG_INFINITY,
            eof: false,
        })
    }

    /// Reads one packet at a time while playback wants more, until it stops.
    fn run(&mut self, shared: &(Mutex<Wanted>, Condvar)) {
        let (lock, wake) = shared;
        loop {
            let seek = {
                let Ok(mut wanted) = lock.lock() else {
                    return;
                };
                while !wanted.stop
                    && wanted.seek.is_none()
                    && (self.eof || self.read_to > wanted.until)
                {
                    wanted = match wake.wait(wanted) {
                        Ok(wanted) => wanted,
                        Err(_) => return,
                    };
                }
                if wanted.stop {
                    return;
                }
                wanted.seek.take()
            };
            if let Some(to) = seek {
                self.seek(to);
            }
            if let Some(cue) = self.read_packet()
                && let Ok(mut wanted) = lock.lock()
                && wanted.seek.is_none()
            {
                wanted.found.push(cue);
            }
        }
    }

    fn seek(&mut self, to: f64) {
        let ts = (to.max(0.0) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
        if self.input.seek(ts, ..ts).is_err() {
            // The cues then come as playback reads them.
            self.input
                .seek(ts, ts..)
                .or_note("seek the subtitles read ahead");
        }
        for sub in self.decoders.values_mut() {
            sub.decoder.flush();
        }
        self.read_to = f64::NEG_INFINITY;
        self.eof = false;
    }

    /// Reads the next packet, and returns the cue it holds.
    fn read_packet(&mut self) -> Option<EmbeddedCue> {
        let mut packet = Packet::empty();
        if packet.read(&mut self.input).is_err() {
            self.eof = true;
            return None;
        }
        let index = packet.stream();
        let sub = self.decoders.get_mut(&index)?;
        if let Some(pts) = packet.pts() {
            let tb = sub.time_base;
            self.read_to =
                pts as f64 * f64::from(tb.numerator()) / f64::from(tb.denominator().max(1));
        }
        subtitles::decode_packet(&mut sub.decoder, &packet, index, sub.time_base)
    }
}

/// How long a cue stays known after it ends, in seconds, for a change of delay.
pub(super) const CUE_KEPT: f64 = 5.0;

/// Starts reading the subtitles of `media` again a little before the time they show at
/// `clock` with `delay`, as cues already passed over or not read yet may show now; with no
/// delay, it stops.
pub(super) fn follow_delay(
    ahead: &mut Option<SubtitleAhead>,
    media: &OpenedMedia,
    clock: f64,
    delay: f64,
) {
    if delay == 0.0 {
        *ahead = None;
        return;
    }
    let from = (clock - delay - CUE_KEPT).max(0.0);
    match ahead {
        Some(ahead) => ahead.seek(from),
        // A web address would be fetched twice; it shows the cues that playback reads.
        None if media.source.contains("://") => {}
        None => *ahead = SubtitleAhead::open(&media.source, &media.subtitle_tracks, from),
    }
}

/// Reads subtitles ahead as `delay` needs, forgets cues long past, and returns the text of
/// each stream that shows at `clock`, `delay` seconds after its time.
pub(super) fn active_cues(
    ahead: Option<&SubtitleAhead>,
    cues: &mut Vec<EmbeddedCue>,
    clock: f64,
    delay: f64,
) -> Vec<(usize, String)> {
    let shown = clock - delay;
    if let Some(ahead) = ahead {
        ahead.take(shown + 1.0, cues);
    }
    let oldest = shown.min(clock) - CUE_KEPT;
    cues.retain(|c| c.end >= oldest);
    cues.iter()
        .filter(|c| c.start <= shown && shown <= c.end)
        .map(|c| (c.stream_index, c.text.clone()))
        .collect()
}

/// Returns whether `a` and `b` are the same cue, which playback and the reading ahead both
/// found.
pub(super) fn same_cue(a: &EmbeddedCue, b: &EmbeddedCue) -> bool {
    a.stream_index == b.stream_index && (a.start - b.start).abs() < 0.001 && a.text == b.text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: f64, text: &str) -> EmbeddedCue {
        EmbeddedCue {
            stream_index: 2,
            start,
            end: start + 1.0,
            text: text.to_string(),
        }
    }

    #[test]
    fn a_delay_shows_cues_later_or_earlier() {
        let mut cues = vec![cue(5.0, "five"), cue(9.0, "nine")];
        assert_eq!(active_cues(None, &mut cues, 7.5, 2.0), [(2, "five".into())]);
        assert_eq!(
            active_cues(None, &mut cues, 6.0, -3.0),
            [(2, "nine".into())]
        );
        assert!(active_cues(None, &mut cues, 5.5, 0.0).len() == 1);
    }

    #[test]
    fn cues_long_past_are_forgotten_but_kept_for_a_delay() {
        let mut cues = vec![cue(1.0, "one"), cue(20.0, "twenty")];
        active_cues(None, &mut cues, 10.0, 0.0);
        assert_eq!(cues.len(), 1);
        let mut cues = vec![cue(1.0, "one"), cue(20.0, "twenty")];
        active_cues(None, &mut cues, 10.0, 8.0);
        assert_eq!(cues.len(), 2);
    }
}
