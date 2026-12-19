//! Opening a media source: its streams, their decoders, and the per-source playback state.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use ffmpeg::format::stream::Disposition;
use ffmpeg::media::Type;
use ffmpeg::software::scaling::Flags;
use ffmpeg::{Rational, frame};
use ffmpeg_next as ffmpeg;

use super::problems::{Failure, Wanted, Warning, open_input};
use super::scale::VideoScaler;
use super::subtitles::{self, EmbeddedCue, EmbeddedTrack};
use super::tempo::AudioFilter;

pub(super) struct OpenedMedia {
    pub(super) seq: u64,
    pub(super) source: String,
    /// The text subtitle streams, which [`super::sub_ahead`] reads ahead.
    pub(super) subtitle_tracks: Vec<EmbeddedTrack>,
    /// How many decoded frames of the picture were passed over, late, since the source opened.
    pub(super) frames_dropped: u64,
    /// The time of the frame shown last less the clock, in seconds, as FFplay shows `A-V`.
    pub(super) av_diff: Option<f64>,
    pub(super) input: ffmpeg::format::context::Input,
    pub(super) audio: Option<AudioStream>,
    pub(super) video: Option<VideoStream>,
    pub(super) subtitles: HashMap<usize, SubStream>,
    pub(super) duration: f64,
    pub(super) eof: bool,
    pub(super) pending_audio: Vec<f32>,
    pub(super) pending_offset: usize,
    pub(super) video_queue: VecDeque<(f64, frame::Video)>,
    pub(super) cues: Vec<EmbeddedCue>,
    pub(super) clock_anchored: bool,
    /// Where an exact seek goes, so what is decoded before it is dropped; `None` after a fast seek, which plays from its key frame.
    pub(super) seek_target: Option<f64>,
    /// How many frames of decoded sound are still before the target of an exact seek.
    pub(super) skip_audio_frames: usize,
    /// Wall clock anchor for video-only files without an audio stream.
    pub(super) video_clock_base: f64,
    pub(super) video_clock_since: Instant,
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

pub(super) struct AudioStream {
    pub(super) index: usize,
    pub(super) time_base: Rational,
    pub(super) decoder: ffmpeg::decoder::Audio,
    pub(super) filter: Option<AudioFilter>,
}

pub(super) struct VideoStream {
    pub(super) index: usize,
    pub(super) time_base: Rational,
    /// The time between two frames; 1/30 s when the stream does not give its rate.
    pub(super) frame_step: f64,
    /// Whether the stream gives its frame rate, which `frame_step` then follows.
    pub(super) rate_known: bool,
    pub(super) last_pts: f64,
    pub(super) decoder: ffmpeg::decoder::Video,
    pub(super) scaler: VideoScaler,
    pub(super) native_size: (u32, u32),
}

pub(super) struct SubStream {
    pub(super) time_base: Rational,
    pub(super) decoder: ffmpeg::decoder::Subtitle,
}

pub(super) fn open_audio(
    input: &ffmpeg::format::context::Input,
    index: usize,
) -> Result<AudioStream, String> {
    let stream = input
        .stream(index)
        .ok_or_else(|| format!("no stream {index}"))?;
    let ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .map_err(|err| err.to_string())?;
    let decoder = ctx.decoder().audio().map_err(|err| err.to_string())?;
    Ok(AudioStream {
        index,
        time_base: stream.time_base(),
        decoder,
        filter: None,
    })
}

fn source_info(input: &ffmpeg::format::context::Input) -> SourceInfo {
    // SAFETY: reads a field of the format context that `input` owns.
    let start = unsafe { (*input.as_ptr()).start_time };
    SourceInfo {
        format: input.format().name().to_string(),
        bitrate: u64::try_from(input.bit_rate()).ok().filter(|&b| b > 0),
        start: if start == ffmpeg::ffi::AV_NOPTS_VALUE {
            0.0
        } else {
            start as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE)
        },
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
        ffmpeg::ffi::avcodec_string(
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

fn chapters(input: &ffmpeg::format::context::Input) -> Vec<Chapter> {
    input
        .chapters()
        .filter_map(|chapter| {
            let start = chapter.start() as f64 * tb_sec(chapter.time_base());
            let title = chapter
                .metadata()
                .get("title")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .unwrap_or_default();
            start.is_finite().then_some(Chapter {
                start: start.max(0.0),
                title,
            })
        })
        .collect()
}

pub(super) fn open_media(
    seq: u64,
    source: &str,
    wanted: &Wanted,
) -> Result<(OpenedMedia, Contents, Vec<Warning>), Failure> {
    let input = open_input(source, wanted, seq)?;
    let mut warnings = Vec::new();
    let duration = if input.duration() > 0 {
        input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE)
    } else {
        f64::NAN
    };

    let audio = match input.streams().best(Type::Audio) {
        Some(stream) => match open_audio(&input, stream.index()) {
            Ok(audio) => Some(audio),
            Err(reason) => {
                warnings.push(Warning::NoSound(reason));
                None
            }
        },
        None => None,
    };
    let audio_tracks: Vec<EmbeddedTrack> = input
        .streams()
        .filter(|s| s.parameters().medium() == Type::Audio)
        .enumerate()
        .map(|(i, stream)| EmbeddedTrack {
            stream_index: stream.index(),
            label: subtitles::stream_label(&stream, i + 1),
        })
        .collect();

    // Skip attached cover art streams (such as MJPEG covers in MP3/FLAC files).
    let video = input
        .streams()
        .find(|s| {
            s.parameters().medium() == Type::Video
                && !s.disposition().contains(Disposition::ATTACHED_PIC)
        })
        .and_then(|stream| match open_video(&stream) {
            Ok(video) => video,
            Err(reason) => {
                warnings.push(Warning::NoPicture(reason));
                None
            }
        });

    if audio.is_none() && video.is_none() {
        let reasons: Vec<String> = warnings
            .iter()
            .filter_map(|w| match w {
                Warning::NoSound(r) | Warning::NoPicture(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
        return Err(Failure::Other(if reasons.is_empty() {
            "no audio or video stream".to_string()
        } else {
            format!("cannot decode it: {}", reasons.join("; "))
        }));
    }

    let tracks = subtitles::discover_tracks(&input);
    let mut contents = Contents {
        subtitles: tracks.clone(),
        audio: audio_tracks,
        chapters: chapters(&input),
        info: source_info(&input),
    };
    let mut sub_decoders = HashMap::new();
    for track in &tracks {
        let Some(stream) = input.stream(track.stream_index) else {
            continue;
        };
        let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .and_then(|ctx| ctx.decoder().subtitle());
        match decoder {
            Ok(decoder) => {
                sub_decoders.insert(
                    track.stream_index,
                    SubStream {
                        time_base: stream.time_base(),
                        decoder,
                    },
                );
            }
            Err(err) => {
                warnings.push(Warning::NoSubtitles(track.stream_index, err.to_string()));
            }
        }
    }
    let tracks: Vec<EmbeddedTrack> = tracks
        .into_iter()
        .filter(|t| sub_decoders.contains_key(&t.stream_index))
        .collect();
    contents.subtitles.clone_from(&tracks);

    Ok((
        OpenedMedia {
            seq,
            source: source.to_string(),
            subtitle_tracks: tracks.clone(),
            frames_dropped: 0,
            av_diff: None,
            input,
            audio,
            video,
            subtitles: sub_decoders,
            duration,
            eof: false,
            pending_audio: Vec::new(),
            pending_offset: 0,
            video_queue: VecDeque::new(),
            cues: Vec::new(),
            clock_anchored: false,
            seek_target: None,
            skip_audio_frames: 0,
            video_clock_base: 0.0,
            video_clock_since: Instant::now(),
            sound_failed: false,
        },
        contents,
        warnings,
    ))
}

impl OpenedMedia {
    /// Takes the frames that the decoders hold back at the end of the source; the error says why the sound cannot be made.
    pub(super) fn drain_decoders(&mut self) -> Result<(), String> {
        let mut sound = Ok(());
        if let Some(a) = &mut self.audio {
            // A decoder that refuses the end has nothing left to give.
            if a.decoder.send_eof().is_ok() {
                let mut decoded = frame::Audio::empty();
                while a.decoder.receive_frame(&mut decoded).is_ok() {
                    let from = self.pending_audio.len();
                    if let Some(filter) = &mut a.filter
                        && let Err(reason) = filter.process(&decoded, &mut self.pending_audio)
                    {
                        sound = Err(reason);
                    }
                    skip_early_audio(&mut self.pending_audio, from, &mut self.skip_audio_frames);
                }
            }
            let from = self.pending_audio.len();
            if let Some(filter) = &mut a.filter
                && let Err(reason) = filter.flush(&mut self.pending_audio)
            {
                sound = Err(reason);
            }
            skip_early_audio(&mut self.pending_audio, from, &mut self.skip_audio_frames);
        }
        if let Some(v) = &mut self.video
            && v.decoder.send_eof().is_ok()
        {
            self.receive_video();
        }
        sound
    }

    /// Queue pictures from a packet or the final decoder flush, applying the same seek and clock rules.
    pub(super) fn receive_video(&mut self) {
        let Some(v) = &mut self.video else { return };
        let mut decoded = frame::Video::empty();
        while v.decoder.receive_frame(&mut decoded).is_ok() {
            let pts = decoded
                .timestamp()
                .map(|t| t as f64 * tb_sec(v.time_base))
                .unwrap_or(v.last_pts + v.frame_step);
            v.last_pts = pts;
            if self
                .seek_target
                .is_some_and(|target| before_target(pts, target, v.frame_step))
            {
                continue;
            }
            // Decoding up to the target of an exact seek must not make the first picture late.
            if self.audio.is_none() && !self.clock_anchored {
                self.video_clock_base = self.seek_target.unwrap_or(pts).max(0.0);
                self.video_clock_since = Instant::now();
                self.clock_anchored = true;
            }
            self.video_queue
                .push_back((pts, std::mem::replace(&mut decoded, frame::Video::empty())));
        }
    }
}

/// Whether a picture at `pts` comes before the one that shows at `target`, where an exact seek goes; one within half a frame of it is the one.
pub(super) fn before_target(pts: f64, target: f64, frame_step: f64) -> bool {
    pts < target - frame_step / 2.0
}

/// Drops the stereo frames of `pending` from `from` on that come before the target of an exact seek, of which `skip` are left.
pub(super) fn skip_early_audio(pending: &mut Vec<f32>, from: usize, skip: &mut usize) {
    let frames = (pending.len().saturating_sub(from) / 2).min(*skip);
    pending.drain(from..from + frames * 2);
    *skip -= frames;
}

/// Opens the decoder of the video `stream`; a stream without a size is none.
fn open_video(stream: &ffmpeg::format::stream::Stream) -> Result<Option<VideoStream>, String> {
    let index = stream.index();
    let time_base = stream.time_base();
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
    let native_size = (decoder.width(), decoder.height());
    Ok(
        (native_size.0 > 0 && native_size.1 > 0).then_some(VideoStream {
            index,
            time_base,
            frame_step,
            rate_known,
            last_pts: 0.0,
            decoder,
            scaler: VideoScaler::new(Flags::FAST_BILINEAR),
            native_size,
        }),
    )
}

pub(super) fn tb_sec(tb: Rational) -> f64 {
    f64::from(tb.numerator()) / f64::from(tb.denominator().max(1))
}
