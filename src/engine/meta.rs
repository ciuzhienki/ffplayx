//! Fallback metadata and embedded cover-art reading via FFmpeg for containers `lofty`
//! does not parse (such as `Matroska`, WebM, WMA, and MOV).

use std::path::Path;

use ffmpeg::codec::Id;
use ffmpeg::format::stream::Disposition;
use ffmpeg::media::Type;
use ffmpeg_next as ffmpeg;

/// Raw metadata fields extracted from an FFmpeg container.
#[derive(Clone, Debug, Default)]
pub struct ProbeMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track: Option<(u32, Option<u32>)>,
    pub disc: Option<(u32, Option<u32>)>,
    pub date: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub format: Option<String>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    pub bitrate: Option<u32>,
    pub duration: Option<f64>,
    pub cover: Option<(String, Vec<u8>)>,
}

/// Probes tags, audio properties, and attached cover art from `path` with FFmpeg.
pub fn probe(path: &Path) -> Result<ProbeMeta, String> {
    let input = ffmpeg::format::input(path).map_err(|err| err.to_string())?;
    let mut meta = ProbeMeta::default();

    let tag = |key: &str| {
        input
            .metadata()
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    meta.title = tag("title");
    meta.artist = tag("artist");
    meta.album = tag("album");
    meta.album_artist = tag("album_artist");
    meta.track = tag("track").and_then(|s| parse_pair(&s));
    meta.disc = tag("disc").and_then(|s| parse_pair(&s));
    meta.date = tag("date").or_else(|| tag("year"));
    meta.genre = tag("genre");
    meta.comment = tag("comment");

    let format_name = input
        .format()
        .name()
        .split(',')
        .next()
        .unwrap_or_default()
        .to_uppercase();
    if !format_name.is_empty() {
        meta.format = Some(format_name);
    }

    if input.duration() > 0 {
        meta.duration = Some(input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE));
    }
    if input.bit_rate() > 0 {
        meta.bitrate = Some((input.bit_rate() / 1000) as u32);
    }

    if let Some(stream) = input.streams().best(Type::Audio)
        && let Ok(ctx) = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        && let Ok(dec) = ctx.decoder().audio()
    {
        if dec.rate() > 0 {
            meta.sample_rate = Some(dec.rate());
        }
        if dec.channels() > 0 {
            meta.channels = u8::try_from(dec.channels()).ok();
        }
        let bits = dec.format().bytes() * 8;
        if bits > 0 {
            meta.bit_depth = u8::try_from(bits).ok();
        }
        if dec.bit_rate() > 0 {
            meta.bitrate = Some((dec.bit_rate() / 1000) as u32);
        }
        if let Some(codec) = dec.codec() {
            meta.format = Some(codec.name().to_uppercase());
        }
    }

    for stream in input.streams() {
        if stream.disposition().contains(Disposition::ATTACHED_PIC) {
            let mime = match stream.parameters().id() {
                Id::PNG => "image/png",
                Id::WEBP => "image/webp",
                _ => "image/jpeg",
            };
            // SAFETY: `attached_pic` is valid for the lifetime of `stream` when `ATTACHED_PIC` is set.
            let data = unsafe {
                let pkt = &(*stream.as_ptr()).attached_pic;
                if !pkt.data.is_null() && pkt.size > 0 {
                    Some(std::slice::from_raw_parts(pkt.data, pkt.size as usize).to_vec())
                } else {
                    None
                }
            };
            if let Some(bytes) = data {
                meta.cover = Some((mime.to_string(), bytes));
                break;
            }
        }
    }

    Ok(meta)
}

fn parse_pair(text: &str) -> Option<(u32, Option<u32>)> {
    if let Some((a, b)) = text.split_once('/') {
        Some((a.trim().parse().ok()?, b.trim().parse().ok()))
    } else {
        Some((text.trim().parse().ok()?, None))
    }
}
