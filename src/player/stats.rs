use std::collections::HashMap;

use dioxus::prelude::*;

use super::Player;
#[cfg(feature = "desktop")]
use super::entry::SubtitleSource;
use crate::i18n::t;
use crate::visual::Visual;

pub struct StatsSection {
    pub title: &'static str,
    pub lines: Vec<String>,
}

impl Player {
    /// Returns the panel's sections, with `page` the `key=value` pairs that `pageStats` of public/stage.js sent last.
    pub fn stats(&self, page: &str) -> Vec<StatsSection> {
        let page: HashMap<&str, &str> = page
            .split_whitespace()
            .filter_map(|pair| pair.split_once('='))
            .collect();
        let number = |key: &str| page.get(key).and_then(|v| v.parse::<f64>().ok());
        let mut sections = Vec::new();
        let source = self.source_lines(&page);
        if !source.is_empty() {
            sections.push(StatsSection {
                title: t!("Source"),
                lines: source,
            });
        }
        sections.push(StatsSection {
            title: t!("Playback"),
            lines: self.status_lines(&page),
        });

        let mut visuals = self.visual_lines();
        if let Some(draws) = number("draws") {
            // Each request should draw: those that find nothing to draw are told apart, as they cost a trip to the engine for nothing.
            visuals.push(format!(
                "{} requests/s, {draws:.1} draws/s, {} empty/s",
                page.get("requests").unwrap_or(&"0"),
                page.get("empty").unwrap_or(&"0"),
            ));
            visuals.push(format!(
                "fetch {} ms (max {}), paint {} ms (max {}), {} KB/s, {}",
                page.get("fetch").unwrap_or(&"0"),
                page.get("fetchMax").unwrap_or(&"0"),
                page.get("paint").unwrap_or(&"0"),
                page.get("paintMax").unwrap_or(&"0"),
                page.get("kbs").unwrap_or(&"0"),
                page.get("mode").unwrap_or(&"idle"),
            ));
        }
        if let Some(fps) = number("fps") {
            visuals.push(format!("{fps:.1} animation frames/s"));
        }
        sections.push(StatsSection {
            title: t!("Visuals"),
            lines: visuals,
        });
        sections
    }

    #[cfg(feature = "desktop")]
    fn source_lines(&self, _page: &HashMap<&str, &str>) -> Vec<String> {
        let Some(entry) = self.playlist.read().current().cloned() else {
            return Vec::new();
        };
        let contents = self.contents.read();
        let info = &contents.info;
        if info.format.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![
            format!(
                "Input #0, {}, from '{}':",
                info.format,
                file_name(&entry.path)
            ),
            format!(
                "  Duration: {}, start: {:.6}, bitrate: {}",
                ffplay_time((self.duration)()),
                info.start,
                info.bitrate
                    .map_or_else(|| "N/A".to_string(), |b| format!("{} kb/s", b / 1000))
            ),
        ];
        if !contents.chapters.is_empty() {
            lines.push("  Chapters:".to_string());
            for (i, chapter) in contents.chapters.iter().enumerate().take(MAX_CHAPTERS) {
                lines.push(format!(
                    "    Chapter #0:{i}: start {:.6}, {}",
                    chapter.start, chapter.title
                ));
            }
            if contents.chapters.len() > MAX_CHAPTERS {
                lines.push(format!("    … {}", contents.chapters.len() - MAX_CHAPTERS));
            }
        }
        // The streams that play or show now are marked, which FFplay does not do.
        let audio = (self.audio_stream)();
        let subtitle = (self.caption)().and_then(|i| match self.subtitles.read().get(i)?.source {
            SubtitleSource::Embedded(index) => Some(index),
            SubtitleSource::External(_) => None,
        });
        for (index, stream) in info.streams.iter().enumerate() {
            let used = Some(index) == audio || Some(index) == subtitle;
            lines.push(format!("{} Stream {stream}", if used { "▸" } else { " " }));
        }
        lines
    }

    /// Lists what the tags and the page tell of the source: browsers do not name codecs.
    #[cfg(feature = "web")]
    fn source_lines(&self, page: &HashMap<&str, &str>) -> Vec<String> {
        let Some(entry) = self.playlist.read().current().cloned() else {
            return Vec::new();
        };
        let meta = entry.meta();
        let name = file_name(&entry.path);
        // Without tags, the extension is the best guess of the container.
        let format = meta
            .and_then(|m| m.format.clone())
            .or_else(|| {
                name.rsplit_once('.')
                    .map(|(_, extension)| extension.to_ascii_uppercase())
            })
            .unwrap_or_else(|| "?".to_string());
        let mut lines = vec![format!("Input: {format}, from '{name}':")];
        lines.push(format!(
            "  Duration: {}, bitrate: {}",
            ffplay_time((self.duration)()),
            meta.and_then(|m| m.bitrate)
                .map_or_else(|| "N/A".to_string(), |b| format!("{b} kb/s"))
        ));
        if let Some(size) = page.get("size") {
            let rate = page
                .get("frameTime")
                .and_then(|v| v.parse::<f64>().ok())
                .map_or_else(String::new, |step| {
                    format!(", ~{:.2} fps ({})", 1.0 / step, t!("measured"))
                });
            lines.push(format!("  Video: {size}{rate}"));
        }
        if let Some(meta) = meta.filter(|m| m.sample_rate.is_some() || m.channels.is_some()) {
            let mut audio = vec![];
            if let Some(rate) = meta.sample_rate {
                audio.push(format!("{rate} Hz"));
            }
            if let Some(channels) = meta.channels {
                audio.push(channel_layout(channels));
            }
            if let Some(bits) = meta.bit_depth {
                audio.push(format!("{bits} bit"));
            }
            lines.push(format!("  Audio: {}", audio.join(", ")));
        }
        lines.push(format!(
            "  {}",
            t!("(the browser decodes it and names no codecs)")
        ));
        lines
    }

    #[cfg(feature = "desktop")]
    fn status_lines(&self, _page: &HashMap<&str, &str>) -> Vec<String> {
        let Some(engine) = self.engine.read().clone() else {
            return vec![t!("not playing").to_string()];
        };
        let snap = engine.snapshot();
        let rate = engine.output_rate();
        let queued_ms = if rate > 0.0 {
            snap.audio_queued_frames as f64 / f64::from(rate) * 1000.0
        } else {
            0.0
        };
        let av = snap
            .av_diff
            .filter(|_| snap.has_picture)
            .map_or_else(String::new, |d| format!(" A-V:{d:+7.3}"));
        let mut lines = vec![format!(
            "{:7.2}{av} fd={:4} aq={queued_ms:5.0}ms vq={:3}f  {:.2}x {}",
            snap.position,
            snap.frames_dropped,
            snap.video_queue_len,
            (self.speed)(),
            state_word(&snap),
        )];
        lines.push(format!("Output: {rate:.0} Hz, stereo"));
        if let Some(warning) = snap.audio_warning {
            lines.push(warning);
        }
        lines
    }

    #[cfg(feature = "web")]
    fn status_lines(&self, page: &HashMap<&str, &str>) -> Vec<String> {
        let video = self.video.read().clone();
        let Some(video) = video else {
            return vec![t!("not playing").to_string()];
        };
        let dropped = page.get("dropped").map_or_else(String::new, |d| {
            format!(" fd={d:>4}/{}", page.get("frames").unwrap_or(&"?"))
        });
        let ahead = page
            .get("ahead")
            .map_or_else(String::new, |a| format!(" buf={a:>5}s"));
        let state = if video.ended() {
            "ended"
        } else if video.paused() {
            "paused"
        } else {
            "playing"
        };
        let rate = self
            .scope
            .read()
            .as_ref()
            .map(|s| s.stats().sample_rate)
            .unwrap_or_default();
        vec![
            format!(
                "{:7.2}{dropped}{ahead}  {:.2}x {state}",
                video.current_time(),
                (self.speed)()
            ),
            format!("Output: Web Audio, {rate:.0} Hz"),
        ]
    }

    fn visual_lines(&self) -> Vec<String> {
        #[cfg(feature = "web")]
        let stats = self.scope.read().as_ref().map(|s| s.stats());
        #[cfg(feature = "desktop")]
        let stats = self.engine.read().as_ref().map(|e| e.draw_stats());
        let Some(stats) = stats.filter(|s| !s.layers.is_empty()) else {
            return vec![t!("none").to_string()];
        };
        let mut lines: Vec<String> = stats
            .layers
            .iter()
            .map(|layer| {
                let window_ms = if stats.sample_rate > 0.0 {
                    layer.window as f64 / f64::from(stats.sample_rate) * 1000.0
                } else {
                    0.0
                };
                format!(
                    "{}: {}x{}, window {} samples ({window_ms:.1} ms)",
                    layer.key, layer.width, layer.height, layer.window
                )
            })
            .collect();
        let trace_only = stats.layers.iter().all(|layer| {
            matches!(
                Visual::from_key(&layer.key),
                Some(Visual::Waves | Visual::Vectorscope)
            )
        });
        let uses_file_rate = stats.layers.iter().find(|layer| {
            matches!(
                Visual::from_key(&layer.key),
                Some(Visual::Spectrogram | Visual::Persistence | Visual::Bars)
            )
        });
        let audio = format!("{:.0} Hz audio", stats.sample_rate);
        let analysis = if let Some(layer) = uses_file_rate {
            let reference = (self.reference_rate)().map_or_else(
                || t!("the output's rate").to_string(),
                |r| format!("{r:.0} Hz"),
            );
            if stats
                .layers
                .iter()
                .any(|l| l.key == Visual::Reassigned.key())
            {
                format!("{audio}, {} drawn for {reference}", layer.key)
            } else {
                format!("spectrum of {audio} drawn for {reference}")
            }
        } else {
            audio
        };
        lines.push(format!("{analysis}, last draw {:.2} ms", stats.draw_ms));
        let (period, frames) = stats.column;
        let ms = period * 1000.0;
        let unit = if trace_only { "trace" } else { "column" };
        lines.push(match frames {
            Some(1) => format!("a {unit} each frame of the display, {ms:.1} ms"),
            Some(n) => format!("a {unit} every {n} frames of the display, {ms:.1} ms"),
            None => format!("a {unit} every {ms:.1} ms, until the frame of the display is known"),
        });
        lines
    }
}

#[cfg(feature = "desktop")]
const MAX_CHAPTERS: usize = 8;

fn file_name(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Formats seconds as FFplay does, such as `00:03:25.07`, or `N/A`.
fn ffplay_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "N/A".to_string();
    }
    let hundredths = (seconds * 100.0).round() as u64;
    let (total, cs) = (hundredths / 100, hundredths % 100);
    format!(
        "{:02}:{:02}:{:02}.{cs:02}",
        total / 3600,
        total / 60 % 60,
        total % 60
    )
}

#[cfg(feature = "web")]
fn channel_layout(channels: u8) -> String {
    match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        6 => "5.1".to_string(),
        8 => "7.1".to_string(),
        n => format!("{n} channels"),
    }
}

#[cfg(feature = "desktop")]
fn state_word(snap: &ffplayx::engine::Snapshot) -> &'static str {
    if !snap.ready {
        "idle"
    } else if snap.ended {
        "ended"
    } else if snap.paused {
        "paused"
    } else {
        "playing"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_ffplay_writes_them() {
        assert_eq!(ffplay_time(205.07), "00:03:25.07");
        assert_eq!(ffplay_time(3725.5), "01:02:05.50");
        assert_eq!(ffplay_time(f64::NAN), "N/A");
    }

    #[test]
    fn file_names_come_from_paths_and_addresses() {
        assert_eq!(file_name("/music/a b.flac"), "a b.flac");
        assert_eq!(file_name("https://example.org/x/song.mp3"), "song.mp3");
        assert_eq!(file_name(r"C:\media\clip.mkv"), "clip.mkv");
    }
}
