//! Keeping the screen on while the stage shows something that plays, and on desktop the
//! computer awake while anything plays, as the browser does for a video it shows itself.
//!
//! The browser keeps the screen on for a visible `<video>` that plays, but not for audio
//! whose visuals a canvas draws; the desktop window asks for nothing by itself. The page
//! asks with the Screen Wake Lock API (`keepAwake` of public/stage.js), and the desktop
//! player asks the desktop portal's `Inhibit`, which needs no permission in `Flatpak`.

use dioxus::prelude::*;

use crate::i18n::t;
use crate::player::Player;

/// How much to keep awake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Nothing,
    /// The computer, not the screen: sound plays with nothing to watch.
    System,
    /// The screen and the computer: the stage shows a picture or visuals that play.
    Screen,
}

/// Returns what `player` needs kept awake now, subscribing to what it depends on.
fn wanted(player: &Player) -> Wake {
    let playing = player.loaded_entry.read().is_some() && !(player.paused)();
    if !playing {
        Wake::Nothing
    } else if player.picture_shown() || !player.shown_visuals().is_empty() {
        Wake::Screen
    } else {
        Wake::System
    }
}

/// Keeps awake what [`wanted`] says, and warns once when the system refuses.
pub fn use_keep_awake(player: Player) {
    #[cfg(feature = "web")]
    {
        use_future(move || async move {
            let mut refusals = crate::page::listen("watchAwake", &[]);
            if let Some(reason) = refusals.next().await {
                player.warn(t!(
                    "the screen may turn off while this plays: {reason}",
                    reason
                ));
            }
        });
        use_effect(move || {
            let screen = wanted(&player) == Wake::Screen;
            crate::page::call("keepAwake", &[(if screen { "screen" } else { "" }).into()]);
        });
    }
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    {
        let inhibitor = use_hook(|| std::rc::Rc::new(portal::Inhibitor::start()));
        let refusals = std::rc::Rc::clone(&inhibitor);
        use_future(move || {
            let refusals = std::rc::Rc::clone(&refusals);
            async move {
                // A refusal is said once, and again only after a different one.
                let mut said = String::new();
                while let Some(reason) = refusals.next_refusal().await {
                    if reason != said {
                        player.warn(t!(
                            "the screen or the computer may sleep while this plays: {reason}",
                            reason
                        ));
                        said = reason;
                    }
                }
            }
        });
        use_effect(move || inhibitor.set(wanted(&player)));
    }
}

/// The `Inhibit` interface of the desktop portal, asked on a thread of its own as the
/// calls wait for the session bus.
#[cfg(all(feature = "desktop", target_os = "linux"))]
mod portal {
    use std::sync::mpsc;

    use gio::glib::{self, ToVariant};
    use tokio::sync::Mutex as AsyncMutex;
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    use super::Wake;
    use crate::i18n::t;

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    /// How long a call to the portal may take, in milliseconds.
    const CALL_MS: i32 = 5000;

    pub struct Inhibitor {
        wanted: mpsc::Sender<Wake>,
        refusals: AsyncMutex<UnboundedReceiver<String>>,
    }

    impl Inhibitor {
        pub fn start() -> Self {
            let (wanted, asks) = mpsc::channel();
            let (refuse, refusals) = unbounded_channel();
            let spawned = std::thread::Builder::new()
                .name("ffplayx-inhibit".into())
                .spawn({
                    let refuse = refuse.clone();
                    move || run(&asks, &refuse)
                });
            if let Err(err) = spawned {
                let _sent = refuse.send(err.to_string());
            }
            Self {
                wanted,
                refusals: AsyncMutex::new(refusals),
            }
        }

        pub fn set(&self, wake: Wake) {
            if self.wanted.send(wake).is_err() {
                eprintln!("W inhibit: the thread that asks the portal has stopped");
            }
        }

        /// Waits for the next reason the portal or the session bus refused.
        pub async fn next_refusal(&self) -> Option<String> {
            self.refusals.lock().await.recv().await
        }
    }

    fn run(asks: &mpsc::Receiver<Wake>, refuse: &UnboundedSender<String>) {
        let tell = |reason: String| {
            if refuse.send(reason).is_err() {
                eprintln!("W inhibit: no player to tell");
            }
        };
        let bus = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            Ok(bus) => bus,
            Err(err) => {
                tell(err.message().to_string());
                return;
            }
        };
        let mut current = Wake::Nothing;
        // The request that keeps the current inhibition, which closing ends.
        let mut request: Option<String> = None;
        for wake in asks {
            if wake == current {
                continue;
            }
            current = wake;
            if let Some(path) = request.take()
                && let Err(err) = close(&bus, &path)
            {
                tell(err.message().to_string());
            }
            // The portal's flags: 4 keeps the computer from suspending, 8 the screen on.
            let flags = match wake {
                Wake::Nothing => continue,
                Wake::System => 4,
                Wake::Screen => 4 | 8,
            };
            match inhibit(&bus, flags) {
                Ok(path) => request = Some(path),
                Err(err) => tell(err.message().to_string()),
            }
        }
    }

    /// Returns the arguments of `Inhibit`: no window, `flags`, and the reason.
    fn inhibit_arguments(flags: u32) -> glib::Variant {
        let options = glib::VariantDict::new(None);
        options.insert_value("reason", &t!("playing media").to_variant());
        glib::Variant::tuple_from_iter(["".to_variant(), flags.to_variant(), options.end()])
    }

    fn inhibit(bus: &gio::DBusConnection, flags: u32) -> Result<String, glib::Error> {
        let parameters = inhibit_arguments(flags);
        let reply = bus.call_sync(
            Some(PORTAL),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Inhibit",
            "Inhibit",
            Some(&parameters),
            Some(glib::VariantTy::new("(o)").map_err(|err| {
                glib::Error::new(gio::IOErrorEnum::InvalidArgument, &err.to_string())
            })?),
            gio::DBusCallFlags::NONE,
            CALL_MS,
            gio::Cancellable::NONE,
        )?;
        reply
            .try_child_value(0)
            .and_then(|path| path.str().map(str::to_string))
            .ok_or_else(|| {
                glib::Error::new(gio::IOErrorEnum::InvalidData, "the portal gave no request")
            })
    }

    fn close(bus: &gio::DBusConnection, request: &str) -> Result<(), glib::Error> {
        bus.call_sync(
            Some(PORTAL),
            request,
            "org.freedesktop.portal.Request",
            "Close",
            None,
            None,
            gio::DBusCallFlags::NONE,
            CALL_MS,
            gio::Cancellable::NONE,
        )
        .map(|_| ())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn inhibit_arguments_have_the_portal_signature() {
            assert_eq!(inhibit_arguments(12).type_().as_str(), "(sua{sv})");
        }
    }
}
