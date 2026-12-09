//! The types of file that FFplayx opens, by extension, from `packaging/media-types.tsv`: media, which the desktop app opens all of and the web app those that the browser plays, playlists, and subtitles.

use std::sync::LazyLock;

#[cfg(feature = "desktop")]
pub mod register;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Video,
    Playlist,
    Subtitle,
}

/// Whether the web app opens a type: always, never, or as the browser says of its first MIME type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Web {
    Yes,
    No,
    Check,
}

#[derive(Debug)]
struct MediaType {
    extension: &'static str,
    kind: Kind,
    /// Only the browser asks the table what it plays; the desktop app opens every type.
    #[cfg_attr(not(feature = "web"), allow(dead_code))]
    web: Web,
    #[cfg_attr(not(feature = "web"), allow(dead_code))]
    mime: &'static str,
}

static TYPES: LazyLock<Vec<MediaType>> =
    LazyLock::new(|| parse(include_str!("../../packaging/media-types.tsv")));

/// Reads the lines of the table that are not comments, each `extension<TAB>kind<TAB>web<TAB>MIME types`; a line of another shape is a mistake of the table, which it leaves out and the tests find.
fn parse(text: &'static str) -> Vec<MediaType> {
    lines(text).filter_map(parse_line).collect()
}

fn lines(text: &'static str) -> impl Iterator<Item = &'static str> {
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

fn parse_line(line: &'static str) -> Option<MediaType> {
    let mut fields = line.split('\t');
    let (extension, kind, web, mimes) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    let kind = match kind {
        "audio" => Kind::Audio,
        "video" => Kind::Video,
        "playlist" => Kind::Playlist,
        "subtitle" => Kind::Subtitle,
        _ => return None,
    };
    let web = match web {
        "yes" => Web::Yes,
        "no" => Web::No,
        "check" => Web::Check,
        _ => return None,
    };
    let mime = mimes.split(',').next()?;
    (fields.next().is_none() && mime.contains('/')).then_some(MediaType {
        extension,
        kind,
        web,
        mime,
    })
}

fn find(name: &str) -> Option<(usize, &'static MediaType)> {
    let extension = crate::playlist::extension(name)?;
    TYPES
        .iter()
        .enumerate()
        .find(|(_, t)| t.extension.eq_ignore_ascii_case(extension))
}

/// The kind of a file by its extension, though this app may not open it.
pub fn kind(name: &str) -> Option<Kind> {
    find(name).map(|(_, t)| t.kind)
}

/// The kind of a file that this app opens: on the web, media only of the types that the browser plays.
pub fn opens(name: &str) -> Option<Kind> {
    find(name)
        .filter(|&(index, _)| opened(index))
        .map(|(_, t)| t.kind)
}

/// The extension of every type, which `ffplayx --register` offers the desktop app for on Windows.
#[cfg(feature = "desktop")]
pub fn extensions() -> impl Iterator<Item = &'static str> {
    TYPES.iter().map(|t| t.extension)
}

/// Whether a file is media of a type that this app opens.
pub fn is_media(name: &str) -> bool {
    matches!(opens(name), Some(Kind::Audio | Kind::Video))
}

/// Whether a file is media of a type that the desktop app opens and this browser does not play.
#[cfg(feature = "web")]
pub fn is_media_elsewhere(name: &str) -> bool {
    matches!(kind(name), Some(Kind::Audio | Kind::Video)) && !is_media(name)
}

/// What the file input of a picker accepts of the given kinds: their extensions that this app opens, after `audio/*,video/*` for media, which lets the system offer media files whose extension the table lacks.
pub fn accept(kinds: &[Kind]) -> String {
    let media = kinds.iter().any(|k| matches!(k, Kind::Audio | Kind::Video));
    let wildcards = media.then_some("audio/*,video/*".to_string());
    let extensions = TYPES
        .iter()
        .enumerate()
        .filter(|(index, t)| kinds.contains(&t.kind) && opened(*index))
        .map(|(_, t)| format!(".{}", t.extension));
    wildcards
        .into_iter()
        .chain(extensions)
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(feature = "desktop")]
fn opened(_index: usize) -> bool {
    true
}

#[cfg(feature = "web")]
fn opened(index: usize) -> bool {
    /// What the browser plays, once for each type that it is asked of: a media element answers "probably" or "maybe" for a MIME type that it may play, and "" for one it cannot.
    static PLAYED: LazyLock<Vec<bool>> = LazyLock::new(|| {
        use wasm_bindgen::JsCast;
        // Outside WebAssembly, as in the tests, there is no browser to ask.
        let media = cfg!(target_arch = "wasm32")
            .then(web_sys::window)
            .flatten()
            .and_then(|w| w.document())
            .and_then(|d| d.create_element("video").ok())
            .and_then(|e| e.dyn_into::<web_sys::HtmlMediaElement>().ok());
        TYPES
            .iter()
            .map(|t| match t.web {
                Web::Yes => true,
                Web::No => false,
                Web::Check => media
                    .as_ref()
                    .is_some_and(|m| !m.can_play_type(t.mime).is_empty()),
            })
            .collect()
    });
    PLAYED.get(index).copied().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_another_shape_is_left_out() {
        assert!(parse_line("mp3\taudio\tyes\taudio/mpeg").is_some());
        for line in [
            "mp3\taudio\tyes",
            "mp3\tsound\tyes\taudio/mpeg",
            "mp3\taudio\tmaybe\taudio/mpeg",
            "mp3\taudio\tyes\tmpeg",
            "mp3\taudio\tyes\taudio/mpeg\textra",
        ] {
            assert!(parse_line(line).is_none(), "{line}");
        }
    }

    #[test]
    fn every_line_of_the_table_has_a_known_kind_and_a_mime_type_once() {
        let types = &*TYPES;
        let text = include_str!("../../packaging/media-types.tsv");
        for line in lines(text) {
            assert!(
                parse_line(line).is_some(),
                "media-types.tsv cannot read: {line}"
            );
        }
        assert!(types.len() > 50);
        for (i, t) in types.iter().enumerate() {
            assert!(
                !types[..i].iter().any(|u| u.extension == t.extension),
                "{} is in the table twice",
                t.extension
            );
            assert_eq!(t.extension, t.extension.to_ascii_lowercase());
        }
    }

    #[test]
    fn a_file_is_known_by_its_extension_in_any_case() {
        assert_eq!(kind("song.FLAC"), Some(Kind::Audio));
        assert_eq!(kind("dir.v2/clip.mkv"), Some(Kind::Video));
        assert_eq!(kind("C:\\Music\\list.M3U8"), Some(Kind::Playlist));
        assert_eq!(kind("clip.srt"), Some(Kind::Subtitle));
        assert_eq!(kind("cover.jpg"), None);
        assert_eq!(kind("my.music/README"), None);
        assert_eq!(kind("notes.txt"), None);
    }

    #[test]
    #[cfg(feature = "desktop")]
    fn the_desktop_app_opens_every_media_type_of_the_table() {
        for name in [
            "a.wma", "a.ape", "a.avi", "a.flv", "a.ts", "a.rmvb", "a.mp3",
        ] {
            assert!(is_media(name), "{name}");
        }
        assert!(!is_media("list.m3u"));
        assert!(!is_media("clip.vtt"));
        let all = accept(&[Kind::Audio, Kind::Video, Kind::Playlist, Kind::Subtitle]);
        assert!(all.starts_with("audio/*,video/*,.mp3,"));
        assert!(all.contains(",.avi,") && all.ends_with(",.pls,.srt,.vtt"));
    }

    /// Outside a browser, as in these tests, no type is played that the table leaves to the browser.
    #[test]
    #[cfg(feature = "web")]
    fn the_web_app_opens_the_types_that_it_always_opens_and_those_the_browser_plays() {
        for name in ["a.mp3", "a.opus", "a.mov", "a.mkv"] {
            assert!(is_media(name), "{name}");
            assert!(!is_media_elsewhere(name), "{name}");
        }
        for name in ["a.wma", "a.avi", "a.mp2"] {
            assert!(!is_media(name), "{name}");
            assert!(is_media_elsewhere(name), "{name}");
        }
        assert!(!is_media_elsewhere("notes.txt"));
        assert_eq!(opens("list.m3u8"), Some(Kind::Playlist));
        let all = accept(&[Kind::Audio, Kind::Video, Kind::Playlist, Kind::Subtitle]);
        assert!(all.starts_with("audio/*,video/*,.mp3,"));
        assert!(!all.contains(",.avi,") && all.ends_with(",.pls,.srt,.vtt"));
    }

    #[test]
    fn a_picker_of_subtitles_accepts_their_extensions_alone() {
        assert_eq!(accept(&[Kind::Subtitle]), ".srt,.vtt");
    }
}
