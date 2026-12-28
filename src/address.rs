//! What the page's address asks it to open, and the settings for that visit.

#[cfg(feature = "web")]
use js_sys::Array;
#[cfg(feature = "web")]
use web_sys::{Url, UrlSearchParams};

use crate::i18n::t;
#[cfg(feature = "web")]
use crate::player::web_address;
use crate::playlist::Repeat;
use crate::speed;
use crate::visual::{Visual, Visuals};

/// What the page's address asks for, as in `?playlist=example.com/list.m3u8&url=example.com/a.mp4&subtitle=example.com/a.srt&t=1:30`:
///
/// - `playlist`: a playlist at a web address, which replaces the playlist
/// - `url`: media at a web address, after the playlist's entries, once for each
/// - `subtitle`: a subtitle file at a web address, for the `url` before it
/// - `t`: where the first track that plays starts, as `90`, `1:30`, or `1m30s`
/// - `shuffle`: `on` or `off` (the default), for the order of what the address opens
/// - `repeat`: `off`, `all`, or `one`
/// - `visuals`: the visuals for this visit, one over time and one in place at most, as `spectrogram,bars`, `reassigned,persistence`, or `none`
/// - `speed`: the speed, as `1.5` or `1.5x`, within what the player offers (0.1x to 16x)
/// - `volume`: the volume in percent, from `0` to `100`, as `40` or `40%`
///
/// A link can only make playback quieter than it starts, never louder, and the speed is the slider's: a visitor gets nothing from a link that the controls would not give.
///
/// Settings apply to this visit only and are not remembered. Addresses are checked as the link dialog checks them when they are opened; other values are checked here, and the ones that cannot be used are in `problems`.
#[derive(Clone, Default)]
pub struct Requested {
    pub playlist: Option<String>,
    /// Media addresses in order, each with the subtitle addresses that follow it.
    pub media: Vec<(String, Vec<String>)>,
    pub start: Option<f64>,
    pub shuffle: bool,
    pub repeat: Option<Repeat>,
    pub visuals: Option<Visuals>,
    pub speed: Option<f64>,
    /// From 0 to 1.
    pub volume: Option<f64>,
    /// Values that cannot be used, as warnings to show.
    pub problems: Vec<String>,
}

impl Requested {
    #[cfg(feature = "web")]
    pub fn read() -> Self {
        let params = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|search| UrlSearchParams::new_with_str(&search).ok());
        let mut pairs = Vec::new();
        if let Some(entries) = params.and_then(|p| js_sys::try_iter(&p).ok().flatten()) {
            for entry in entries.flatten() {
                let entry = Array::from(&entry);
                if let (Some(name), Some(value)) =
                    (entry.get(0).as_string(), entry.get(1).as_string())
                {
                    pairs.push((name, value));
                }
            }
        }
        Self::from_pairs(&pairs)
    }

    /// Reads the address's parameters in order; parameters with other names are left alone.
    pub fn from_pairs(pairs: &[(String, String)]) -> Self {
        let mut requested = Self::default();
        for (name, value) in pairs {
            match name.as_str() {
                "playlist" => requested.playlist = Some(value.clone()),
                "url" => requested.media.push((value.clone(), Vec::new())),
                "subtitle" => match requested.media.last_mut() {
                    Some((_, subtitles)) => subtitles.push(value.clone()),
                    None => requested
                        .problems
                        .push(t!("subtitle without a url before it: {value}", value)),
                },
                "t" => match parse_time(value) {
                    Some(start) => requested.start = Some(start),
                    None => requested.problems.push(t!(
                        "not a start time: {value}; hint: for example, 90, 1:30, or 1m30s",
                        value
                    )),
                },
                "shuffle" => match value.as_str() {
                    "" | "on" => requested.shuffle = true,
                    "off" => requested.shuffle = false,
                    _ => requested.problems.push(not_a_choice(name, value, "on, off")),
                },
                "repeat" => match value.as_str() {
                    "off" => requested.repeat = Some(Repeat::Off),
                    "all" => requested.repeat = Some(Repeat::All),
                    "one" => requested.repeat = Some(Repeat::One),
                    _ => requested
                        .problems
                        .push(not_a_choice(name, value, "off, all, one")),
                },
                "visuals" => match parse_visuals(value) {
                    Some(visuals) => requested.visuals = Some(visuals),
                    None => requested.problems.push(t!(
                        "unknown visuals: {value}; hint: for example, spectrogram,bars, reassigned,persistence, or none",
                        value
                    )),
                },
                "speed" => match decimal(value.trim().trim_end_matches(['x', 'X'])) {
                    Some(rate) if (speed::MIN..=speed::MAX).contains(&rate) => {
                        requested.speed = Some(rate);
                    }
                    Some(rate) => {
                        let used = rate.clamp(speed::MIN, speed::MAX);
                        requested.speed = Some(used);
                        requested.problems.push(t!(
                            "speed {value} is outside {min} to {max}; playing at {used}",
                            value,
                            min = speed::label(speed::MIN),
                            max = speed::label(speed::MAX),
                            used = speed::label(used)
                        ));
                    }
                    None => requested.problems.push(t!(
                        "not a speed: {value}; hint: for example, 1.5 or 0.75",
                        value
                    )),
                },
                "volume" => match decimal(value.trim().trim_end_matches('%')) {
                    Some(level) if level <= 100.0 => requested.volume = Some(level / 100.0),
                    _ => requested.problems.push(t!(
                        "not a volume: {value}; hint: a percentage from 0 to 100",
                        value
                    )),
                },
                _ => {}
            }
        }
        requested
    }

    pub fn opens_media(&self) -> bool {
        self.playlist.is_some() || !self.media.is_empty()
    }

    /// Returns the origins that the playlist and the subtitles are fetched from, which the content security policy must let `fetch` reach.
    #[cfg(feature = "web")]
    pub fn fetched_origins(&self) -> Vec<String> {
        let subtitles = self.media.iter().flat_map(|(_, subtitles)| subtitles);
        let mut origins: Vec<String> = self
            .playlist
            .iter()
            .chain(subtitles)
            .filter_map(|text| web_address(text).ok())
            .filter_map(|address| Url::new(&address).ok())
            .map(|url| url.origin())
            .collect();
        origins.sort();
        origins.dedup();
        origins
    }
}

fn not_a_choice(name: &str, value: &str, choices: &str) -> String {
    t!(
        "not a choice for {name}: {value}; hint: use one of {choices}",
        name,
        value,
        choices
    )
}

/// Reads a number of digits with at most one decimal point, such as `90` or `1.5`; signs, exponents, `inf`, and `NaN` are not numbers here.
fn decimal(text: &str) -> Option<f64> {
    let ok = !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.');
    ok.then(|| text.parse::<f64>().ok()).flatten()
}

/// Reads a start time in seconds: `90` or `90.5`, `1:30` or `1:02:03`, or `1h2m3s` with any of its parts, as `1m30s` or `45s`.
fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim();
    let number = decimal;
    let seconds = if text.contains(':') {
        let parts: Vec<&str> = text.split(':').collect();
        if parts.len() > 3 {
            return None;
        }
        let (last, leading) = parts.split_last()?;
        let mut total = 0.0;
        for (i, part) in leading.iter().enumerate() {
            let value = number(part).filter(|v| v.fract() == 0.0)?;
            // Minutes after hours stay below 60, as seconds always do.
            if i > 0 && value >= 60.0 {
                return None;
            }
            total = total * 60.0 + value;
        }
        let last = number(last).filter(|v| *v < 60.0)?;
        total * 60.0 + last
    } else if text.ends_with(['h', 'm', 's']) {
        let mut total = 0.0;
        let mut rest = text;
        for (unit, scale) in [('h', 3600.0), ('m', 60.0), ('s', 1.0)] {
            if let Some((value, after)) = rest.split_once(unit) {
                total += number(value)? * scale;
                rest = after;
            }
        }
        if !rest.is_empty() {
            return None;
        }
        total
    } else {
        number(text)?
    };
    seconds.is_finite().then_some(seconds)
}

/// Reads visuals strictly: `none`, or a comma-separated list of at most one of `spectrogram`, `reassigned`, `stereo`, `chroma`, and `envelope` and at most one of `bars`, `persistence`, `vectorscope`, and `waves`.
fn parse_visuals(text: &str) -> Option<Visuals> {
    let text = text.trim();
    if text == "none" {
        return Some(Visuals::parse(""));
    }
    let mut groups = Vec::new();
    for item in text.split(',') {
        let visual = Visual::from_key(item.trim())?;
        if groups.contains(&visual.group()) {
            return None;
        }
        groups.push(visual.group());
    }
    Some(Visuals::parse(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(query: &[(&str, &str)]) -> Requested {
        let pairs: Vec<(String, String)> = query
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect();
        Requested::from_pairs(&pairs)
    }

    #[test]
    fn reads_start_times() {
        for (text, seconds) in [
            ("90", 90.0),
            ("90.5", 90.5),
            ("1:30", 90.0),
            ("1:02:03", 3723.0),
            ("90:00", 5400.0),
            ("1h2m3s", 3723.0),
            ("1m30s", 90.0),
            ("45s", 45.0),
            ("2m", 120.0),
            ("1h", 3600.0),
        ] {
            assert_eq!(parse_time(text), Some(seconds), "{text}");
        }
        for text in [
            "", "-5", "abc", "1:60", "1:60:00", "1:2:3:4", "1h30", "1s2m", "m", "nan", "1.5:00",
        ] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn reads_visuals_strictly() {
        assert_eq!(parse_visuals("none"), Some(Visuals::parse("")));
        assert_eq!(
            parse_visuals("spectrogram,bars"),
            Some(Visuals::parse("spectrogram,bars"))
        );
        assert_eq!(
            parse_visuals("persistence,reassigned"),
            Some(Visuals::parse("reassigned,persistence"))
        );
        assert_eq!(
            parse_visuals("vectorscope,spectrogram"),
            Some(Visuals::parse("spectrogram,vectorscope"))
        );
        assert_eq!(
            parse_visuals("waves,chroma"),
            Some(Visuals::parse("chroma,waves"))
        );
        assert_eq!(
            parse_visuals("stereo,bars"),
            Some(Visuals::parse("stereo,bars"))
        );
        assert_eq!(
            parse_visuals("envelope,waves"),
            Some(Visuals::parse("envelope,waves"))
        );
        assert_eq!(parse_visuals("waves"), Some(Visuals::parse("waves")));
        assert_eq!(
            parse_visuals("waves,spectrogram"),
            Some(Visuals::parse("spectrogram,waves"))
        );
        for text in [
            "",
            "stereo,chroma",
            "envelope,chroma",
            "spectrogram,stereo",
            "reassigned,chroma",
            "waves:log",
            "waves,vectorscope",
            "spectrogram:log",
            "bars:log",
            "bars:linear",
            "persistence:log",
            "persistence:power",
            "vectorscope:log",
            "spectrogram,reassigned",
            "bars,persistence",
            "persistence,vectorscope",
        ] {
            assert_eq!(parse_visuals(text), None, "{text}");
        }
    }

    #[test]
    fn binds_subtitles_to_the_url_before_them() {
        let requested = read(&[
            ("subtitle", "early.srt"),
            ("url", "a.mp4"),
            ("subtitle", "a.en.srt"),
            ("subtitle", "a.de.srt"),
            ("url", "b.mp3"),
        ]);
        assert_eq!(
            requested.media,
            [
                (
                    "a.mp4".to_string(),
                    vec!["a.en.srt".to_string(), "a.de.srt".to_string()]
                ),
                ("b.mp3".to_string(), vec![]),
            ]
        );
        assert_eq!(requested.problems.len(), 1, "the subtitle before every url");
    }

    #[test]
    fn reads_settings_and_reports_bad_values() {
        let requested = read(&[
            ("t", "1:30"),
            ("shuffle", ""),
            ("repeat", "one"),
            ("utm_source", "x"),
        ]);
        assert_eq!(requested.start, Some(90.0));
        assert!(requested.shuffle);
        assert_eq!(requested.repeat, Some(Repeat::One));
        assert!(
            requested.problems.is_empty(),
            "other parameters are left alone"
        );
        assert!(
            !read(&[]).shuffle,
            "the address's media keep their order by default"
        );

        let level = read(&[("speed", "1.5x"), ("volume", "40%")]);
        assert_eq!((level.speed, level.volume), (Some(1.5), Some(0.4)));
        assert!(level.problems.is_empty());
        let clamped = read(&[("speed", "40")]);
        assert_eq!(
            clamped.speed,
            Some(speed::MAX),
            "past the slider plays at its end"
        );
        assert_eq!(clamped.problems.len(), 1);
        for (name, value) in [
            ("speed", "-2"),
            ("speed", "fast"),
            ("speed", "inf"),
            ("volume", "150"),
            ("volume", "-1"),
        ] {
            let r = read(&[(name, value)]);
            assert!(r.speed.is_none() && r.volume.is_none(), "{name}={value}");
            assert_eq!(r.problems.len(), 1, "{name}={value}");
        }

        let bad = read(&[
            ("t", "soon"),
            ("shuffle", "yes"),
            ("repeat", "twice"),
            ("visuals", "x"),
        ]);
        assert_eq!(bad.problems.len(), 4);
        assert_eq!(
            (bad.start, bad.repeat, bad.visuals.is_none()),
            (None, None, true)
        );
    }
}
