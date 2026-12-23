//! The picture of a source: its packets on their way through the decoder, and the frames that wait for their time or show.
//!
//! While nobody sees the picture, its decoder sleeps. The packets from the last key frame that is due then wait, so that the picture catches up with the clock as soon as it is seen again.

use std::collections::VecDeque;

use ffmpeg::format::Pixel;
use ffmpeg::format::stream::Stream;
use ffmpeg::frame;
use ffmpeg::software::scaling::Flags;
use ffmpeg_next as ffmpeg;

use super::line::{Line, Timing};
use super::payload::{pack_rgba_payload, pack_yuv420p_payload};
use super::scale::VideoScaler;
use super::shape::{Colors, Shape, planar};
use super::visuals::VisualHost;

/// How many decoded frames wait for their time. A frame of 4K takes 12 MB or more.
const FRAMES: usize = 6;

/// How long before its time a frame goes to the page, in seconds, which asks for it a little later.
pub(super) const LEAD_S: f64 = 0.008;

/// How much of the source is read ahead for a picture without sound that sleeps, in seconds.
const ASLEEP_AHEAD_S: f64 = 0.5;

/// How much may wait for a sleeping decoder. Past it, as in a video with few key frames, the decoder works off what waits, so that waking takes no longer.
const ASLEEP_PACKETS: usize = 600;
const ASLEEP_BYTES: usize = 24 << 20;

/// How far behind the clock decoding may fall, in seconds, before it goes on from a later key frame.
const BEHIND_S: f64 = 0.5;

/// How much may wait for a decoder that falls behind without a later key frame: less than what stops reading, which would silence the sound.
const BEHIND_BYTES: usize = 48 << 20;

pub(super) struct VideoStream {
    pub(super) index: usize,
    pub(super) line: Line,
    pub(super) timing: Timing,
    /// The time between two frames; 1/30 s when the stream does not give its rate.
    pub(super) frame_step: f64,
    /// Whether the stream gives its frame rate, which `frame_step` then follows.
    pub(super) rate_known: bool,
    pub(super) shape: Shape,
    /// The size at which the picture is seen, unscaled.
    pub(super) seen_size: (u32, u32),
    decoder: ffmpeg::decoder::Video,
    /// Decoded frames with their times, in order.
    frames: VecDeque<(f64, frame::Video)>,
    /// The last frame that was due, kept so that it can be drawn again.
    current: Option<(f64, frame::Video)>,
    last_pts: f64,
    /// Frames before this time only lead up to the picture there: the target of an exact seek, or the time of waking.
    show_from: Option<f64>,
    /// No frame was due since the last seek or waking, so a paused picture has yet to be chosen.
    unsettled: bool,
    awake: bool,
    /// Packets were passed over, so the decoder starts anew at the next one, a key frame.
    restart: bool,
    /// The decoder was told of the end of the source.
    ending: bool,
    /// It has given all frames since.
    drained: bool,
    scaler: VideoScaler,
}

/// What [`VideoStream::decode`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decoded {
    /// A step, which may not have been the last.
    Some,
    /// Nothing, as enough waits, or none is wanted, or all is done.
    Nothing,
    /// Nothing, for want of packets.
    Starved,
}

impl VideoStream {
    /// Opens the decoder of `stream`, whose source starts at `start`; a stream without a size has no picture.
    pub(super) fn open(stream: &Stream, start: f64) -> Result<Option<Self>, String> {
        let fps = stream.avg_frame_rate();
        let rate_known = fps.numerator() > 0 && fps.denominator() > 0;
        let frame_step = if rate_known {
            f64::from(fps.denominator()) / f64::from(fps.numerator())
        } else {
            1.0 / 30.0
        };
        let mut ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .map_err(|err| err.to_string())?;
        ctx.set_threading(ffmpeg::threading::Config {
            kind: ffmpeg::threading::Type::Frame,
            count: 0,
        });
        let decoder = ctx.decoder().video().map_err(|err| err.to_string())?;
        let (width, height) = (decoder.width(), decoder.height());
        if width == 0 || height == 0 {
            return Ok(None);
        }
        let shape = Shape::of(stream);
        Ok(Some(Self {
            index: stream.index(),
            line: Line::default(),
            timing: Timing::new(stream.time_base(), start),
            frame_step,
            rate_known,
            shape,
            seen_size: shape.seen(width, height),
            decoder,
            frames: VecDeque::new(),
            current: None,
            last_pts: 0.0,
            show_from: None,
            unsettled: true,
            awake: true,
            restart: false,
            ending: false,
            drained: false,
            scaler: VideoScaler::new(Flags::FAST_BILINEAR),
        }))
    }

    /// Forgets what was read and decoded, as before reading from another place: around `at`, or exactly from there on.
    pub(super) fn reset(&mut self, at: f64, exact: bool) {
        self.decoder.flush();
        self.line.clear();
        self.frames.clear();
        self.current = None;
        self.last_pts = at;
        self.show_from = exact.then_some(at);
        self.unsettled = true;
        self.restart = false;
        self.ending = false;
        self.drained = false;
    }

    /// Wakes the decoder or lets it sleep, and passes over packets that no picture needs: while it sleeps, or once it falls behind. Returns how many frames it passed over as late.
    pub(super) fn follow(&mut self, clock: f64, awake: bool) -> usize {
        if awake && !self.awake {
            let from = self.show_from.map_or(clock, |from| from.max(clock));
            self.show_from = Some(from);
            self.unsettled = true;
        }
        self.awake = awake;
        let behind = self.line.next().is_some_and(|t| t < clock - BEHIND_S);
        if awake && !behind {
            return 0;
        }
        let mut passed = self.line.skip_to_key(clock);
        if passed == 0 && behind && self.line.bytes() > BEHIND_BYTES {
            passed = self.line.skip_all();
        }
        self.restart |= passed > 0;
        if awake { passed } else { 0 }
    }

    pub(super) fn is_awake(&self) -> bool {
        self.awake
    }

    /// Whether more of the source must be read for the picture at `clock`.
    pub(super) fn needs_packets(&self, clock: f64) -> bool {
        if self.awake {
            self.line.is_empty() && self.frames.len() < FRAMES
        } else {
            self.line.read_to() < clock + ASLEEP_AHEAD_S
        }
    }

    /// Takes a frame from the decoder, or gives it a packet, unless enough frames wait or it sleeps.
    pub(super) fn decode(&mut self, eof: bool) -> Decoded {
        let overlong = self.line.len() > ASLEEP_PACKETS || self.line.bytes() > ASLEEP_BYTES;
        if self.frames.len() >= FRAMES || !self.awake && !overlong {
            return Decoded::Nothing;
        }
        if std::mem::take(&mut self.restart) {
            self.decoder.flush();
            self.ending = false;
            self.drained = false;
        }
        let mut decoded = frame::Video::empty();
        if self.decoder.receive_frame(&mut decoded).is_ok() {
            self.keep(decoded);
            return Decoded::Some;
        }
        let sent = match self.line.pop() {
            Some(packet) => self.decoder.send_packet(&packet),
            None if !eof => return Decoded::Starved,
            None if self.ending => {
                self.drained = true;
                return Decoded::Nothing;
            }
            None => {
                self.ending = true;
                self.decoder.send_eof()
            }
        };
        // A damaged packet is passed over, and a decoder that refuses the end has nothing left to give.
        sent.ok();
        Decoded::Some
    }

    fn keep(&mut self, decoded: frame::Video) {
        let pts = decoded
            .timestamp()
            .map_or(self.last_pts + self.frame_step, |t| self.timing.at(t));
        self.last_pts = pts;
        let early = |from: f64| pts < from - self.frame_step / 2.0;
        if self.show_from.is_some_and(early) {
            // It shows in case no later one comes.
            self.current = Some((pts, decoded));
            return;
        }
        self.show_from = None;
        self.frames.push_back((pts, decoded));
    }

    /// Whether playback can start with this picture, or without waiting for it any longer.
    pub(super) fn is_ready(&self) -> bool {
        !self.awake
            || self.drained
            || !self.frames.is_empty()
            || self.current.is_some() && self.show_from.is_none()
    }

    /// Whether the picture that shows at `clock` is decoded, or none will be.
    pub(super) fn reaches(&self, clock: f64) -> bool {
        let from = clock - self.frame_step / 2.0;
        let shows =
            |frame: Option<&(f64, frame::Video)>| frame.is_some_and(|(pts, _)| *pts >= from);
        self.drained || shows(self.frames.back()) || shows(self.current.as_ref())
    }

    /// Takes the frame that shows at `clock` as the current one, and returns how many frames were due.
    pub(super) fn advance(&mut self, clock: f64) -> usize {
        self.take_until(clock + LEAD_S)
    }

    /// Chooses the picture that a paused clock shows after a seek or waking: the frame nearest to it, or the first one if none comes before.
    pub(super) fn settle(&mut self, clock: f64) {
        if std::mem::take(&mut self.unsettled) {
            self.take_until(clock + self.frame_step / 2.0);
            if self.current.is_none() {
                self.current = self.frames.pop_front();
            }
        }
    }

    fn take_until(&mut self, time: f64) -> usize {
        let mut due = 0;
        while self.frames.front().is_some_and(|(pts, _)| *pts <= time) {
            self.current = self.frames.pop_front();
            due += 1;
        }
        // No frame came at the target of the seek, past the last one, which then shows.
        if due == 0 && self.drained && self.show_from.take().is_some() && self.current.is_some() {
            due = 1;
        }
        self.unsettled &= due == 0;
        due
    }

    /// The time of the frame that shows.
    pub(super) fn shown(&self) -> Option<f64> {
        self.current.as_ref().map(|(pts, _)| *pts)
    }

    /// How many seconds of the source are left at `clock` until the next frame is due, if it is decoded.
    pub(super) fn next_in(&self, clock: f64) -> Option<f64> {
        self.frames.front().map(|(pts, _)| pts - clock)
    }

    pub(super) fn queued(&self) -> usize {
        self.frames.len()
    }

    /// Hands the current picture to the page, scaled to what it asks for.
    pub(super) fn draw(&mut self, visuals: &VisualHost) {
        let Some((_, frame)) = &self.current else {
            visuals.clear_video();
            return;
        };
        let source = (frame.width(), frame.height());
        let view = visuals.view(self.shape, source);
        let (width, height) = view.size;
        let format = if view.yuv {
            planar(frame.format())
        } else {
            Pixel::RGBA
        };
        let colors = Colors::of(frame);
        let picture = if (frame.format(), source) == (format, view.size) {
            Some(frame)
        } else {
            self.scaler.convert(frame, (format, width, height), colors)
        };
        let Some(picture) = picture else {
            visuals.clear_video();
            return;
        };
        let payload = if view.yuv {
            pack_yuv420p_payload(picture, view.size, colors, self.shape.turns)
        } else {
            pack_rgba_payload(picture, view.size, self.shape.turns)
        };
        visuals.publish_video(view, payload);
    }
}
