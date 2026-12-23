//! Media player that shows an FFplay-style spectrogram for audio and video, compiled for either the browser (`web` feature) or native desktop with FFmpeg (`desktop` feature).

#[cfg(all(feature = "web", feature = "desktop"))]
compile_error!("enable only one of the `web` or `desktop` features");

#[cfg(not(any(feature = "web", feature = "desktop")))]
compile_error!("enable either the `web` or `desktop` feature");

mod address;
mod app;
mod awake;
mod bar;
#[cfg(feature = "desktop")]
mod cli;
#[cfg(feature = "desktop")]
mod crash;
#[cfg(feature = "desktop")]
mod desktop;
mod export;
#[cfg(all(feature = "desktop", windows))]
mod ffmpeg_dlls;
mod files;
#[cfg(feature = "desktop")]
mod folders;
mod hooks;
mod i18n;
mod icons;
mod info;
mod keys;
mod media_types;
mod overlay;
mod page;
mod panel;
#[cfg(feature = "web")]
mod pip;
mod player;
mod playlist;
#[cfg(feature = "web")]
mod session;
mod speed;
mod stats;
mod subtitle;
mod tags;
#[cfg(test)]
#[cfg(feature = "desktop")]
#[path = "engine/test_media.rs"]
mod test_media;
mod visual;
#[cfg(feature = "web")]
mod webapp;
mod widgets;

#[cfg(feature = "web")]
use ffplayx::noted::OrNote;
#[cfg(feature = "web")]
use ffplayx::scope;
use ffplayx::viz;

use app::App;

/// Why the content security policy could not be set, if it could not; the page says so once it runs.
#[cfg(feature = "web")]
static POLICY_FAILURE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Why the language file could not be loaded, if it could not; the page then shows English and says why once it runs.
#[cfg(feature = "web")]
static LANGUAGE_FAILURE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(feature = "web")]
fn main() {
    if let Err(err) = webapp::enforce_policy(&address::Requested::read().fetched_origins()) {
        POLICY_FAILURE
            .set(player::describe_js(&err))
            .or_note("keep the policy failure");
    }
    // The language never changes, so its texts are loaded before anything shows.
    wasm_bindgen_futures::spawn_local(async {
        if let Err(err) = wording::web::start().await {
            LANGUAGE_FAILURE
                .set(err)
                .or_note("keep the language failure");
        }
        dioxus::launch(App);
    });
}

#[cfg(feature = "desktop")]
fn main() {
    let launch = match cli::parse(std::env::args().skip(1)) {
        cli::Action::Run(launch) => launch,
        cli::Action::Print(text) => {
            println!("{text}");
            return;
        }
        cli::Action::Fail(err) => {
            eprintln!("E ffplayx: {err}");
            std::process::exit(1);
        }
        // Before FFmpeg, which registering needs not.
        cli::Action::Register(add) => match media_types::register::apply(add) {
            Ok(text) => {
                println!("{text}");
                return;
            }
            Err(err) => {
                eprintln!("E ffplayx: {err}");
                std::process::exit(1);
            }
        },
    };
    #[cfg(windows)]
    close_own_console();
    // Started from the Start menu, the player has no terminal to say what is missing.
    #[cfg(windows)]
    if let Err(err) = ffmpeg_dlls::locate() {
        eprintln!("E ffplayx: {err}");
        let _closed = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("FFplayx")
            .set_description(err)
            .show();
        std::process::exit(1);
    }
    if let Err(err) = ffplayx::engine::init() {
        eprintln!("E ffplayx: cannot initialize FFmpeg: {err}");
        std::process::exit(1);
    }
    i18n::init();
    desktop::set_launch(launch);
    dioxus::LaunchBuilder::desktop()
        .with_cfg(desktop::window_config())
        .launch(App);
}

/// Closes the console window that Windows before 11 24H2 opens for the player when Explorer or the Start menu starts it, since they ignore the detached console of its manifest. A console that the player shares with a shell stays, for the output of the command line.
#[cfg(all(feature = "desktop", windows))]
fn close_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};

    let mut ids = [0u32; 2];
    // SAFETY: the length passed is that of the buffer.
    let attached = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) };
    if attached == 1 {
        // SAFETY: nothing holds a handle of the console that this would invalidate.
        unsafe { FreeConsole() };
    }
}
