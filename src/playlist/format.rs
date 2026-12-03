//! Reads M3U, M3U8, and PLS playlists, writes M3U8, and matches entries to picked files.

use crate::i18n::t;

/// One playlist entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// A file path (absolute or relative) or a URL, as written in the playlist.
    pub location: String,
    pub title: Option<String>,
    /// Length in seconds, when known.
    pub duration: Option<f64>,
    /// Subtitle files that go with it whatever their names, in the line that VLC writes for
    /// them (`#EXTVLCOPT:sub-file=`).
    pub subtitles: Vec<String>,
}

/// The M3U line before an entry that names one of its subtitle files.
const SUB_FILE: &str = "#EXTVLCOPT:sub-file=";

/// Parses a playlist named `name` with content `text`.
///
/// The format comes from the extension (`.m3u`, `.m3u8`, `.pls`), or from the content when
/// the extension is unknown.
pub fn parse(name: &str, text: &str) -> Result<Vec<Item>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let ext = super::extension(name).map(str::to_ascii_lowercase);
    let items = match ext.as_deref() {
        Some("m3u" | "m3u8") => parse_m3u(text),
        Some("pls") => parse_pls(text),
        _ if text
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("[playlist]") =>
        {
            parse_pls(text)
        }
        _ if text.trim_start().starts_with("#EXTM3U") => parse_m3u(text),
        _ => return Err(t!("unknown playlist format: {name}", name)),
    };
    if items.is_empty() {
        return Err(t!("no entries in playlist {name}", name));
    }
    Ok(items)
}

fn parse_m3u(text: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut pending = Item::default();
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            // `#EXTINF:<seconds> [attributes],<title>`; attributes never contain a comma
            // before the title in practice, so the first comma ends them.
            let (head, title) = info.split_once(',').unwrap_or((info, ""));
            let seconds = head
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok());
            pending.duration = seconds.filter(|&s| s >= 0.0);
            pending.title = Some(title.trim().to_string()).filter(|t| !t.is_empty());
        } else if let Some(location) = line.strip_prefix(SUB_FILE) {
            if !location.is_empty() {
                pending.subtitles.push(location.to_string());
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            pending.location = line.to_string();
            items.push(std::mem::take(&mut pending));
        }
    }
    items
}

fn parse_pls(text: &str) -> Vec<Item> {
    let mut items: Vec<(u32, Item)> = Vec::new();
    for line in text.lines().map(str::trim) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let (field, number) = match key.find(|c: char| c.is_ascii_digit()) {
            Some(at) => key.split_at(at),
            None => continue,
        };
        let Ok(number) = number.parse::<u32>() else {
            continue;
        };
        if !items.iter().any(|(n, _)| *n == number) {
            items.push((number, Item::default()));
        }
        let Some((_, item)) = items.iter_mut().find(|(n, _)| *n == number) else {
            continue;
        };
        let value = value.trim();
        match field {
            "file" => item.location = value.to_string(),
            "title" => item.title = Some(value.to_string()).filter(|t| !t.is_empty()),
            "length" => item.duration = value.parse::<f64>().ok().filter(|&s| s >= 0.0),
            _ => {}
        }
    }
    items.sort_by_key(|(n, _)| *n);
    items
        .into_iter()
        .map(|(_, item)| item)
        .filter(|item| !item.location.is_empty())
        .collect()
}

/// Writes `items` as an extended M3U8 playlist.
pub fn write_m3u8(items: &[Item]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for item in items {
        let seconds = item.duration.map_or(-1, |s| s.round() as i64);
        let title = item.title.as_deref().unwrap_or("");
        out.push_str(&format!("#EXTINF:{seconds},{title}\n"));
        for subtitle in &item.subtitles {
            out.push_str(&format!("{SUB_FILE}{subtitle}\n"));
        }
        out.push_str(&format!("{}\n", item.location));
    }
    out
}

/// Returns whether `location` is a web URL rather than a file path.
pub fn is_url(location: &str) -> bool {
    let lower = location.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Returns whether `location` can only be a path on someone's computer: a `file://` URL, a
/// path with a drive letter, or one with backslashes. In a playlist fetched from a web
/// address, every other location is relative to that address.
pub fn is_local_path(location: &str) -> bool {
    let bytes = location.as_bytes();
    location.to_ascii_lowercase().starts_with("file:")
        || location.contains('\\')
        || (matches!(bytes, [drive, b':', ..] if drive.is_ascii_alphabetic()) && !is_url(location))
}

/// Splits a file location into path components, decoding `file://` URLs and either slash.
pub fn components(location: &str) -> Vec<String> {
    let path = match location.strip_prefix("file://") {
        Some(rest) => percent_decode(rest),
        None => location.to_string(),
    };
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
        .collect()
}

/// Scores how well a picked file's relative path matches a playlist location: the number
/// of trailing path components that agree, or zero when the file names differ.
///
/// File names compare without case, since playlists often come from Windows.
pub fn match_score(location: &[String], candidate: &[String]) -> usize {
    location
        .iter()
        .rev()
        .zip(candidate.iter().rev())
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .count()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            byte,
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_m3u_and_pls_and_rejects_other_content() {
        let m3u = "\u{feff}#EXTM3U\n#EXTINF:271,霓裳羽衣曲\n0/霓裳羽衣曲.m4a\n\n# note\nC:\\Music\\a.mp3\n#EXTINF:-1 tvg-id=\"x\",Radio\nhttps://example.com/live\n";
        let items = parse("list.m3u8", m3u).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title.as_deref(), Some("霓裳羽衣曲"));
        assert_eq!(items[0].duration, Some(271.0));
        assert_eq!(items[1].location, "C:\\Music\\a.mp3");
        assert_eq!(items[1].title, None);
        assert_eq!(items[2].duration, None);
        assert_eq!(items[2].title.as_deref(), Some("Radio"));

        let pls = "[playlist]\nFile2=b.flac\nTitle2=B\nFile1=a.mp3\nLength1=60\nNumberOfEntries=2\nVersion=2\n";
        let items = parse("x.pls", pls).unwrap();
        let locations: Vec<_> = items.iter().map(|i| i.location.as_str()).collect();
        assert_eq!(locations, ["a.mp3", "b.flac"]);
        assert_eq!(items[0].duration, Some(60.0));
        assert_eq!(items[1].title.as_deref(), Some("B"));

        assert_eq!(parse("list.txt", "#EXTM3U\na.mp3\n").unwrap().len(), 1);
        assert_eq!(parse("list", "[playlist]\nFile1=a.mp3\n").unwrap().len(), 1);
        assert!(parse("list.txt", "hello").is_err());
        assert!(parse("empty.m3u", "#EXTM3U\n").is_err());
    }

    #[test]
    fn tells_local_paths_from_relative_locations() {
        for local in [
            "C:\\Music\\a.mp3",
            "D:/a.mp3",
            "file:///home/a.mp3",
            "Music\\a.mp3",
        ] {
            assert!(is_local_path(local), "{local}");
        }
        for relative in [
            "a.mp3",
            "0/霓裳羽衣曲.m4a",
            "/music/a.mp3",
            "https://example.com/a.mp3",
        ] {
            assert!(!is_local_path(relative), "{relative}");
        }
    }

    #[test]
    fn m3u8_round_trips() {
        let items = vec![
            Item {
                location: "0/a b.m4a".into(),
                title: Some("A".into()),
                duration: Some(12.4),
                subtitles: vec!["0/a b.zh.srt".into()],
            },
            Item {
                location: "https://example.com/x.ogg".into(),
                title: None,
                duration: None,
                subtitles: Vec::new(),
            },
        ];
        let text = write_m3u8(&items);
        assert_eq!(
            text,
            "#EXTM3U\n#EXTINF:12,A\n#EXTVLCOPT:sub-file=0/a b.zh.srt\n0/a b.m4a\n#EXTINF:-1,\nhttps://example.com/x.ogg\n"
        );
        let back = parse("x.m3u8", &text).unwrap();
        assert_eq!(back[0].location, items[0].location);
        assert_eq!(back[0].subtitles, items[0].subtitles);
        assert_eq!(back[1].location, items[1].location);
        assert!(back[1].subtitles.is_empty());
    }

    #[test]
    fn components_decode_file_urls_and_windows_paths() {
        assert_eq!(
            components("file:///home/me/My%20Music/a.mp3"),
            ["home", "me", "My Music", "a.mp3"]
        );
        assert_eq!(
            components("C:\\Music\\0\\a.mp3"),
            ["C:", "Music", "0", "a.mp3"]
        );
        assert_eq!(components("./0/a.mp3"), ["0", "a.mp3"]);
        assert!(is_url("HTTPS://example.com/a.mp3"));
        assert!(!is_url("file:///a.mp3"));
    }

    #[test]
    fn match_score_counts_trailing_components() {
        let location = components("/home/me/Music/0/a.mp3");
        assert_eq!(match_score(&location, &components("Music/0/a.mp3")), 3);
        assert_eq!(match_score(&location, &components("Other/0/A.MP3")), 2);
        assert_eq!(match_score(&location, &components("Music/0/b.mp3")), 0);
    }
}
