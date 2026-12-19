//! External subtitle files: SRT to WebVTT conversion and matching to media files.

use crate::i18n::t;

pub fn has_subtitle_extension(name: &str) -> bool {
    crate::media_types::kind(name) == Some(crate::media_types::Kind::Subtitle)
}

pub fn to_webvtt(name: &str, text: &str) -> Result<String, String> {
    let text = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n");
    if text.trim_start().starts_with("WEBVTT") {
        return Ok(text);
    }
    if !crate::playlist::extension(name).is_some_and(|e| e.eq_ignore_ascii_case("srt")) {
        return Err(t!("not a WebVTT or SRT file: {name}", name));
    }
    let mut out = String::from("WEBVTT\n\n");
    let mut cues = 0;
    for line in text.lines() {
        if let Some((start, end)) = line.split_once("-->") {
            // SRT writes `00:00:01,500`; WebVTT needs `00:00:01.500`.
            out.push_str(&format!(
                "{} --> {}\n",
                start.trim().replace(',', "."),
                end.trim().replace(',', ".")
            ));
            cues += 1;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if cues == 0 {
        return Err(t!("no cues in {name}", name));
    }
    Ok(out)
}

pub fn stem(path: &str) -> &str {
    let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// A label may contain dots. Each prefix ending just before a dot, and the whole subtitle stem, can be the name of the media file.
pub fn media_stems(subtitle: &str) -> impl Iterator<Item = &str> {
    let name = stem(subtitle);
    std::iter::once(name).chain(
        name.match_indices('.')
            .map(move |(i, _)| name.split_at(i).0),
    )
}

/// Returns the language or label part of a subtitle that belongs to `media`, or `None` when it belongs to another file.
///
/// `movie.mkv` takes `movie.srt` (label `""`) and `movie.en.srt` (label `"en"`).
pub fn label_for(media: &str, subtitle: &str) -> Option<String> {
    let media = stem(media);
    let subtitle = stem(subtitle);
    if subtitle == media {
        return Some(String::new());
    }
    subtitle
        .strip_prefix(media)
        .and_then(|rest| rest.strip_prefix('.'))
        .map(str::to_string)
}

#[derive(Debug, PartialEq)]
struct Cue {
    start: f64,
    end: f64,
    /// Latest end among this and all preceding cues, including ones overlapping this cue.
    through: f64,
    text: String,
}

pub struct Cues {
    lines: Vec<Cue>,
    ordered: bool,
}

/// What the notice about a newly chosen track shows, without retaining the text.
pub struct Summary {
    pub count: usize,
    pub first: f64,
    pub last: f64,
}

impl Cues {
    pub fn summary(&self) -> Summary {
        Summary {
            count: self.lines.len(),
            first: if self.ordered {
                self.lines.first().map_or(0.0, |c| c.start)
            } else {
                self.lines
                    .iter()
                    .map(|c| c.start)
                    .fold(f64::INFINITY, f64::min)
            },
            last: self.lines.last().map_or(0.0, |c| c.through),
        }
    }

    #[cfg(any(feature = "desktop", test))]
    pub fn active_text(&self, time: f64) -> String {
        // Keep file order even for unsorted tracks. For ordered tracks, skip both future cues and the entire prefix whose last overlapping line has disappeared.
        let mut candidates = self.lines.as_slice();
        if self.ordered {
            let end = candidates.partition_point(|c| c.start <= time);
            let (started, _) = candidates.split_at(end);
            let first = started.partition_point(|c| c.through < time);
            candidates = started.split_at(first).1;
        }
        let mut out = String::new();
        for cue in candidates
            .iter()
            .filter(|c| c.start <= time && time <= c.end)
        {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&cue.text);
        }
        out
    }
}

pub fn parse_cues(vtt: &str) -> Cues {
    let mut cues = Cues {
        lines: Vec::new(),
        ordered: true,
    };
    let mut through = f64::NEG_INFINITY;
    let mut lines = vtt.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((raw_start, raw_end)) = line.split_once("-->") else {
            continue;
        };
        let start = parse_timestamp(raw_start.trim());
        // WebVTT cues may carry positioning settings after the end timestamp.
        let end_token = raw_end.split_whitespace().next().unwrap_or("");
        let end = parse_timestamp(end_token);
        let (Some(start), Some(end)) = (start, end) else {
            continue;
        };
        let mut text = String::new();
        while let Some(&next) = lines.peek() {
            lines.next();
            if next.trim().is_empty() {
                break;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            strip_tags(next, &mut text);
        }
        if text.trim().is_empty() {
            continue;
        }
        text.truncate(text.trim_end().len());
        let leading = text.len() - text.trim_start().len();
        text.drain(..leading);
        cues.ordered &=
            start.is_finite() && cues.lines.last().is_none_or(|prev| prev.start <= start);
        through = through.max(end);
        cues.lines.push(Cue {
            start,
            end,
            through,
            text,
        });
    }
    cues
}

fn parse_timestamp(text: &str) -> Option<f64> {
    let text = text.replace(',', ".");
    let parts: Vec<&str> = text.split(':').collect();
    match parts.as_slice() {
        [m, s] => Some(m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?),
        [h, m, s] => Some(
            h.parse::<f64>().ok()? * 3600.0
                + m.parse::<f64>().ok()? * 60.0
                + s.parse::<f64>().ok()?,
        ),
        _ => None,
    }
}

fn strip_tags(line: &str, out: &mut String) {
    let mut in_tag = false;
    for ch in line.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_srt_and_passes_webvtt_through() {
        let srt = "\u{feff}1\r\n00:00:01,500 --> 00:00:03,000\r\nHello, world\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,250\r\n第二行\r\n";
        let vtt = to_webvtt("a.srt", srt).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n1\n00:00:01.500 --> 00:00:03.000\nHello, world\n"));
        assert!(vtt.contains("00:01:00.000 --> 00:01:02.250\n第二行\n"));
        let cues = parse_cues(&vtt);
        assert_eq!(cues.summary().count, 2);
        assert_eq!(cues.active_text(2.0), "Hello, world");
        assert_eq!(cues.active_text(61.0), "第二行");
        assert_eq!(cues.active_text(10.0), "");
        assert_eq!(to_webvtt("a.vtt", "WEBVTT\n\n").unwrap(), "WEBVTT\n\n");
        assert!(to_webvtt("a.txt", "hello").is_err());
        assert!(to_webvtt("a.srt", "no cues here").is_err());
    }

    #[test]
    fn a_long_cue_survives_shorter_ones_and_seeking_in_both_directions() {
        let cues = parse_cues("00:01 --> 00:10\n A \n\n00:02 --> 00:03\nB\n\n00:03 --> 00:04\nC\n");
        assert_eq!(cues.active_text(10.0), "A");
        assert_eq!(cues.active_text(3.0), "A\nB\nC");
        assert_eq!(cues.active_text(0.0), "");
        assert_eq!(cues.active_text(10.1), "");
        assert_eq!(cues.summary().last, 10.0);
    }

    #[test]
    fn out_of_order_subtitles_keep_file_order_and_the_full_time_span() {
        let cues = parse_cues("00:03 --> 00:08\n<i>A</i>\n\n00:01 --> 00:05\nB\nC\n");
        assert_eq!(cues.active_text(4.0), "A\nB\nC");
        assert_eq!(cues.active_text(2.0), "B\nC");
        assert_eq!((cues.summary().first, cues.summary().last), (1.0, 8.0));
    }

    #[test]
    fn matches_subtitles_by_stem_with_optional_label() {
        assert_eq!(label_for("dir/movie.mkv", "movie.srt").as_deref(), Some(""));
        assert_eq!(
            label_for("movie.mkv", "sub/movie.zh-CN.vtt").as_deref(),
            Some("zh-CN")
        );
        assert_eq!(label_for("movie.mkv", "movie2.srt"), None);
        let sub = r"folder\part.1.en.commentary.srt";
        let matches: Vec<_> = media_stems(sub).collect();
        assert_eq!(
            matches,
            ["part.1.en.commentary", "part", "part.1", "part.1.en"]
        );
        assert!(has_subtitle_extension("x.SRT"));
        assert!(!has_subtitle_extension("x.ass"));
    }
}
