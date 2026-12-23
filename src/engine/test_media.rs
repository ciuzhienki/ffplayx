//! Small media files for tests, which the `ffmpeg` program makes in a temporary folder that goes away with them; `mise run setup:fedora` installs it.
//!
//! The codecs are those that the smoke test needs too, which `ffmpeg-free` of Fedora has. The library and the program both use this file, and each a part of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// A temporary folder of media files, removed when dropped.
pub struct TestMedia {
    dir: PathBuf,
}

impl TestMedia {
    /// The `luma` of the first frame of [`TestMedia::gray_ramp`].
    pub const GRAY: u8 = 16;

    /// Makes an empty folder named after `name` and this process, as each test runs in a process of its own.
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ffplayx-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    pub fn path(&self, file: &str) -> PathBuf {
        self.dir.join(file)
    }

    /// Writes `text` to `file`.
    pub fn write(&self, file: &str, text: &str) -> PathBuf {
        let path = self.path(file);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Makes a stereo tone of `seconds` as a WAV file.
    pub fn tone(&self, file: &str, seconds: f64) -> PathBuf {
        let path = self.path(file);
        let source = format!("sine=f=1000:d={seconds}");
        ffmpeg(&["-f", "lavfi", "-i", &source, "-ac", "2", path_str(&path)]);
        path
    }

    /// Makes a FLAC tone of 1 s with tags and a PNG cover.
    #[rustfmt::skip]
    pub fn tagged_flac(&self, file: &str) -> PathBuf {
        let cover = self.path("cover.png");
        ffmpeg(&["-f", "lavfi", "-i", "color=c=orange:s=16x16:d=1", "-frames:v", "1", path_str(&cover)]);
        let path = self.path(file);
        ffmpeg(&[
            "-f", "lavfi", "-i", "sine=f=700:d=1", "-i", path_str(&cover), "-map", "0", "-map", "1",
            "-c:a", "flac", "-c:v", "png", "-disposition:v", "attached_pic",
            "-metadata", "title=Song", "-metadata", "artist=Band", "-metadata", "album=Album",
            "-metadata", "track=3/12", path_str(&path),
        ]);
        path
    }

    /// Makes a `Matroska` clip of 2 s: a 64x48 picture at 10 frames a second, two audio tracks in English and German, subtitles that show `Hello` from 0.5 s to 1.5 s, and chapters at 0 s and 1 s.
    #[rustfmt::skip]
    pub fn clip(&self, file: &str) -> PathBuf {
        let subtitles = self.write("clip.srt", "1\n00:00:00,500 --> 00:00:01,500\n<i>Hello</i>\n");
        let chapters = self.write(
            "chapters.txt",
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=One\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Two\n",
        );
        let path = self.path(file);
        ffmpeg(&[
            "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10:d=2",
            "-f", "lavfi", "-i", "sine=f=500:d=2", "-f", "lavfi", "-i", "sine=f=900:d=2",
            "-i", path_str(&subtitles), "-i", path_str(&chapters),
            "-map", "0", "-map", "1", "-map", "2", "-map", "3", "-map_chapters", "4",
            "-c:v", "libvpx", "-b:v", "100k", "-c:a", "libopus", "-c:s", "copy",
            "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=ger",
            "-metadata:s:s:0", "language=eng", path_str(&path),
        ]);
        path
    }

    /// Makes a `Matroska` video of 6 s at 10 frames a second with a key frame each 2 s, at 0 s, 2 s, and 4 s, and a tone unless `silent`.
    #[rustfmt::skip]
    pub fn keyed_video(&self, file: &str, silent: bool) -> PathBuf {
        let path = self.path(file);
        let mut args = vec!["-f", "lavfi", "-i", "testsrc=size=64x48:rate=10:d=6"];
        if !silent {
            args.extend(["-f", "lavfi", "-i", "sine=f=500:d=6", "-c:a", "libopus"]);
        }
        args.extend(["-c:v", "libvpx", "-b:v", "100k", "-g", "20", "-keyint_min", "20", path_str(&path)]);
        ffmpeg(&args);
        path
    }

    /// Makes a `Matroska` video of 3 s at 10 frames a second whose tone ends after 1 s.
    #[rustfmt::skip]
    pub fn short_sound(&self, file: &str) -> PathBuf {
        let path = self.path(file);
        ffmpeg(&[
            "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10:d=3", "-f", "lavfi", "-i", "sine=f=500:d=1",
            "-c:v", "libvpx", "-b:v", "100k", "-c:a", "libopus", path_str(&path),
        ]);
        path
    }

    /// Makes an MP4 video of 3 s at 60 frames a second, whose picture and tone take turns of 0.9 s in the file, as some cameras write them.
    #[rustfmt::skip]
    pub fn coarsely_interleaved(&self, file: &str) -> PathBuf {
        let path = self.path(file);
        ffmpeg(&[
            "-f", "lavfi", "-i", "testsrc=size=64x48:rate=60:d=3", "-f", "lavfi", "-i", "sine=f=500:d=3",
            "-c:v", "libvpx-vp9", "-b:v", "100k", "-c:a", "libopus", "-chunk_duration", "900000", path_str(&path),
        ]);
        path
    }

    /// Makes a `Matroska` video of 4 s at 10 frames a second whose tone falls silent from 1 s to 3 s, without packets.
    #[rustfmt::skip]
    pub fn sound_with_a_gap(&self, file: &str) -> PathBuf {
        let path = self.path(file);
        ffmpeg(&[
            "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10:d=4", "-f", "lavfi", "-i", "sine=f=500:d=4",
            "-af", "aselect='not(between(t,1,3))'", "-c:v", "libvpx", "-b:v", "100k", "-c:a", "libopus", path_str(&path),
        ]);
        path
    }

    /// Makes an MP4 video of 1 s, 64x48 pixels that are seen twice as wide as high, whose upper left quarter is white. As a phone does for one taken upright, it notes a turn by `degrees` counterclockwise.
    #[rustfmt::skip]
    pub fn turned_video(&self, file: &str, degrees: i32) -> PathBuf {
        let (flat, path) = (self.path("flat.mp4"), self.path(file));
        ffmpeg(&[
            "-f", "lavfi", "-i", "color=c=black:s=64x48:r=10:d=1,drawbox=w=32:h=24:color=white:t=fill,setsar=2",
            "-c:v", "libvpx-vp9", "-b:v", "200k", path_str(&flat),
        ]);
        ffmpeg(&["-display_rotation", &degrees.to_string(), "-i", path_str(&flat), "-c", "copy", path_str(&path)]);
        path
    }

    /// Makes a `Matroska` video of `seconds` at 25 frames a second whose only key frame is the first, with a tone. Each frame is a flat gray, 1 brighter than the one before, which [`TestMedia::GRAY`] starts.
    pub fn gray_ramp(&self, file: &str, seconds: u32) -> PathBuf {
        self.gray_ramp_from(file, seconds, 0)
    }

    /// Makes a video as [`TestMedia::gray_ramp`] does, whose timestamps start at `start` seconds, as those of a recorded broadcast do.
    #[rustfmt::skip]
    pub fn gray_ramp_from(&self, file: &str, seconds: u32, start: u32) -> PathBuf {
        let path = self.path(file);
        let gray = format!("color=c=black:s=64x48:r=25:d={seconds},format=yuv420p,geq=lum={}+N:cb=128:cr=128", Self::GRAY);
        let tone = format!("sine=f=500:d={seconds}");
        ffmpeg(&[
            "-f", "lavfi", "-i", &gray, "-f", "lavfi", "-i", &tone,
            "-c:v", "libvpx", "-b:v", "1M", "-qmax", "20", "-g", "9999", "-c:a", "libopus",
            "-output_ts_offset", &start.to_string(), path_str(&path),
        ]);
        path
    }
}

impl Drop for TestMedia {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.dir) {
            eprintln!("W ffplayx: remove {}: {err}", self.dir.display());
        }
    }
}

fn path_str(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Runs `ffmpeg` with `args`, quietly, and over any file it writes.
pub fn ffmpeg(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-hide_banner", "-loglevel", "error"])
        .args(args)
        .status()
        .unwrap_or_else(|err| panic!("run ffmpeg (hint: mise run setup:fedora): {err}"));
    assert!(status.success(), "ffmpeg {args:?} failed: {status}");
}
