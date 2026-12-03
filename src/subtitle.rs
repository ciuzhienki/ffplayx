//! External subtitle files: SRT to WebVTT conversion and matching to media files.

use crate::i18n::t;

/// Subtitle formats the browser can show once converted to WebVTT.
const EXTENSIONS: &[&str] = &["srt", "vtt"];

/// Returns whether `name` is a subtitle file the player can load.
pub fn has_subtitle_extension(name: &str) -> bool {
    crate::playlist::extension(name)
        .is_some_and(|ext| EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// Returns WebVTT text for a subtitle file named `name`, converting SRT when needed.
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

/// Returns the language or label part of a subtitle that belongs to `media`, or `None`
/// when it belongs to another file.
///
/// `movie.mkv` takes `movie.srt` (label `""`) and `movie.en.srt` (label `"en"`).
pub fn label_for(media: &str, subtitle: &str) -> Option<String> {
    let stem = |path: &str| {
        let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
        file.rsplit_once('.')
            .map_or(file, |(stem, _)| stem)
            .to_string()
    };
    let media = stem(media);
    let subtitle = stem(subtitle);
    if subtitle == media {
        return Some(String::new());
    }
    subtitle
        .strip_prefix(&media)
        .and_then(|rest| rest.strip_prefix('.'))
        .map(str::to_string)
}

/// A single subtitle cue with its display window in seconds.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Parses WebVTT cues (or converted SRT output from [`to_webvtt`]) into timed plain-text cues.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn parse_cues(vtt: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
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
        let mut body = Vec::new();
        while let Some(&next) = lines.peek() {
            if next.trim().is_empty() {
                lines.next();
                break;
            }
            body.push(strip_tags(lines.next().unwrap_or_default()));
        }
        let text = body.join("\n").trim().to_string();
        if !text.is_empty() {
            cues.push(Cue { start, end, text });
        }
    }
    cues
}

/// Returns the combined text of all cues active at `time` seconds.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn active_text(cues: &[Cue], time: f64) -> String {
    cues.iter()
        .filter(|c| c.start <= time && time <= c.end)
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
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

fn strip_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_tag = false;
    for ch in line.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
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
        assert_eq!(cues.len(), 2);
        assert_eq!(active_text(&cues, 2.0), "Hello, world");
        assert_eq!(active_text(&cues, 61.0), "第二行");
        assert_eq!(active_text(&cues, 10.0), "");
        assert_eq!(to_webvtt("a.vtt", "WEBVTT\n\n").unwrap(), "WEBVTT\n\n");
        assert!(to_webvtt("a.txt", "hello").is_err());
        assert!(to_webvtt("a.srt", "no cues here").is_err());
    }

    #[test]
    fn matches_subtitles_by_stem_with_optional_label() {
        assert_eq!(label_for("dir/movie.mkv", "movie.srt").as_deref(), Some(""));
        assert_eq!(
            label_for("movie.mkv", "sub/movie.zh-CN.vtt").as_deref(),
            Some("zh-CN")
        );
        assert_eq!(label_for("movie.mkv", "movie2.srt"), None);
        assert!(has_subtitle_extension("x.SRT"));
        assert!(!has_subtitle_extension("x.ass"));
    }
}
