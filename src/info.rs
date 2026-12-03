//! Panels that describe things: the current track, and the player's version and keys.

use dioxus::prelude::*;

use crate::i18n::{self, n, t};
use crate::keys;
use crate::player::{Entry, Media, Player, Tags, format_time};
use crate::tags::Meta;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// File details for the `i` key, like a short `ffprobe` summary: what the
/// file is and says about itself, not how it plays. Details the file lacks take no room.
#[component]
pub fn TrackInfo(entry: Entry) -> Element {
    let player = use_context::<Player>();
    let video_size = player.video_size();
    let cover = player
        .cover
        .read()
        .as_ref()
        .filter(|(id, _)| *id == entry.id)
        .map(|(_, url)| url.url().to_string());
    let mut rows: Vec<(&'static str, Option<String>)> = Vec::new();
    if let Some(meta) = entry.meta() {
        rows.extend(tag_rows(meta));
    }
    let duration = (player.duration)();
    rows.push((
        n!("duration"),
        duration.is_finite().then(|| format_time(duration)),
    ));
    rows.push((n!("video"), video_size.map(|(w, h)| format!("{w}×{h}"))));
    rows.push((n!("path"), Some(entry.path.clone())));
    match &entry.media {
        Media::File(file) => {
            #[cfg(feature = "web")]
            {
                rows.push((n!("type"), Some(file.type_()).filter(|k| !k.is_empty())));
                rows.push((
                    n!("size"),
                    Some(format!("{:.1} MiB", file.size() / (1024.0 * 1024.0))),
                ));
                rows.push((n!("modified"), format_date(file.last_modified())));
            }
            #[cfg(feature = "desktop")]
            if let Ok(meta) = std::fs::metadata(file) {
                rows.push((
                    n!("size"),
                    Some(format!("{:.1} MiB", meta.len() as f64 / (1024.0 * 1024.0))),
                ));
            }
        }
        Media::Url(_) => rows.push((n!("source"), Some(t!("web address").into()))),
        Media::Missing => rows.push((n!("source"), Some(t!("not found").into()))),
    }
    if let Tags::Failed(reason) = &entry.tags {
        rows.push((n!("tags"), Some(t!("cannot read: {reason}", reason))));
    }
    if let Some(reason) = &entry.broken {
        rows.push((n!("skipped"), Some(reason.clone())));
    }
    // The labels are English until here, where they are shown.
    let rows: Vec<(&str, String)> = rows
        .into_iter()
        .filter_map(|(key, value)| value.map(|v| (i18n::text(key), v)))
        .collect();
    rsx! {
        if let Some(src) = cover {
            img { class: "cover", src, alt: t!("Cover") }
        }
        dl { class: "info",
            for (key , value) in rows {
                dt { "{key}" }
                dd { "{value}" }
            }
        }
    }
}

/// Returns the rows for the tags and audio properties of a file.
fn tag_rows(meta: &Meta) -> Vec<(&'static str, Option<String>)> {
    let count = |n: Option<(u32, Option<u32>)>| {
        n.map(|(n, total)| match total {
            Some(total) => format!("{n} / {total}"),
            None => n.to_string(),
        })
    };
    vec![
        (n!("title"), meta.title.clone()),
        (n!("artist"), meta.artist.clone()),
        (n!("album"), meta.album.clone()),
        (n!("album artist"), meta.album_artist.clone()),
        (n!("track"), count(meta.track)),
        (n!("disc"), count(meta.disc)),
        (n!("date"), meta.date.clone()),
        (n!("genre"), meta.genre.clone()),
        (n!("comment"), meta.comment.clone()),
        (n!("format"), meta.format.clone()),
        (n!("sample rate"), meta.sample_rate.map(format_rate)),
        (n!("bit depth"), meta.bit_depth.map(|b| format!("{b} bit"))),
        (n!("channels"), meta.channels.map(format_channels)),
        (n!("bitrate"), meta.bitrate.map(|b| format!("{b} kbit/s"))),
    ]
}

/// Formats a sample rate in Hz as kHz, such as `44.1 kHz` or `48 kHz`.
fn format_rate(hz: u32) -> String {
    let khz = f64::from(hz) / 1000.0;
    if khz.fract() == 0.0 {
        format!("{khz:.0} kHz")
    } else {
        format!("{khz} kHz")
    }
}

fn format_channels(channels: u8) -> String {
    match channels {
        1 => t!("mono").into(),
        2 => t!("stereo").into(),
        n => t!("{count} channels", count = n),
    }
}

/// Formats a time in milliseconds since 1970 as local `YYYY-MM-DD hh:mm`, if it is valid.
#[cfg(feature = "web")]
fn format_date(millis: f64) -> Option<String> {
    let date = js_sys::Date::new(&millis.into());
    if date.get_time().is_nan() {
        return None;
    }
    Some(format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes()
    ))
}

/// The version and every keyboard shortcut.
#[component]
pub fn Help() -> Element {
    rsx! {
        div { class: "help",
            p { class: "version",
                strong { "FFplayx" }
                " {VERSION}"
            }
            dl { class: "keys",
                for shortcut in keys::ALL {
                    dt {
                        for key in shortcut.keys.split(' ') {
                            kbd { "{key}" }
                        }
                    }
                    dd { {i18n::text(shortcut.action)} }
                }
            }
        }
    }
}
