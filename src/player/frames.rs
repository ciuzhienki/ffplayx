use dioxus::core::spawn_forever;
use dioxus::prelude::*;

use super::Player;
use crate::i18n::t;
use crate::page;

impl Player {
    /// Shows the next or the previous frame, paused; once the playlist has finished, the previous frame is the last of the entry that played last, in its own colors.
    pub fn step_frame(self, forward: bool) {
        if !self.loaded() {
            return;
        }
        self.resume_ended();
        if !*self.has_picture.peek() {
            self.say(t!("frames step only in videos"));
            return;
        }
        // Browsers do not tell a video's frame rate, so the page measures the frames while the video plays; until then, as for a video file that does not give its rate, a step is a guess of 1/30 s, and the notice says so.
        #[cfg(feature = "web")]
        spawn_forever(async move {
            let mut reply = page::listen("stepFrame", &[if forward { 1.0 } else { -1.0 }.into()]);
            if reply.next().await.as_deref() == Some("guess") {
                self.say(t!(
                    "stepped 1/30 s: the frame rate is known once the video plays"
                ));
            }
        });
        #[cfg(feature = "desktop")]
        {
            // A seek while paused shows the frame there, decoded from the key frame before it.
            let known = *self.frame_step.peek();
            if known.is_none() {
                self.say(t!("stepped 1/30 s: the video does not give its frame rate"));
            }
            let step = known.unwrap_or(1.0 / 30.0);
            // The clock is past the frame that shows by up to a frame, or before it where a seek found none.
            let now = self.live_position();
            let shown = self.shown_frame().unwrap_or(now);
            self.pause();
            let target = if forward {
                shown + step
            } else {
                shown.min(now) - step
            };
            let duration = *self.duration.peek();
            let end = if duration.is_finite() {
                duration
            } else {
                f64::MAX
            };
            self.seek_to(target.clamp(0.0, end));
        }
    }

    /// Saves what the stage shows, the picture or the visuals, as a PNG: the browser downloads it, and the desktop player writes it into the pictures folder.
    pub fn snapshot(self) {
        if !self.loaded() {
            return;
        }
        let name = self.snapshot_name();
        let desktop = cfg!(feature = "desktop");
        spawn_forever(async move {
            let mut reply = page::listen(
                "snapshot",
                &[name.as_str().into(), f64::from(u8::from(desktop)).into()],
            );
            let Some(message) = reply.next().await else {
                return;
            };
            if let Some(reason) = message.strip_prefix("error:") {
                self.warn(t!("cannot save the picture: {reason}", reason));
                return;
            }
            #[cfg(feature = "web")]
            self.say(t!("picture downloaded: {file}", file = name));
            #[cfg(feature = "desktop")]
            match save_picture(&name, &message) {
                Ok(place) => self.say(t!("picture saved: {place}", place = place.display())),
                Err(reason) => self.warn(t!("cannot save the picture: {reason}", reason)),
            }
        });
    }

    fn snapshot_name(&self) -> String {
        let stem = self
            .playlist
            .peek()
            .current()
            .map(|e| {
                let path = e.path.trim_end_matches(['/', '\\']);
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                file.rsplit_once('.')
                    .map_or(file, |(stem, _)| stem)
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "ffplayx".into());
        // Characters that some file systems refuse.
        let stem: String = stem
            .chars()
            .map(|c| {
                if c.is_control() || "<>:\"/\\|?*".contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let seconds = self.position.peek().max(0.0) as u64;
        let time = format!(
            "{:02}-{:02}-{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        );
        format!("{stem}-{time}.png")
    }
}

#[cfg(feature = "desktop")]
fn save_picture(name: &str, data: &str) -> Result<std::path::PathBuf, String> {
    use base64::Engine as _;

    let encoded = data
        .strip_prefix("data:image/png;base64,")
        .ok_or("the page sent no PNG")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|err| err.to_string())?;
    let folder = pictures_folder().ok_or("no home folder")?;
    std::fs::create_dir_all(&folder).map_err(|err| err.to_string())?;
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "png"));
    let mut place = folder.join(name);
    let mut n = 2;
    while place.exists() {
        place = folder.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    std::fs::write(&place, bytes).map_err(|err| err.to_string())?;
    Ok(place)
}

/// Returns `%USERPROFILE%\Pictures`; a Pictures folder that OneDrive moved is not followed.
#[cfg(all(feature = "desktop", windows))]
fn pictures_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").map(|home| std::path::PathBuf::from(home).join("Pictures"))
}

/// Returns the user's pictures folder as `xdg-user-dirs` names it, or `~/Pictures`.
///
/// `Flatpak` points `XDG_CONFIG_HOME` into the app's own folder, so the names are also looked for in `~/.config`, where the desktop keeps them.
#[cfg(all(feature = "desktop", not(windows)))]
fn pictures_folder() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    let home = PathBuf::from(std::env::var_os("HOME")?);
    let configs = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .into_iter()
        .chain([home.join(".config")]);
    let named = configs
        .filter_map(|config| std::fs::read_to_string(config.join("user-dirs.dirs")).ok())
        .next()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix("XDG_PICTURES_DIR=")?;
                let value = value.trim_matches('"');
                Some(match value.strip_prefix("$HOME") {
                    Some(rest) => home.join(rest.trim_start_matches('/')),
                    None => PathBuf::from(value),
                })
            })
        });
    Some(named.unwrap_or_else(|| home.join("Pictures")))
}

#[cfg(test)]
#[cfg(feature = "desktop")]
mod tests {
    use super::*;
    use crate::player::tests::Harness;

    #[test]
    fn a_picture_is_named_after_the_track_and_saved_without_overwriting() {
        let mut h = Harness::new();
        // SAFETY: `cargo nextest` runs each test in a process of its own, before any other thread reads the environment.
        unsafe { std::env::set_var("HOME", h.media.path("home")) };
        std::fs::create_dir_all(h.media.path("config")).unwrap();
        h.media.write(
            "config/user-dirs.dirs",
            "XDG_PICTURES_DIR=\"$HOME/Shots\"\n",
        );
        assert_eq!(h.act(|p| p.snapshot_name()), "ffplayx-00-00-00.png");
        let tone = h.media.tone("a:b.c.wav", 2.0);
        h.add(vec![tone]);
        h.run_until("the tone plays", |p| p.loaded_entry.peek().is_some());
        h.act(|p| p.seek_to(1.0));
        assert_eq!(h.act(|p| p.snapshot_name()), "a_b.c-00-00-01.png");

        let png = "data:image/png;base64,iVBORw0KGgo=";
        let first = save_picture("a.png", png).unwrap();
        let second = save_picture("a.png", png).unwrap();
        assert_eq!(first, h.media.path("home/Shots/a.png"));
        assert_eq!(second, h.media.path("home/Shots/a (2).png"));
        assert_eq!(std::fs::read(&first).unwrap(), b"\x89PNG\r\n\x1a\n");
        assert!(save_picture("b.png", "data:text/plain,hi").is_err());
        assert!(save_picture("b.png", "data:image/png;base64,!!").is_err());
    }
}
