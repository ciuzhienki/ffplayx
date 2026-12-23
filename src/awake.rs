//! Keeping the screen on while the stage shows something that plays, and on desktop the computer awake while anything plays, as the browser does for a video it shows itself.
//!
//! The browser keeps the screen on for a visible `<video>` that plays, but not for audio whose visuals a canvas draws; the desktop window asks for nothing by itself. The page asks with the Screen Wake Lock API (`keepAwake` of public/stage.js); the desktop player asks the desktop portal's `Inhibit` on Linux, which needs no permission in `Flatpak`, and `SetThreadExecutionState` on Windows, and keeps nothing awake elsewhere.

use dioxus::prelude::*;

use crate::i18n::t;
use crate::player::Player;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Nothing,
    /// The computer, not the screen: sound plays with nothing to watch, or out of view.
    System,
    /// The screen and the computer: the stage shows a picture or visuals that play.
    Screen,
}

/// Returns whether anyone may watch the stage. The browser itself lets the screen of a hidden page turn off.
fn seen(_player: &Player) -> bool {
    #[cfg(feature = "desktop")]
    return (_player.seen)();
    #[cfg(feature = "web")]
    true
}

/// Returns what `player` needs kept awake now, subscribing to what it depends on.
fn wanted(player: &Player) -> Wake {
    let playing = player.loaded_entry.read().is_some() && !(player.paused)();
    if !playing {
        Wake::Nothing
    } else if (player.picture_shown() || !player.shown_visuals().is_empty()) && seen(player) {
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
    #[cfg(feature = "desktop")]
    {
        let inhibitor = use_hook(|| std::rc::Rc::new(inhibitor::Inhibitor::start()));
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

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use crate::player::tests::Harness;
    use ffplayx::engine::FrameQuery;

    #[test]
    fn the_screen_stays_on_only_while_the_window_is_in_view() {
        let mut h = Harness::new();
        h.act(|p| assert_eq!(wanted(&p), Wake::Nothing));
        let tone = h.media.tone("tone.wav", 20.0);
        h.add(vec![tone]);
        let ask = |p: Player, hidden| {
            let query = FrameQuery {
                width: 64,
                height: 48,
                hidden,
                ..FrameQuery::default()
            };
            p.engine.peek().as_ref().unwrap().next_frame(query);
        };
        h.run_until("the visuals are watched", |p| {
            ask(p, false);
            wanted(&p) == Wake::Screen
        });
        h.run_until("the window is out of view", |p| {
            ask(p, true);
            wanted(&p) == Wake::System
        });
        h.run_until("it is back", |p| {
            ask(p, false);
            wanted(&p) == Wake::Screen
        });
    }
}

/// Asks the system on a thread of its own: a call may wait, as for the session bus, and Windows keeps what a thread asked only while that thread lives.
#[cfg(feature = "desktop")]
mod inhibitor {
    use std::sync::mpsc;

    use tokio::sync::Mutex as AsyncMutex;
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    use super::Wake;
    #[cfg(not(any(target_os = "linux", windows)))]
    use super::nothing as system;
    #[cfg(target_os = "linux")]
    use super::portal as system;
    #[cfg(windows)]
    use super::power as system;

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
                eprintln!("W inhibit: the thread that asks the system has stopped");
            }
        }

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
        let mut session = match system::Session::open() {
            Ok(session) => session,
            Err(reason) => {
                tell(reason);
                return;
            }
        };
        let mut current = Wake::Nothing;
        for wake in asks {
            if wake != current {
                current = wake;
                if let Err(reason) = session.set(wake) {
                    tell(reason);
                }
            }
        }
    }
}

/// The `Inhibit` interface of the desktop portal, whose request lasts until it is closed.
#[cfg(all(feature = "desktop", target_os = "linux"))]
mod portal {
    use gio::glib::{self, ToVariant};

    use super::Wake;
    use crate::i18n::t;

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const CALL_MS: i32 = 5000;

    pub struct Session {
        bus: gio::DBusConnection,
        // The request that keeps the current inhibition, which closing ends.
        request: Option<String>,
    }

    impl Session {
        pub fn open() -> Result<Self, String> {
            gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
                .map(|bus| Self { bus, request: None })
                .map_err(|err| err.message().to_string())
        }

        pub fn set(&mut self, wake: Wake) -> Result<(), String> {
            let closed = self
                .request
                .take()
                .map_or(Ok(()), |path| close(&self.bus, &path));
            // The portal's flags: 4 keeps the computer from suspending, 8 the screen on.
            let flags = match wake {
                Wake::Nothing => 0,
                Wake::System => 4,
                Wake::Screen => 4 | 8,
            };
            if flags != 0 {
                self.request =
                    Some(inhibit(&self.bus, flags).map_err(|err| err.message().to_string())?);
            }
            closed.map_err(|err| err.message().to_string())
        }
    }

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

/// `SetThreadExecutionState` of Windows, which needs no permission, and which holds until the thread that asked asks again or ends.
#[cfg(all(feature = "desktop", windows))]
mod power {
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    use super::Wake;

    pub struct Session;

    impl Session {
        pub fn open() -> Result<Self, String> {
            Ok(Self)
        }

        pub fn set(&mut self, wake: Wake) -> Result<(), String> {
            let flags = ES_CONTINUOUS
                | match wake {
                    Wake::Nothing => 0,
                    Wake::System => ES_SYSTEM_REQUIRED,
                    Wake::Screen => ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
                };
            // SAFETY: the call takes flags alone.
            if unsafe { SetThreadExecutionState(flags) } == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(())
        }
    }
}

/// Elsewhere, such as on macOS, which no package of the player targets, the desktop player keeps nothing awake.
#[cfg(all(feature = "desktop", not(any(target_os = "linux", windows))))]
mod nothing {
    use super::Wake;

    pub struct Session;

    impl Session {
        pub fn open() -> Result<Self, String> {
            Ok(Self)
        }

        pub fn set(&mut self, _wake: Wake) -> Result<(), String> {
            Ok(())
        }
    }
}
