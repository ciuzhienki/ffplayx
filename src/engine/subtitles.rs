//! Embedded subtitle stream discovery and text decoding for `Matroska`, MP4, and similar containers.

use ffmpeg::codec::Id;
use ffmpeg::format::context::Input;
use ffmpeg::media::Type;
use ffmpeg::subtitle::Rect;
use ffmpeg_next as ffmpeg;

use super::line::Timing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedTrack {
    pub stream_index: usize,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EmbeddedCue {
    pub(crate) stream_index: usize,
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) text: String,
}

fn is_text_subtitle(codec_id: Id) -> bool {
    matches!(
        codec_id,
        Id::ASS
            | Id::SSA
            | Id::SUBRIP
            | Id::SRT
            | Id::TEXT
            | Id::WEBVTT
            | Id::MOV_TEXT
            | Id::SAMI
            | Id::REALTEXT
            | Id::SUBVIEWER
            | Id::SUBVIEWER1
            | Id::MICRODVD
            | Id::MPL2
            | Id::VPLAYER
            | Id::PJS
            | Id::JACOSUB
    )
}

/// Returns the text subtitle streams of `input`.
pub(super) fn discover_tracks(input: &Input) -> Vec<EmbeddedTrack> {
    tracks(input, |params| {
        params.medium() == Type::Subtitle && is_text_subtitle(params.id())
    })
}

/// Returns the streams of `input` that `wanted` picks, named by their tags or else by their number among them.
pub(super) fn tracks(
    input: &Input,
    wanted: impl Fn(&ffmpeg::codec::Parameters) -> bool,
) -> Vec<EmbeddedTrack> {
    input
        .streams()
        .filter(|stream| wanted(&stream.parameters()))
        .enumerate()
        .map(|(i, stream)| EmbeddedTrack {
            stream_index: stream.index(),
            label: stream_label(&stream, i + 1),
        })
        .collect()
}

fn stream_label(stream: &ffmpeg::Stream<'_>, number: usize) -> String {
    let meta = stream.metadata();
    let title = meta.get("title").map(str::trim).filter(|s| !s.is_empty());
    let lang = meta
        .get("language")
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("und"));
    match (title, lang) {
        (Some(t), Some(l)) if !t.eq_ignore_ascii_case(l) => format!("{t} ({l})"),
        (Some(t), _) => t.to_string(),
        (None, Some(l)) => l.to_string(),
        (None, None) => format!("Track {number}"),
    }
}

pub(super) fn decode_packet(
    decoder: &mut ffmpeg::decoder::Subtitle,
    packet: &ffmpeg::Packet,
    timing: Timing,
) -> Option<EmbeddedCue> {
    let mut sub = ffmpeg::Subtitle::new();
    let got = decoder.decode(packet, &mut sub).ok()?;
    if !got {
        return None;
    }
    // The decoder does not know the time base of the stream, so it leaves the time of the subtitle open.
    let time = timing.at(packet.pts()?);
    let start = time + f64::from(sub.start()) / 1000.0;
    let end_ms = sub.end();
    let end = if end_ms > sub.start() {
        time + f64::from(end_ms) / 1000.0
    } else if packet.duration() > 0 {
        start + timing.length(packet.duration())
    } else {
        start + 4.0
    };
    let mut lines = Vec::new();
    for rect in sub.rects() {
        match rect {
            Rect::Text(text) => {
                let cleaned = clean_markup(text.get());
                if !cleaned.is_empty() {
                    lines.push(cleaned);
                }
            }
            Rect::Ass(ass) => {
                let cleaned = clean_ass(ass.get());
                if !cleaned.is_empty() {
                    lines.push(cleaned);
                }
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(EmbeddedCue {
        stream_index: packet.stream(),
        start,
        end,
        text: lines.join("\n"),
    })
}

/// Extracts plain text from an FFmpeg ASS dialogue line (`ReadOrder,Layer,...,Text`).
pub(crate) fn clean_ass(raw: &str) -> String {
    let payload = raw.strip_prefix("Dialogue:").unwrap_or(raw);
    // Decoded ASS entries put 8 commas before the text field.
    let mut text = payload;
    let mut commas = 0;
    for (idx, ch) in payload.char_indices() {
        if ch == ',' {
            commas += 1;
            if commas == 8 {
                text = payload.get(idx + 1..).unwrap_or_default();
                break;
            }
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut in_brace = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => in_brace = true,
            '}' => in_brace = false,
            _ if in_brace => {}
            '\\' => match chars.peek().copied() {
                Some('N' | 'n') => {
                    chars.next();
                    out.push('\n');
                }
                Some('h') => {
                    chars.next();
                    out.push(' ');
                }
                _ => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
    clean_markup(&out)
}

pub(crate) fn clean_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            '\r' => {}
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_ass_dialogue_fields_and_override_tags() {
        let raw = "0,0,Default,,0,0,0,,{\\an8\\i1}Hello\\N<i>world</i>!";
        assert_eq!(clean_ass(raw), "Hello\nworld!");
    }
}
