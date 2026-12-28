//! Command-line arguments for the native desktop player, which take local files, folders, playlists, and web URLs together.

use std::path::PathBuf;

use crate::address::Requested;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
usage: ffplayx [options] [file | folder | url]...

options:
  -p TARGET     playlist file or web address, replacing the queue
  -c TARGET     subtitle file or web address for the preceding target
  -t TIME       start time for the first track, as 90, 1:30, or 1m30s
  -s SPEED      playback speed, from 0.1 to 16
  -v VOLUME     volume percentage, from 0 to 100
  -r MODE       repeat mode: off, all, or one
  -V VISUALS    at most one of spectrogram, reassigned, stereo, chroma,
                envelope
                and one of bars, persistence, vectorscope, waves
                e.g. chroma,waves or none
  -S            shuffle playback order
  --            read every argument after it as a file, folder, or url
  -h, --help    show this help and exit
  --version     show version and exit
  --register    offer FFplayx in Open with and Default apps of Windows for the
                files it plays, for this user, and exit
  --unregister  undo --register, and exit";

#[derive(Clone, Default)]
pub struct Launch {
    pub local_playlist: Option<PathBuf>,
    /// Local files or folders in order, each with any `-c` subtitles attached to it.
    pub local_targets: Vec<(PathBuf, Vec<String>)>,
    pub requested: Requested,
}

pub enum Action {
    Run(Launch),
    Print(String),
    Fail(String),
    /// `--register`, or `--unregister` for false.
    Register(bool),
}

enum LastTarget {
    Local(usize),
    Url,
}

/// Parses command-line arguments (excluding `argv[0]`).
pub fn parse<I, S>(args: I) -> Action
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter().map(|s| s.as_ref().to_string());
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut local_playlist: Option<PathBuf> = None;
    let mut local_targets: Vec<(PathBuf, Vec<String>)> = Vec::new();
    let mut last: Option<LastTarget> = None;
    let mut after_double_dash = false;

    while let Some(arg) = iter.next() {
        if !after_double_dash {
            match arg.as_str() {
                "-h" | "--help" => return Action::Print(USAGE.to_string()),
                "--version" => return Action::Print(format!("ffplayx {VERSION}")),
                "--register" => return Action::Register(true),
                "--unregister" => return Action::Register(false),
                "--" => {
                    after_double_dash = true;
                    continue;
                }
                "-S" => {
                    pairs.push(("shuffle".into(), "on".into()));
                    continue;
                }
                "-p" | "-c" | "-t" | "-s" | "-v" | "-r" | "-V" => {
                    let Some(value) = iter.next() else {
                        return Action::Fail(format!(
                            "missing value for {arg} (hint: ffplayx --help)"
                        ));
                    };
                    match arg.as_str() {
                        "-p" => {
                            let path = PathBuf::from(&value);
                            if path.is_file() {
                                local_playlist = Some(path);
                            } else {
                                pairs.push(("playlist".into(), value));
                            }
                        }
                        "-c" => {
                            let target = match last {
                                Some(LastTarget::Local(idx)) => local_targets.get_mut(idx),
                                _ => None,
                            };
                            match target {
                                Some((_, subtitles)) => subtitles.push(value),
                                None => pairs.push(("subtitle".into(), value)),
                            }
                        }
                        option => pairs.push((option_key(option).into(), value)),
                    }
                    continue;
                }
                other if other.starts_with('-') => {
                    return Action::Fail(format!("unknown option {other} (hint: ffplayx --help)"));
                }
                _ => {}
            }
        }

        let path = PathBuf::from(&arg);
        if path.exists() {
            let idx = local_targets.len();
            local_targets.push((path, Vec::new()));
            last = Some(LastTarget::Local(idx));
        } else if looks_like_url(&arg) {
            pairs.push(("url".into(), arg));
            last = Some(LastTarget::Url);
        } else {
            return Action::Fail(format!("no such file, and not a web address: {arg}"));
        }
    }

    let requested = Requested::from_pairs(&pairs);
    Action::Run(Launch {
        local_playlist,
        local_targets,
        requested,
    })
}

fn option_key(option: &str) -> &'static str {
    match option {
        "-t" => "t",
        "-s" => "speed",
        "-v" => "volume",
        "-r" => "repeat",
        _ => "visuals",
    }
}

fn looks_like_url(text: &str) -> bool {
    if text.contains("://") {
        return true;
    }
    let Some((host, _)) = text.split_once('/') else {
        return false;
    };
    !host.is_empty()
        && !host.contains(char::is_whitespace)
        && (host.contains('.') || host == "localhost")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_options_urls_and_help() {
        assert!(matches!(parse(["--help"]), Action::Print(t) if t.contains("usage: ffplayx")));
        assert!(matches!(parse(["--version"]), Action::Print(t) if t.starts_with("ffplayx ")));
        assert!(matches!(parse(["--register"]), Action::Register(true)));
        assert!(matches!(parse(["--unregister"]), Action::Register(false)));
        assert!(matches!(parse(["-z"]), Action::Fail(_)));
        assert!(matches!(parse(["-t"]), Action::Fail(_)));
        assert!(matches!(parse(["--", "-S"]), Action::Fail(t) if t.contains("-S")));

        let Action::Run(launch) = parse([
            "-S",
            "-r",
            "one",
            "-t",
            "1:30",
            "-s",
            "1.5",
            "-v",
            "50",
            "-V",
            "bars",
            "https://example.com/a.mp4",
            "-c",
            "https://example.com/a.srt",
        ]) else {
            panic!("expected Run");
        };
        assert!(launch.requested.shuffle);
        assert_eq!(launch.requested.start, Some(90.0));
        assert_eq!(launch.requested.speed, Some(1.5));
        assert_eq!(launch.requested.volume, Some(0.5));
        assert_eq!(
            launch.requested.visuals,
            Some(crate::visual::Visuals::parse("bars"))
        );
        assert_eq!(
            launch.requested.media,
            [(
                "https://example.com/a.mp4".to_string(),
                vec!["https://example.com/a.srt".to_string()]
            )]
        );
    }
}
