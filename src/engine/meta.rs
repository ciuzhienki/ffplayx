//! Fallback metadata and embedded cover-art reading via FFmpeg for containers `lofty` does not parse (such as `Matroska`, WebM, WMA, and MOV).

use std::path::Path;

use ffmpeg::codec::Id;
use ffmpeg::format::stream::Disposition;
use ffmpeg::media::Type;
use ffmpeg_next as ffmpeg;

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a short silent WAV file with a `LIST INFO` chunk of `tags`.
    fn write_tagged_wav(path: &Path, tags: &[(&[u8; 4], &str)]) {
        let mut info = b"INFO".to_vec();
        for (id, text) in tags {
            let mut value = text.as_bytes().to_vec();
            value.push(0);
            if value.len() % 2 == 1 {
                value.push(0);
            }
            info.extend(*id);
            info.extend((value.len() as u32).to_le_bytes());
            info.extend(value);
        }
        let mut body = b"WAVE".to_vec();
        body.extend(b"fmt ");
        body.extend(16u32.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(8_000u32.to_le_bytes());
        body.extend(16_000u32.to_le_bytes());
        body.extend(2u16.to_le_bytes());
        body.extend(16u16.to_le_bytes());
        body.extend(b"LIST");
        body.extend((info.len() as u32).to_le_bytes());
        body.extend(info);
        body.extend(b"data");
        body.extend(1_600u32.to_le_bytes());
        body.extend([0; 1_600]);
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn reads_the_tags_and_the_audio_format() {
        let path =
            std::env::temp_dir().join(format!("ffplayx-meta-test-{}.wav", std::process::id()));
        write_tagged_wav(
            &path,
            &[
                (b"INAM", "Title"),
                (b"IART", " Artist "),
                (b"IPRD", "Album"),
                (b"ICRD", "2024"),
                (b"IGNR", "Genre"),
                (b"ICMT", ""),
                (b"ITRK", "3/12"),
            ],
        );
        let meta = probe(&path);
        std::fs::remove_file(&path).unwrap();
        let meta = meta.expect("probe tagged wav");
        assert_eq!(meta.title.as_deref(), Some("Title"));
        assert_eq!(meta.artist.as_deref(), Some("Artist"));
        assert_eq!(meta.album.as_deref(), Some("Album"));
        assert_eq!(meta.date.as_deref(), Some("2024"));
        assert_eq!(meta.genre.as_deref(), Some("Genre"));
        assert_eq!(meta.comment, None, "an empty tag is no tag");
        assert_eq!(meta.track, Some((3, Some(12))));
        assert_eq!(meta.format.as_deref(), Some("PCM_S16LE"));
        assert_eq!(
            (meta.sample_rate, meta.channels, meta.bit_depth),
            (Some(8_000), Some(1), Some(16))
        );
        assert_eq!(meta.bitrate, Some(128));
        assert!(meta.duration.is_some_and(|d| (d - 0.1).abs() < 0.01));
        assert!(meta.cover.is_none());
    }

    #[test]
    fn a_missing_file_fails() {
        assert!(probe(Path::new("/nonexistent/ffplayx.wav")).is_err());
    }

    #[test]
    fn numbers_of_a_set_parse_with_or_without_the_total() {
        assert_eq!(parse_pair("3"), Some((3, None)));
        assert_eq!(parse_pair(" 3 / 12 "), Some((3, Some(12))));
        assert_eq!(parse_pair("3/x"), Some((3, None)));
        assert_eq!(parse_pair("x/12"), None);
        assert_eq!(parse_pair(""), None);
    }
}
