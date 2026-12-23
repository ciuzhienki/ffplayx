//! The packets of one stream that are read and wait for their decoder.
//!
//! Sound and picture are read from one source, but each is decoded only as it is needed: the packets of one wait here, compressed, while the other lacks some.

use std::collections::VecDeque;

use ffmpeg::{Packet, Rational};
use ffmpeg_next as ffmpeg;

/// How far past the clock a stream may be read for the sake of another, in seconds. Some files store long stretches of their streams in turn.
const AHEAD_S: f64 = 10.0;

/// How many bytes of a stream may wait.
const BYTES: usize = 64 << 20;

/// A time this far before the ones already read starts them anew, as in a recording that was cut together, rather than belonging to a picture stored out of order.
const RESET_S: f64 = 10.0;

/// Turns the timestamps of a stream into seconds from the start of the source, which a recording of a broadcast, for one, does not start at zero.
#[derive(Clone, Copy, Debug)]
pub(super) struct Timing {
    tick: f64,
    start: f64,
}

impl Timing {
    pub(super) fn new(time_base: Rational, start: f64) -> Self {
        let tick = f64::from(time_base.numerator()) / f64::from(time_base.denominator().max(1));
        Self { tick, start }
    }

    pub(super) fn at(self, timestamp: i64) -> f64 {
        self.length(timestamp) - self.start
    }

    pub(super) fn length(self, ticks: i64) -> f64 {
        ticks as f64 * self.tick
    }
}

#[derive(Default)]
pub(super) struct Line {
    packets: VecDeque<(f64, Packet)>,
    bytes: usize,
    /// The time of the first packet read since the last [`Line::clear`].
    first: Option<f64>,
    /// The time up to which the stream is read.
    read_to: f64,
}

impl Line {
    /// Takes a packet, which lasts `step` seconds unless it says how long.
    pub(super) fn push(&mut self, packet: Packet, timing: Timing, step: f64) {
        let time = packet
            .pts()
            .or(packet.dts())
            .map_or(self.read_to, |t| timing.at(t));
        let end = time
            + match packet.duration() {
                ..=0 => step,
                ticks => timing.length(ticks),
            };
        let anew = self.first.is_none() || time < self.read_to - RESET_S;
        self.first.get_or_insert(time);
        self.read_to = if anew { end } else { self.read_to.max(end) };
        self.bytes += packet.size();
        self.packets.push_back((time, packet));
    }

    pub(super) fn pop(&mut self) -> Option<Packet> {
        let (_, packet) = self.packets.pop_front()?;
        self.bytes -= packet.size();
        Some(packet)
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.packets.len()
    }

    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(super) fn first(&self) -> Option<f64> {
        self.first
    }

    pub(super) fn read_to(&self) -> f64 {
        self.read_to
    }

    /// The time of the packet that is decoded next.
    pub(super) fn next(&self) -> Option<f64> {
        self.packets.front().map(|(time, _)| *time)
    }

    /// Whether so much waits already that nothing more is read for another stream at `clock`.
    pub(super) fn is_full(&self, clock: f64) -> bool {
        self.bytes > BYTES || !self.is_empty() && self.read_to > clock + AHEAD_S
    }

    /// Drops what comes before the last key frame due by `clock`, from which a decoder can start anew. Returns how many packets that were.
    pub(super) fn skip_to_key(&mut self, clock: f64) -> usize {
        let key = self
            .packets
            .iter()
            .rposition(|(time, packet)| packet.is_key() && *time <= clock)
            .unwrap_or(0);
        for (_, packet) in self.packets.drain(..key) {
            self.bytes -= packet.size();
        }
        key
    }

    /// Drops all that waits, and returns how many packets that were.
    pub(super) fn skip_all(&mut self) -> usize {
        self.bytes = 0;
        self.packets.drain(..).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ticks of 1/1024 s, whose times are exact, in a source that starts at 100 s.
    fn timing() -> Timing {
        Timing::new(Rational(1, 1024), 100.0)
    }

    fn packet(ticks: i64, key: bool) -> Packet {
        let mut packet = Packet::new(10);
        packet.set_pts(Some(102_400 + ticks));
        packet.set_duration(256);
        if key {
            packet.set_flags(ffmpeg::packet::Flags::KEY);
        }
        packet
    }

    fn line(times: &[(i64, bool)]) -> Line {
        let mut line = Line::default();
        for &(ticks, key) in times {
            line.push(packet(ticks, key), timing(), 1.0);
        }
        line
    }

    #[test]
    fn times_count_from_the_start_of_the_source() {
        let timing = Timing::new(Rational(1, 90_000), 1.4);
        assert!((timing.at(216_000) - 1.0).abs() < 1e-9);
        assert!((timing.length(90_000) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_line_gives_its_packets_in_order_and_says_how_far_it_reaches() {
        let mut line = line(&[(2048, true), (2816, false), (2304, false), (2560, false)]);
        assert_eq!((line.len(), line.bytes()), (4, 40));
        assert_eq!((line.first(), line.read_to()), (Some(2.0), 3.0));
        assert_eq!(line.pop().and_then(|p| p.pts()), Some(104_448));
        assert_eq!((line.next(), line.bytes()), (Some(2.75), 30));
        assert!(!line.is_full(0.0) && line.is_full(-8.0));
        // A recording cut together starts its times anew.
        line.push(packet(-101_376, true), timing(), 1.0);
        assert_eq!(line.read_to(), -98.75);
        line.clear();
        assert!(line.is_empty() && line.first().is_none() && line.bytes() == 0);
        assert!(!line.is_full(-1e6));
    }

    #[test]
    fn a_packet_without_a_time_follows_the_one_before() {
        let mut line = line(&[(1024, true)]);
        line.push(Packet::new(1), timing(), 0.5);
        assert_eq!(line.packets[1].0, 1.25);
        assert_eq!(line.read_to(), 1.75);
    }

    #[test]
    fn skipping_keeps_the_last_key_frame_that_is_due() {
        let times = [
            (0, true),
            (256, false),
            (512, true),
            (768, false),
            (1024, true),
        ];
        let mut early = line(&times);
        assert_eq!(early.skip_to_key(0.3), 0, "the first key frame stays");
        assert_eq!(early.len(), 5);
        let mut late = line(&times);
        assert_eq!(late.skip_to_key(0.8), 2);
        assert_eq!((late.next(), late.len(), late.bytes()), (Some(0.5), 3, 30));
        assert_eq!(late.skip_to_key(0.8), 0);
        assert_eq!(late.skip_to_key(9.0), 2);
        assert_eq!((late.next(), late.len()), (Some(1.0), 1));
        assert_eq!(late.skip_all(), 1);
        assert_eq!((late.next(), late.bytes()), (None, 0));
        assert_eq!(late.read_to(), 1.25, "it is read as far as before");
    }
}
