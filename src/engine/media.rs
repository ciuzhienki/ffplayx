//! Opening a media source: its streams, their decoders, and the per-source playback state.

use std::collections::HashMap;

use ffmpeg::ffi;
use ffmpeg::format::context::Input;
use ffmpeg::format::stream::Disposition;
use ffmpeg::media::Type;
use ffmpeg::{Discard, Packet};
use ffmpeg_next as ffmpeg;

use super::line::Timing;
use super::problems::{Failure, Wanted, Warning, open_input};
use super::shape::picture_stream;
use super::sound::AudioStream;
use super::sub_ahead::same_cue;
use super::subtitles::{self, EmbeddedCue, EmbeddedTrack};
use super::video::VideoStream;

/// The unit in which FFmpeg counts the time of a whole source.
const TIME_BASE: f64 = ffi::AV_TIME_BASE as f64;

pub(super) struct OpenedMedia {
    pub(super) seq: u64,
    pub(super) source: String,
    /// The text subtitle streams, which [`super::sub_ahead`] reads ahead.
    pub(super) subtitle_tracks: Vec<EmbeddedTrack>,
    /// How many frames of the picture were passed over, late, since the source opened.
    pub(super) frames_dropped: u64,
    /// The time of the frame shown last less the clock, in seconds, as FFplay shows `A-V`.
    pub(super) av_diff: Option<f64>,
    pub(super) input: Input,
    /// The timestamp that all times of the source count from, in seconds.
    pub(super) start: f64,
    pub(super) audio: Option<AudioStream>,
    pub(super) video: Option<VideoStream>,
    pub(super) subtitles: HashMap<usize, SubStream>,
    pub(super) duration: f64,
    pub(super) eof: bool,
    pub(super) cues: Vec<EmbeddedCue>,
    /// Whether the clock runs, as it does once the first sound and picture since opening or seeking are there.
    pub(super) started: bool,
    /// Where an exact seek goes, until playback starts there; `None` after a fast seek, which plays from its key frame.
    pub(super) seek_target: Option<f64>,
    /// Whether the player heard that the sound cannot be made, which it hears once.
    pub(super) sound_failed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contents {
    pub subtitles: Vec<EmbeddedTrack>,
    pub audio: Vec<EmbeddedTrack>,
    pub chapters: Vec<Chapter>,
    pub info: SourceInfo,
}

/// The container of a source and a line for each of its streams, in the words of FFplay.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceInfo {
    /// The container's names, such as `matroska,webm`.
    pub format: String,
    /// The bit rate of the whole source, in bits a second.
    pub bitrate: Option<u64>,
    /// The time of the first frame, in seconds.
    pub start: f64,
    /// For each stream, its number, language, and what FFmpeg says of its codec, as FFplay prints them after `Stream`.
    pub streams: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub title: String,
}

pub(super) struct SubStream {
    pub(super) timing: Timing,
    pub(super) decoder: ffmpeg::decoder::Subtitle,
}

impl SubStream {
    /// Opens the decoder of the subtitle `stream`, whose source starts at `start`.
    pub(super) fn open(stream: &ffmpeg::Stream<'_>, start: f64) -> Result<Self, ffmpeg::Error> {
        let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())?
            .decoder()
            .subtitle()?;
        let timing = Timing::new(stream.time_base(), start);
        Ok(Self { timing, decoder })
    }

    pub(super) fn cue(&mut self, packet: &Packet) -> Option<EmbeddedCue> {
        subtitles::decode_packet(&mut self.decoder, packet, self.timing)
    }
}

/// Returns the timestamp at which `input` starts, in seconds, if it gives one.
fn raw_start(input: &Input) -> Option<f64> {
    // SAFETY: reads a field of the format context that `input` owns.
    let start = unsafe { (*input.as_ptr()).start_time };
    (start != ffi::AV_NOPTS_VALUE).then_some(start as f64 / TIME_BASE)
}

/// Returns the timestamp that the times of `input` count from. One before zero is the lead-in of a codec, which does not play.
pub(super) fn start_of(input: &Input) -> f64 {
    raw_start(input).unwrap_or(0.0).max(0.0)
}

/// Has `input` read the `wanted` streams only. It then skips the others in the file, and a web stream in several qualities fetches just the one that plays.
pub(super) fn read_only(input: &mut Input, wanted: impl Fn(usize) -> bool) {
    for index in 0..input.nb_streams() as usize {
        let discard = if wanted(index) {
            Discard::Default
        } else {
            Discard::All
        };
        if let Some(mut stream) = input.stream_mut(index) {
            // SAFETY: the stream belongs to `input`, which outlives this write.
            unsafe { (*stream.as_mut_ptr()).discard = discard.into() };
        }
    }
}

/// Returns `time` in a source that starts at `start` as FFmpeg counts it.
fn timestamp(start: f64, time: f64) -> i64 {
    ((time + start) * TIME_BASE) as i64
}

/// Moves `input`, which starts at `start`, to the key frame at or before `time`, or else after it.
pub(super) fn seek_input(input: &mut Input, start: f64, time: f64) -> Result<(), ffmpeg::Error> {
    let ts = timestamp(start, time);
    input.seek(ts, ..ts).or_else(|_| input.seek(ts, ts..))
}

fn source_info(input: &Input) -> SourceInfo {
    SourceInfo {
        format: input.format().name().to_string(),
        bitrate: u64::try_from(input.bit_rate()).ok().filter(|&b| b > 0),
        start: raw_start(input).unwrap_or(0.0),
        streams: input.streams().map(|s| stream_line(&s)).collect(),
    }
}

fn stream_line(stream: &ffmpeg::Stream<'_>) -> String {
    let language = stream
        .metadata()
        .get("language")
        .filter(|l| !l.is_empty() && *l != "und")
        .map(|l| format!("({l})"))
        .unwrap_or_default();
    let mut line = format!("#0:{}{language}: {}", stream.index(), codec_text(stream));
    let rate = stream.avg_frame_rate();
    if stream.parameters().medium() == Type::Video && rate.numerator() > 0 && rate.denominator() > 0
    {
        let fps = f64::from(rate.numerator()) / f64::from(rate.denominator());
        let fps = format!("{fps:.3}");
        line += &format!(", {} fps", fps.trim_end_matches('0').trim_end_matches('.'));
    }
    let disposition = stream.disposition();
    for (flag, name) in [
        (Disposition::DEFAULT, "default"),
        (Disposition::FORCED, "forced"),
        (Disposition::ATTACHED_PIC, "attached pic"),
    ] {
        if disposition.contains(flag) {
            line += &format!(" ({name})");
        }
    }
    line
}

/// Returns what FFmpeg says of the codec of `stream`, such as `Video: h264 (High), yuv420p(progressive), 1920x1080 [SAR 1:1 DAR 16:9]`.
fn codec_text(stream: &ffmpeg::Stream<'_>) -> String {
    let Ok(mut context) = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
    else {
        return format!("{:?}", stream.parameters().medium());
    };
    let mut text = [0 as std::ffi::c_char; 512];
    // SAFETY: `avcodec_string` writes a terminated string of at most `text.len()` bytes, and reads the codec context, which lives until the end of this function.
    unsafe {
        ffi::avcodec_string(
            text.as_mut_ptr(),
            text.len() as std::ffi::c_int,
            context.as_mut_ptr(),
            0,
        );
        std::ffi::CStr::from_ptr(text.as_ptr())
    }
    .to_string_lossy()
    .into_owned()
}

fn chapters(input: &Input, start: f64) -> Vec<Chapter> {
    input
        .chapters()
        .map(|chapter| {
            let title = chapter
                .metadata()
                .get("title")
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            let timing = Timing::new(chapter.time_base(), start);
            Chapter {
                start: timing.at(chapter.start()).max(0.0),
                title,
            }
        })
        .collect()
}

/// Returns the audio stream to play: as FFplay chooses it, one that belongs to the stream `with`, such as those of one channel of a broadcast.
fn best_audio(input: &Input, with: Option<usize>) -> Option<ffmpeg::Stream<'_>> {
    let with = with.and_then(|index| i32::try_from(index).ok());
    // SAFETY: it reads the streams of the context, which `input` owns.
    let index = unsafe {
        ffi::av_find_best_stream(
            input.as_ptr().cast_mut(),
            Type::Audio.into(),
            -1,
            with.unwrap_or(-1),
            std::ptr::null_mut(),
            0,
        )
    };
    usize::try_from(index)
        .ok()
        .and_then(|index| input.stream(index))
}

pub(super) fn open_media(
    seq: u64,
    source: &str,
    wanted: &Wanted,
) -> Result<(OpenedMedia, Contents, Vec<Warning>), Failure> {
    let input = open_input(source, wanted, seq)?;
    let start = start_of(&input);
    let mut warnings = Vec::new();

    let video = picture_stream(&input).and_then(|stream| {
        VideoStream::open(&stream, start).unwrap_or_else(|reason| {
            warnings.push(Warning::NoPicture(reason));
            None
        })
    });
    let audio = best_audio(&input, video.as_ref().map(|v| v.index)).and_then(|stream| {
        AudioStream::open(&stream, start)
            .map_err(|reason| warnings.push(Warning::NoSound(reason)))
            .ok()
    });
    if audio.is_none() && video.is_none() {
        let reasons: Vec<&str> = warnings
            .iter()
            .filter_map(|w| match w {
                Warning::NoSound(r) | Warning::NoPicture(r) => Some(r.as_str()),
                _ => None,
            })
            .collect();
        return Err(Failure::Other(if reasons.is_empty() {
            "no audio or video stream".to_string()
        } else {
            format!("cannot decode it: {}", reasons.join("; "))
        }));
    }

    let mut subtitles = HashMap::new();
    let mut subtitle_tracks = subtitles::discover_tracks(&input);
    subtitle_tracks.retain(|track| {
        let index = track.stream_index;
        match input.stream(index).map(|s| SubStream::open(&s, start)) {
            Some(Ok(stream)) => subtitles.insert(index, stream).is_none(),
            Some(Err(err)) => {
                warnings.push(Warning::NoSubtitles(index, err.to_string()));
                false
            }
            None => false,
        }
    });

    let contents = Contents {
        subtitles: subtitle_tracks.clone(),
        audio: subtitles::tracks(&input, |params| params.medium() == Type::Audio),
        chapters: chapters(&input, start),
        info: source_info(&input),
    };
    let duration = if input.duration() > 0 {
        input.duration() as f64 / TIME_BASE
    } else {
        f64::NAN
    };
    let mut media = OpenedMedia {
        seq,
        source: source.to_string(),
        subtitle_tracks,
        frames_dropped: 0,
        av_diff: None,
        input,
        start,
        audio,
        video,
        subtitles,
        duration,
        eof: false,
        cues: Vec::new(),
        started: false,
        seek_target: None,
        sound_failed: false,
    };
    media.read_own_streams();
    Ok((media, contents, warnings))
}

impl OpenedMedia {
    /// Has the input read only the streams that play.
    fn read_own_streams(&mut self) {
        let audio = self.audio.as_ref().map(|a| a.index);
        let video = self.video.as_ref().map(|v| v.index);
        read_only(&mut self.input, |index| {
            [audio, video].contains(&Some(index)) || self.subtitles.contains_key(&index)
        });
    }

    /// Plays the audio stream `index` from now on, whose sound before `at` is dropped.
    pub(super) fn use_audio(&mut self, index: usize, at: f64) -> Result<(), String> {
        let stream = self
            .input
            .stream(index)
            .ok_or_else(|| format!("no stream {index}"))?;
        let mut audio = AudioStream::open(&stream, self.start)?;
        audio.start(at);
        self.audio = Some(audio);
        self.read_own_streams();
        Ok(())
    }

    /// Gives `packet` to its stream, or takes the subtitle it holds.
    pub(super) fn take(&mut self, packet: Packet) {
        let index = packet.stream();
        if let Some(audio) = self.audio.as_mut().filter(|a| a.index == index) {
            audio.line.push(packet, audio.timing, 0.0);
        } else if let Some(video) = self.video.as_mut().filter(|v| v.index == index) {
            video.line.push(packet, video.timing, video.frame_step);
        } else if let Some(cue) = self.subtitles.get_mut(&index).and_then(|s| s.cue(&packet))
            && !self.cues.iter().any(|c| same_cue(c, &cue))
        {
            self.cues.push(cue);
        }
    }

    /// Whether more may be read at `clock`: neither has the source ended, nor does too much of a stream wait already.
    pub(super) fn can_read(&self, clock: f64) -> bool {
        !self.eof
            && self.audio.as_ref().is_none_or(|a| !a.line.is_full(clock))
            && self.video.as_ref().is_none_or(|v| !v.line.is_full(clock))
    }

    /// The time up to which the picture lasts, as far as the source is read.
    pub(super) fn picture_end(&self) -> f64 {
        let read_to = self.video.as_ref().map_or(0.0, |v| v.line.read_to());
        // Unlike `clamp`, `min` passes over an unknown duration.
        read_to.min(self.duration)
    }

    /// Moves to `target`, and forgets what was read before; if that fails, nothing changes. A `fast` seek goes to a key frame near the target, on its side of `now`, the time of playback: after `now` going forward, and before it going back, as FFplay bounds its seeks. Without one, it is exact.
    pub(super) fn seek(&mut self, target: f64, now: f64, fast: bool) -> Result<(), ffmpeg::Error> {
        let near = fast && {
            let [ts, now] = [target, now].map(|time| timestamp(self.start, time));
            let moved = if ts > now {
                self.input.seek(ts, now..)
            } else {
                self.input.seek(ts, ..now)
            };
            moved.is_ok()
        };
        if !near {
            seek_input(&mut self.input, self.start, target)?;
        }
        if let Some(audio) = &mut self.audio {
            audio.reset();
        }
        if let Some(video) = &mut self.video {
            video.reset(target, !near);
        }
        for stream in self.subtitles.values_mut() {
            stream.decoder.flush();
        }
        self.eof = false;
        self.started = false;
        self.seek_target = (!near).then_some(target);
        Ok(())
    }
}
