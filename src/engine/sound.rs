//! The sound of a source: its packets on their way through the decoder and the filter to the output.
//!
//! The output plays all that it is given without a pause, and the clock counts it. So the sound must fill the time of the source: where it has a hole, the output gets silence, and what comes too late for its place is dropped. Otherwise the picture would run ahead of the sound, or wait for a sound that never comes.

use ffmpeg::codec::context::Context;
use ffmpeg::format::stream::Stream;
use ffmpeg::frame;
use ffmpeg_next as ffmpeg;

use super::audio::AudioOut;
use super::line::{Line, Timing};
use super::tempo::AudioFilter;

/// How far the timestamps may stray from what was played, in seconds. They are often rounded, and a correction is heard.
const TOLERANCE_S: f64 = 0.1;

/// Timestamps that jump by more than this start anew, as in a recording that was cut together, rather than leave a hole.
const HOLE_S: f64 = 30.0;

/// How long before the place where playback starts decoding begins, in seconds: some codecs need what comes before.
const PREROLL_S: f64 = 1.0;

pub(super) struct AudioStream {
    pub(super) index: usize,
    pub(super) line: Line,
    pub(super) timing: Timing,
    /// The time that the next decoded sound has if nothing is missing before it.
    pub(super) due: f64,
    /// Why the sound cannot be made, until the player is told; silence plays instead.
    pub(super) failure: Option<String>,
    decoder: ffmpeg::decoder::Audio,
    filter: Option<AudioFilter>,
    /// Filtered samples, of which the first `sent` are with the output already.
    pending: Vec<f32>,
    sent: usize,
    /// How many frames of silence follow them.
    silence: usize,
    /// Decoded sound that follows the silence.
    held: Option<frame::Audio>,
    /// How many filtered frames are still too early or too late to play.
    skip: usize,
    /// Whether the next sound is the first since playback started here, which then starts to the sample.
    starting: bool,
    drained: bool,
}

impl AudioStream {
    /// Opens the decoder of `stream`, whose source starts at `start`.
    pub(super) fn open(stream: &Stream, start: f64) -> Result<Self, String> {
        let decoder = Context::from_parameters(stream.parameters())
            .and_then(|ctx| ctx.decoder().audio())
            .map_err(|err| err.to_string())?;
        Ok(Self {
            index: stream.index(),
            line: Line::default(),
            timing: Timing::new(stream.time_base(), start),
            due: 0.0,
            failure: None,
            decoder,
            filter: None,
            pending: Vec::new(),
            sent: 0,
            silence: 0,
            held: None,
            skip: 0,
            starting: true,
            drained: false,
        })
    }

    /// Forgets what was read and decoded, as before reading from another place.
    pub(super) fn reset(&mut self) {
        self.decoder.flush();
        self.line.clear();
        self.filter = None;
        self.pending.clear();
        self.sent = 0;
        self.silence = 0;
        self.held = None;
        self.skip = 0;
        self.starting = true;
        self.drained = false;
    }

    /// Decodes the first sound, and returns its time, or `None` until more is read.
    pub(super) fn first(&mut self, eof: bool) -> Option<f64> {
        let decoded = self.next(eof)?;
        let time = self.time_of(&decoded).or(self.line.first());
        self.held = Some(decoded);
        Some(time.unwrap_or(0.0))
    }

    /// Starts at the time `at`: sound before it is dropped, and silence fills the time until the first sound after it.
    pub(super) fn start(&mut self, at: f64) {
        self.due = at;
        self.starting = true;
        if self.held.is_none() {
            self.line.skip_to_key(at - PREROLL_S);
        }
    }

    /// Whether any sound was read since the last [`AudioStream::reset`] that has yet to play.
    pub(super) fn has_sound(&self) -> bool {
        self.held.is_some() || !self.line.is_empty()
    }

    /// Whether the output has all sound of the source, whose end was read.
    pub(super) fn is_over(&self) -> bool {
        self.drained
            && self.filter.is_none()
            && self.pending.is_empty()
            && self.silence == 0
            && self.held.is_none()
    }

    /// Gives `output` the sound that it lacks, and returns whether more must be read for it. `holes` fills holes with silence, which keeps a picture in time.
    pub(super) fn feed(
        &mut self,
        output: &mut AudioOut,
        speed: f64,
        eof: bool,
        holes: bool,
    ) -> bool {
        while self.send(output) {
            if let Some(decoded) = self.next(eof) {
                self.place(decoded, output.sample_rate(), speed, holes);
            } else if !(eof && self.flush_filter()) {
                return true;
            }
        }
        false
    }

    /// Queues `frames` of silence, as no sound is to come for now. Sound whose time passes meanwhile is dropped.
    pub(super) fn pad(&mut self, output: &mut AudioOut, frames: usize) {
        // What the filter still holds comes before the silence.
        if self.flush_filter() && !self.send(output) {
            return;
        }
        output.push_silence(frames.min(output.missing_frames()));
        self.due = output.queued_to();
    }

    /// Goes on at another speed after what is filtered already, which plays at the old one.
    pub(super) fn change_speed(&mut self, output: &mut AudioOut, old: f64, new: f64) {
        self.flush_filter();
        let rescale = |frames: usize| (frames as f64 * old / new).round() as usize;
        self.skip = rescale(self.skip);
        self.silence = rescale(self.silence);
        output.change_speed((self.pending.len() - self.sent) / 2, new);
    }

    /// Goes on with the next decoded sound after the output, which had the rate `from`, dropped its queue for another rate.
    pub(super) fn change_rate(&mut self, output: &mut AudioOut, from: u32, speed: f64) {
        self.filter = None;
        self.pending.clear();
        self.sent = 0;
        let from = f64::from(from);
        let rescale =
            |frames: usize| (frames as f64 / from * f64::from(output.sample_rate())) as usize;
        let hole = self.silence as f64 / from * speed;
        self.skip = rescale(self.skip);
        self.silence = rescale(self.silence);
        output.restart(self.due - hole, speed);
    }

    /// Sends what is filtered on, and returns whether the output lacks more.
    fn send(&mut self, output: &mut AudioOut) -> bool {
        self.sent += output.push(self.pending.get(self.sent..).unwrap_or_default());
        if self.sent < self.pending.len() {
            return false;
        }
        self.pending.clear();
        self.sent = 0;
        self.silence -= output.push_silence(self.silence.min(output.missing_frames()));
        self.silence == 0 && output.missing_frames() > 0
    }

    fn next(&mut self, eof: bool) -> Option<frame::Audio> {
        if let Some(held) = self.held.take() {
            return Some(held);
        }
        let mut decoded = frame::Audio::empty();
        while self.decoder.receive_frame(&mut decoded).is_err() {
            let sent = match self.line.pop() {
                Some(packet) => self.decoder.send_packet(&packet),
                None if eof && !self.drained => {
                    self.drained = true;
                    self.decoder.send_eof()
                }
                None => return None,
            };
            // A damaged packet is passed over, and a decoder that refuses the end has nothing left to give.
            sent.ok();
        }
        Some(decoded)
    }

    fn time_of(&self, decoded: &frame::Audio) -> Option<f64> {
        decoded.timestamp().map(|t| self.timing.at(t))
    }

    /// Filters `decoded` for its place, or holds it until silence has filled the hole before it.
    fn place(&mut self, decoded: frame::Audio, rate: u32, speed: f64, holes: bool) {
        let frames = |seconds: f64| (seconds * f64::from(rate) / speed).round() as usize;
        if let Some(time) = self.time_of(&decoded) {
            let late = self.due - time;
            let tolerance = if self.starting { 0.0 } else { TOLERANCE_S };
            if late.abs() > tolerance {
                self.due = time;
                if holes && (-HOLE_S..0.0).contains(&late) {
                    self.flush_filter();
                    self.silence = frames(-late);
                    self.held = Some(decoded);
                    self.starting = false;
                    return;
                }
                if late > 0.0 && (self.starting || holes && late < HOLE_S) {
                    self.skip += frames(late);
                }
            }
        }
        self.starting = false;
        let length = decoded.samples() as f64 / f64::from(decoded.rate().max(1));
        self.due += length;
        let from = self.pending.len();
        if let Err(reason) = self.run_filter(&decoded, rate, speed) {
            self.failure = Some(reason);
            self.silence += frames(length);
        }
        self.drop_early(from);
    }

    fn run_filter(&mut self, decoded: &frame::Audio, rate: u32, speed: f64) -> Result<(), String> {
        let (from, format) = (decoded.rate(), decoded.format());
        let (layout, channels) = (decoded.channel_layout(), decoded.channels());
        let fits = self.filter.as_ref().is_some_and(|f| {
            f.out_rate() == rate && f.matches(from, format, layout, channels, speed)
        });
        if !fits {
            self.flush_filter();
            self.filter = Some(AudioFilter::new(
                from, format, layout, channels, rate, speed,
            )?);
        }
        self.filter
            .as_mut()
            .map_or(Ok(()), |f| f.process(decoded, &mut self.pending))
    }

    /// Takes what the filter still holds, after which it takes nothing more. Returns whether there was one.
    fn flush_filter(&mut self) -> bool {
        let Some(mut filter) = self.filter.take() else {
            return false;
        };
        let from = self.pending.len();
        if let Err(reason) = filter.flush(&mut self.pending) {
            self.failure = Some(reason);
        }
        self.drop_early(from);
        true
    }

    /// Drops the pending samples from `from` on that are too early or too late to play.
    fn drop_early(&mut self, from: usize) {
        let frames = (self.pending.len().saturating_sub(from) / 2).min(self.skip);
        self.pending.drain(from..from + frames * 2);
        self.skip -= frames;
    }
}

#[cfg(test)]
mod tests {
    use ffmpeg::Packet;

    use super::*;
    use crate::engine::test_media::TestMedia;

    /// Opens a tone of 1 s, whose packets last 93 ms each, and gives it those that `keep` returns, with their times.
    fn tone(name: &str, keep: impl Fn(f64) -> Option<f64>) -> AudioStream {
        crate::engine::init().unwrap();
        let media = TestMedia::new(name);
        let mut input = ffmpeg::format::input(&media.tone("tone.wav", 1.0)).unwrap();
        let mut stream = AudioStream::open(&input.stream(0).unwrap(), 0.0).unwrap();
        let mut packet = Packet::empty();
        while packet.read(&mut input).is_ok() {
            let time = stream.timing.at(packet.pts().unwrap());
            if let Some(time) = keep(time) {
                let timing = stream.timing;
                let ticks = (time / timing.length(1)).round() as i64;
                packet.set_pts(Some(ticks));
                packet.set_dts(Some(ticks));
                stream.line.push(packet.clone(), timing, 0.0);
            }
        }
        stream.start(0.0);
        stream
    }

    /// Feeds `output` from `stream` and plays it until `done`, and returns the time it reached.
    fn play(
        stream: &mut AudioStream,
        output: &mut AudioOut,
        speed: f64,
        holes: bool,
        done: impl Fn(&AudioStream, &AudioOut) -> bool,
    ) -> f64 {
        for _ in 0..2000 {
            stream.feed(output, speed, true, holes);
            if done(stream, output) {
                return output.clock();
            }
            output.pump_silent(480);
        }
        panic!("the sound does not get there");
    }

    fn over(stream: &AudioStream, output: &AudioOut) -> bool {
        stream.is_over() && output.queued_frames() == 0
    }

    #[track_caller]
    fn assert_near(time: f64, wanted: f64) {
        assert!((time - wanted).abs() < 0.03, "{time} is not near {wanted}");
    }

    #[test]
    fn silence_fills_a_hole_where_a_picture_goes_on() {
        let gap = |t: f64| (!(0.25..0.75).contains(&t)).then_some(t);
        let mut output = AudioOut::deviceless();
        let mut stream = tone("sound-hole", gap);
        assert_near(play(&mut stream, &mut output, 1.0, true, over), 1.0);
        let mut output = AudioOut::deviceless();
        let mut stream = tone("sound-no-hole", gap);
        // Without a picture, what is left of it plays on at once.
        assert_near(play(&mut stream, &mut output, 1.0, false, over), 0.44);
    }

    #[test]
    fn sound_that_comes_too_late_is_dropped() {
        // The second half starts 0.2 s early, over the end of the first.
        let overlap = |t: f64| Some(if t < 0.5 { t } else { t - 0.2 });
        let mut output = AudioOut::deviceless();
        let mut stream = tone("sound-late", overlap);
        assert_near(play(&mut stream, &mut output, 1.0, true, over), 0.8);
        // Timestamps that stray by a little are left alone.
        let shake = |t: f64| Some(if t < 0.5 { t } else { t + 0.05 });
        let mut output = AudioOut::deviceless();
        let mut stream = tone("sound-shaken", shake);
        assert_near(play(&mut stream, &mut output, 1.0, true, over), 1.0);
    }

    #[test]
    fn playback_starts_to_the_sample_wherever_it_starts() {
        let mut output = AudioOut::deviceless();
        output.restart(0.61, 1.0);
        let mut stream = tone("sound-start", Some);
        stream.start(0.61);
        stream.feed(&mut output, 1.0, true, true);
        assert_near(output.clock(), 0.61);
        assert_eq!(output.missing_frames(), 0);
        assert_near(play(&mut stream, &mut output, 1.0, true, over), 1.0);
    }

    #[test]
    fn a_change_of_speed_or_rate_goes_on_without_a_gap() {
        let mut output = AudioOut::deviceless();
        let mut stream = tone("sound-changes", Some);
        let until = |time| move |_: &AudioStream, out: &AudioOut| out.clock() >= time;
        play(&mut stream, &mut output, 1.0, true, until(0.2));
        stream.change_speed(&mut output, 1.0, 2.0);
        let clock = play(&mut stream, &mut output, 2.0, true, until(0.6));
        assert_near(clock, 0.6);
        // The queue is lost with the device, but the next sound keeps its time.
        let old = output.change_rate(96_000);
        stream.change_rate(&mut output, old, 2.0);
        assert!((clock..clock + 0.6).contains(&output.clock()));
        assert_near(play(&mut stream, &mut output, 2.0, true, over), 1.0);
    }

    #[test]
    fn silence_takes_the_place_of_sound_that_does_not_come() {
        let mut output = AudioOut::deviceless();
        let mut stream = tone("sound-pad", |t| (t < 0.1).then_some(t));
        assert!(stream.feed(&mut output, 1.0, false, true), "it wants more");
        let read = stream.line.read_to();
        stream.pad(&mut output, 2400);
        assert_near(output.queued_to(), read + 0.05);
        assert_eq!(stream.due, output.queued_to());
        // No more than the output lacks.
        stream.pad(&mut output, 1_000_000);
        assert_eq!(output.missing_frames(), 0);
    }
}
