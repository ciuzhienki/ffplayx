//! What a media file says about itself: its tags and how its audio is stored, read with `lofty` from the parts of the file that the reader asks for.

use std::io::{self, Read, Seek, SeekFrom};

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::prelude::{Accessor, ItemKey};
use lofty::probe::Probe;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    /// The track number and the track count.
    pub track: Option<(u32, Option<u32>)>,
    /// The disc number and the disc count.
    pub disc: Option<(u32, Option<u32>)>,
    pub date: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub format: Option<String>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    /// The audio bit rate in kbit/s.
    pub bitrate: Option<u32>,
    /// The length in seconds.
    pub duration: Option<f64>,
    /// The front cover, or else the first picture. Only what shows it keeps it: the entries of a playlist would hold as many pictures of megabytes as they are, and tell in `has_cover` that the file has one to read again.
    pub cover: Option<Cover>,
    pub has_cover: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cover {
    pub mime: String,
    pub data: Vec<u8>,
}

impl Meta {
    /// Takes the tags and the properties that `lofty` read.
    pub fn of(file: &TaggedFile) -> Self {
        let properties = file.properties();
        let duration = properties.duration().as_secs_f64();
        let mut meta = Meta {
            format: Some(format!("{:?}", file.file_type()).to_uppercase()),
            sample_rate: properties.sample_rate(),
            bit_depth: properties.bit_depth(),
            channels: properties.channels(),
            bitrate: properties.audio_bitrate().or(properties.overall_bitrate()),
            duration: (duration > 0.0).then_some(duration),
            ..Meta::default()
        };
        if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
            let text = |value: Option<std::borrow::Cow<'_, str>>| {
                value
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            };
            meta.title = text(tag.title());
            meta.artist = text(tag.artist());
            meta.album = text(tag.album());
            meta.album_artist = tag
                .get_string(ItemKey::AlbumArtist)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
            meta.track = tag.track().map(|n| (n, tag.track_total()));
            meta.disc = tag.disk().map(|n| (n, tag.disk_total()));
            meta.date = tag.date().map(|d| d.to_string());
            meta.genre = text(tag.genre());
            meta.comment = text(tag.comment());
            let pictures = tag.pictures();
            let cover = pictures
                .iter()
                .find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront)
                .or_else(|| pictures.first());
            meta.cover = cover.map(|p| Cover {
                mime: p
                    .mime_type()
                    .map_or("image/jpeg", |m| m.as_str())
                    .to_string(),
                data: p.data().to_vec(),
            });
        }
        meta
    }

    pub fn display_name(&self) -> Option<String> {
        let title = self.title.as_deref()?;
        Some(match self.artist.as_deref() {
            Some(artist) => format!("{artist} – {title}"),
            None => title.to_string(),
        })
    }
}

#[cfg_attr(not(feature = "web"), allow(dead_code))]
#[derive(Debug)]
pub enum Failure {
    NeedsBytes(u64),
    Unsupported,
    Broken(String),
}

#[cfg_attr(not(feature = "web"), allow(dead_code))]
pub fn parse(reader: &mut Sparse) -> Result<Meta, Failure> {
    reader.missing = None;
    reader.pos = 0;
    let result = Probe::new(&mut *reader)
        .options(ParseOptions::new().read_cover_art(true))
        .guess_file_type()
        .map_err(|err| err.to_string())
        .and_then(|probe| {
            if probe.file_type().is_none() {
                return Ok(None);
            }
            probe.read().map(Some).map_err(|err| err.to_string())
        });
    let file = match (result, reader.missing) {
        (_, Some(offset)) => return Err(Failure::NeedsBytes(offset)),
        (Ok(Some(file)), None) => file,
        (Ok(None), None) => return Err(Failure::Unsupported),
        (Err(err), None) => return Err(Failure::Broken(err)),
    };
    Ok(Meta::of(&file))
}

/// A file of a known size of which only some parts are loaded. Reading a part that is not loaded fails and records where, so the caller can load it and parse again.
#[cfg_attr(not(feature = "web"), allow(dead_code))]
pub struct Sparse {
    size: u64,
    /// Loaded parts by start offset; they may overlap.
    parts: Vec<(u64, Vec<u8>)>,
    pos: u64,
    missing: Option<u64>,
}

#[cfg_attr(not(feature = "web"), allow(dead_code))]
impl Sparse {
    pub fn new(size: u64) -> Self {
        Self {
            size,
            parts: Vec::new(),
            pos: 0,
            missing: None,
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn insert(&mut self, offset: u64, bytes: Vec<u8>) {
        self.parts.push((offset, bytes));
    }

    /// Returns how many bytes are loaded, counting overlaps twice.
    pub fn loaded(&self) -> usize {
        self.parts.iter().map(|(_, bytes)| bytes.len()).sum()
    }
}

impl Read for Sparse {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let pos = self.pos;
        let part = self
            .parts
            .iter()
            .find(|(start, bytes)| *start <= pos && pos < start + bytes.len() as u64);
        let Some((start, bytes)) = part else {
            self.missing = Some(pos);
            return Err(io::Error::other(format!("bytes at {pos} are not loaded")));
        };
        let from = (pos - start) as usize;
        let count = buf.len().min(bytes.len().saturating_sub(from));
        let (Some(to), Some(from)) = (buf.get_mut(..count), bytes.get(from..from + count)) else {
            return Err(io::Error::other(format!("bytes at {pos} are out of range")));
        };
        to.copy_from_slice(from);
        self.pos += count as u64;
        Ok(count)
    }
}

impl Seek for Sparse {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.size.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
        };
        let target = target.ok_or_else(|| io::Error::other("seek before the start"))?;
        self.pos = target;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file with a LIST/INFO chunk naming the title and artist.
    fn tagged_wav() -> Vec<u8> {
        let info_item = |id: &[u8; 4], text: &str| {
            let mut data = text.as_bytes().to_vec();
            data.push(0);
            if data.len() % 2 == 1 {
                data.push(0);
            }
            let mut chunk = id.to_vec();
            chunk.extend((data.len() as u32).to_le_bytes());
            chunk.extend(data);
            chunk
        };
        let mut list = b"INFO".to_vec();
        list.extend(info_item(b"INAM", "Song"));
        list.extend(info_item(b"IART", "Band"));
        let samples = vec![0u8; 44100 * 4];
        let mut body = b"WAVE".to_vec();
        body.extend(b"fmt ");
        body.extend(16u32.to_le_bytes());
        // PCM, 2 channels, 44.1 kHz, byte rate, block align, 16 bits.
        body.extend(1u16.to_le_bytes());
        body.extend(2u16.to_le_bytes());
        body.extend(44100u32.to_le_bytes());
        body.extend((44100u32 * 4).to_le_bytes());
        body.extend(4u16.to_le_bytes());
        body.extend(16u16.to_le_bytes());
        body.extend(b"data");
        body.extend((samples.len() as u32).to_le_bytes());
        body.extend(samples);
        body.extend(b"LIST");
        body.extend((list.len() as u32).to_le_bytes());
        body.extend(list);
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        file
    }

    /// Parses `file`, loading 1 KiB around each offset the reader asks for, and returns the result and how many rounds it took.
    fn parse_on_demand(file: &[u8], head: usize) -> (Result<Meta, Failure>, usize) {
        let mut sparse = Sparse::new(file.len() as u64);
        sparse.insert(0, file[..head].to_vec());
        for round in 1..=10 {
            match parse(&mut sparse) {
                Err(Failure::NeedsBytes(offset)) => {
                    let start = offset as usize;
                    let end = (start + 1024).min(file.len());
                    sparse.insert(offset, file[start..end].to_vec());
                }
                result => return (result, round),
            }
        }
        panic!("no result after 10 rounds");
    }

    #[test]
    fn tags_are_read_on_demand_and_unknown_formats_fail() {
        let file = tagged_wav();
        let (meta, rounds) = parse_on_demand(&file, 64);
        let meta = meta.expect("tags");
        assert!(rounds > 1, "the tags sit after the samples");
        assert_eq!(meta.display_name().as_deref(), Some("Band – Song"));
        assert_eq!(meta.format.as_deref(), Some("WAV"));
        assert_eq!(
            (meta.sample_rate, meta.channels, meta.bit_depth),
            (Some(44100), Some(2), Some(16))
        );
        assert!((meta.duration.expect("duration") - 1.0).abs() < 0.01);

        let unknown = b"\x1a\x45\xdf\xa3 not a format lofty reads".to_vec();
        let (result, _) = parse_on_demand(&unknown, unknown.len());
        assert!(matches!(result, Err(Failure::Unsupported)), "{result:?}");
    }

    #[test]
    fn a_title_without_an_artist_stands_alone() {
        let meta = Meta {
            title: Some("Song".into()),
            ..Meta::default()
        };
        assert_eq!(meta.display_name().as_deref(), Some("Song"));
        assert_eq!(Meta::default().display_name(), None);
    }
}
