//! Player state and the actions that keys, the bar, and the sidebar share.
//!
//! The state is [`Player`], a set of signals; its actions live in the submodules, by what
//! they act on.

mod captions;
mod controls;
mod describe;
#[cfg(feature = "desktop")]
mod desktop;
mod entry;
mod frames;
mod layers;
mod local;
mod menus;
mod open;
mod playback;
mod queue;
mod remote;
mod stats;
mod storage;
#[cfg(feature = "desktop")]
mod streams;

use std::collections::BTreeSet;
use std::rc::Rc;
#[cfg(feature = "desktop")]
use std::sync::{Arc, Mutex};

use dioxus::prelude::*;
#[cfg(feature = "desktop")]
use ffplayx::engine::Engine;
#[cfg(feature = "web")]
use web_sys::{Element as DomElement, HtmlCanvasElement, HtmlInputElement, HtmlVideoElement};

use crate::files::Picked;
use crate::i18n::t;
#[cfg(feature = "web")]
use crate::pip::PipWindow;
use crate::playlist::Playlist;
#[cfg(feature = "web")]
use crate::scope::Scope;
#[cfg(feature = "web")]
use crate::visual::Visual;
use crate::visual::Visuals;
use crate::viz::Scale;
use entry::SubtitleTrack;
use storage::{SHUFFLE_KEY, VISUALS_KEY, VISUALS_ON_VIDEOS_KEY, saved_item, saved_side};

pub use captions::has_subtitles;
pub use controls::{SEEK_LONG, SEEK_SHORT};
pub use describe::format_time;
#[cfg(feature = "web")]
pub use describe::{describe_js, js_name};
pub use entry::{Entry, Media, ObjectUrl, Tags, subtitle_file};
pub use remote::web_address;

/// Shared album cover bytes served by the desktop asset handler: `(entry_id, mime, bytes)`.
#[cfg(feature = "desktop")]
pub type CoverData = Arc<Mutex<Option<(u64, String, Vec<u8>)>>>;

/// A popup menu or panel that opens from a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Speed,
    Captions,
    Visuals,
    /// The open menu of the start screen.
    Open,
    /// The add menu of the playlist.
    Add,
    /// Details of the current track.
    Info,
    /// The version and the keyboard shortcuts.
    Help,
    /// The dialog that takes a web address.
    Url,
}

/// A file picker; on web the page keeps hidden inputs mounted, while on desktop native
/// dialogs open directly.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Media, subtitles, or playlists.
    Files,
    Folder,
}

/// The side a floating control sits on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// A short status line; `id` restarts its fade-out.
#[derive(Clone, PartialEq)]
pub struct Notice {
    pub id: u32,
    pub text: String,
    /// Warnings stay longer and stand out.
    pub warning: bool,
}

/// A part of the track that plays over and over: from `start` to `end`, once `end` is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AbLoop {
    pub start: f64,
    pub end: Option<f64>,
}

/// A line that stays until dismissed or until a track plays.
#[derive(Clone, PartialEq)]
pub struct Message {
    pub text: String,
    /// An error, or news such as the end of the playlist.
    pub error: bool,
}

#[derive(Clone, Copy)]
pub enum Step {
    Next,
    Previous,
    /// Moves on after a track ends, which keeps the track with repeat-one.
    Advance,
}

/// All player state; every field is a signal, so the struct is cheap to copy.
#[derive(Clone, Copy)]
pub struct Player {
    #[cfg(feature = "web")]
    pub root: Signal<Option<DomElement>>,
    #[cfg(feature = "web")]
    pub video: Signal<Option<HtmlVideoElement>>,
    /// One canvas per visual, in [`Visual::ALL`] order.
    #[cfg(feature = "web")]
    pub canvases: Signal<[Option<HtmlCanvasElement>; Visual::ALL.len()]>,
    #[cfg(feature = "desktop")]
    pub engine: Signal<Option<Arc<Engine>>>,
    #[cfg(feature = "desktop")]
    pub video_size: Signal<Option<(u32, u32)>>,
    #[cfg(feature = "desktop")]
    pub active_seq: Signal<u64>,
    #[cfg(feature = "desktop")]
    active_cues: Signal<Vec<(usize, String)>>,
    /// The audio and subtitle streams and the chapters of the source that plays.
    #[cfg(feature = "desktop")]
    contents: Signal<ffplayx::engine::Contents>,
    /// The audio stream that plays.
    #[cfg(feature = "desktop")]
    audio_stream: Signal<Option<usize>>,
    /// The time between two frames of the picture, in seconds.
    #[cfg(feature = "desktop")]
    frame_step: Signal<Option<f64>>,
    /// How much later than written subtitles show, in seconds; see [`Player::shift_subtitles`].
    subtitle_delay: Signal<f64>,
    #[cfg(feature = "desktop")]
    pub cover_data: Signal<CoverData>,
    #[cfg(feature = "desktop")]
    poll_wake: Signal<Arc<tokio::sync::Notify>>,
    pub visuals: Signal<Visuals>,
    /// Whether videos show the visuals instead of their picture.
    pub visuals_on_videos: Signal<bool>,
    /// The scale of the bars layer drawn now, if any.
    layer_scale: Signal<Option<Scale>>,
    /// The sample rate the spectrum is drawn for; see [`Player::sync_reference_rate`].
    reference_rate: Signal<Option<f32>>,
    /// The picture-in-picture window while it is open.
    #[cfg(feature = "web")]
    pub(crate) pip_window: Signal<Option<Rc<PipWindow>>>,
    /// Whether a picture-in-picture window was asked for and has not opened yet.
    #[cfg(feature = "web")]
    pub(crate) pip_opening: Signal<bool>,
    pub pip: Signal<bool>,
    #[cfg(feature = "web")]
    scope: Signal<Option<Scope>>,
    pub playlist: Signal<Playlist<Entry>>,
    #[cfg(feature = "web")]
    source: Signal<Option<ObjectUrl>>,
    /// Picked files kept to resolve playlists and subtitles later.
    pub(crate) picked: Signal<Vec<Picked>>,
    #[cfg(feature = "web")]
    pub pick_files: Signal<Option<HtmlInputElement>>,
    #[cfg(feature = "web")]
    pub pick_folder: Signal<Option<HtmlInputElement>>,
    pub subtitles: Signal<Vec<SubtitleTrack>>,
    pub caption: Signal<Option<usize>>,
    pub has_picture: Signal<bool>,
    pub paused: Signal<bool>,
    pub position: Signal<f64>,
    /// Preview timestamp while the user is dragging the progress slider without releasing yet.
    pub scrubbing: Signal<Option<f64>>,
    pub duration: Signal<f64>,
    pub muted: Signal<bool>,
    pub volume: Signal<f64>,
    pub speed: Signal<f64>,
    pub ab_loop: Signal<Option<AbLoop>>,
    /// Where the next track that loads starts, once, as the page's address or CLI asks.
    pending_start: Signal<Option<f64>>,
    /// Whether the screen is locked: clicks and taps reach only the lock buttons, and the
    /// panels stay hidden; keys and media keys still work.
    pub locked: Signal<bool>,
    /// Whether a task reads the tags of the entries that have none yet.
    tag_reader: Signal<bool>,
    /// The cover of the current entry, by entry id, as an image URL.
    pub cover: Signal<Option<(u64, Rc<ObjectUrl>)>>,
    pub message: Signal<Option<Message>>,
    pub notice: Signal<Option<Notice>>,
    /// Entries skipped in a row because they could not play, reported together.
    skipped: Signal<Vec<String>>,
    /// Whether the source set last has not played yet.
    loading: Signal<bool>,
    pub show_playlist: Signal<bool>,
    /// Whether the statistics panel shows, as the backtick key toggles it.
    pub show_stats: Signal<bool>,
    /// The id of the entry that the media holds, loading or loaded, if any.
    pub loaded_entry: Signal<Option<u64>>,
    pub side: Signal<Side>,
    pub menu: Signal<Option<Menu>>,
    /// Whether the open menu was opened by a click or a key, so leaving it keeps it open.
    menu_pinned: Signal<bool>,
    /// Counts mouse moves into menus, so a delayed close sees a newer one and stays.
    menu_hovers: Signal<u32>,
    /// The ids of the entries chosen for removal while the playlist is in delete mode.
    pub selection: Signal<Option<BTreeSet<u64>>>,
    pub fullscreen: Signal<bool>,
    #[cfg(feature = "desktop")]
    pub maximized: Signal<bool>,
    /// The playlist row being dragged, so the page ignores the drop as a file drop.
    pub dragged_row: Signal<Option<usize>>,
    #[cfg(feature = "web")]
    pub(crate) export: Signal<Option<ObjectUrl>>,
}

impl Player {
    pub fn new() -> Self {
        // File reads run in the root scope (see `spawn_forever`), so the root owns the state.
        fn owned<T: 'static>(value: T) -> Signal<T> {
            Signal::new_in_scope(value, ScopeId::ROOT)
        }
        Self {
            #[cfg(feature = "web")]
            root: owned(None),
            #[cfg(feature = "web")]
            video: owned(None),
            #[cfg(feature = "web")]
            canvases: owned(Default::default()),
            #[cfg(feature = "desktop")]
            engine: owned(None),
            #[cfg(feature = "desktop")]
            video_size: owned(None),
            #[cfg(feature = "desktop")]
            active_seq: owned(0),
            #[cfg(feature = "desktop")]
            active_cues: owned(Vec::new()),
            #[cfg(feature = "desktop")]
            contents: owned(ffplayx::engine::Contents::default()),
            #[cfg(feature = "desktop")]
            audio_stream: owned(None),
            #[cfg(feature = "desktop")]
            frame_step: owned(None),
            subtitle_delay: owned(0.0),
            #[cfg(feature = "desktop")]
            cover_data: owned(Arc::new(Mutex::new(None))),
            #[cfg(feature = "desktop")]
            poll_wake: owned(Arc::new(tokio::sync::Notify::new())),
            visuals: owned(
                saved_item(VISUALS_KEY).map_or_else(Visuals::default, |s| Visuals::parse(&s)),
            ),
            visuals_on_videos: owned(saved_item(VISUALS_ON_VIDEOS_KEY).as_deref() == Some("on")),
            layer_scale: owned(None),
            reference_rate: owned(None),
            #[cfg(feature = "web")]
            pip_window: owned(None),
            #[cfg(feature = "web")]
            pip_opening: owned(false),
            pip: owned(false),
            #[cfg(feature = "web")]
            scope: owned(None),
            playlist: owned(Playlist::new(
                saved_item(SHUFFLE_KEY).as_deref() == Some("on"),
            )),
            #[cfg(feature = "web")]
            source: owned(None),
            picked: owned(Vec::new()),
            #[cfg(feature = "web")]
            pick_files: owned(None),
            #[cfg(feature = "web")]
            pick_folder: owned(None),
            subtitles: owned(Vec::new()),
            caption: owned(None),
            has_picture: owned(false),
            paused: owned(true),
            position: owned(0.0),
            scrubbing: owned(None),
            duration: owned(f64::NAN),
            muted: owned(false),
            volume: owned(1.0),
            speed: owned(1.0),
            ab_loop: owned(None),
            pending_start: owned(None),
            locked: owned(false),
            tag_reader: owned(false),
            cover: owned(None),
            message: owned(None),
            notice: owned(None),
            skipped: owned(Vec::new()),
            loading: owned(false),
            show_playlist: owned(false),
            show_stats: owned(false),
            loaded_entry: owned(None),
            side: owned(saved_side().unwrap_or(Side::Left)),
            menu: owned(None),
            menu_pinned: owned(false),
            menu_hovers: owned(0),
            selection: owned(None),
            fullscreen: owned(false),
            #[cfg(feature = "desktop")]
            maximized: owned(false),
            dragged_row: owned(None),
            #[cfg(feature = "web")]
            export: owned(None),
        }
    }

    /// Shows a short notice.
    pub fn say(self, text: impl Into<String>) {
        self.notify(text.into(), false);
    }

    /// Shows a warning: something failed, but the player goes on.
    pub fn warn(self, text: impl Into<String>) {
        self.notify(text.into(), true);
    }

    fn notify(mut self, text: String, warning: bool) {
        let id = self
            .notice
            .peek()
            .as_ref()
            .map_or(0, |n| n.id.wrapping_add(1));
        self.notice.set(Some(Notice { id, text, warning }));
    }

    /// Shows an error that stays until dismissed or until a track plays.
    pub fn fail(mut self, text: impl Into<String>) {
        self.message.set(Some(Message {
            text: text.into(),
            error: true,
        }));
    }

    /// Says that the playlist has finished until dismissed or until a track plays.
    fn finish(mut self) {
        self.message.set(Some(Message {
            text: t!("finished").into(),
            error: false,
        }));
    }

    pub fn dismiss_message(mut self) {
        self.message.set(None);
    }

    /// Returns whether any track has been queued.
    pub fn loaded(&self) -> bool {
        !self.playlist.read().is_empty()
    }

    /// Returns the active desktop track sequence id, for preview URLs.
    #[cfg(feature = "desktop")]
    pub fn active_seq(&self) -> u64 {
        (self.active_seq)()
    }

    /// Returns the video's native dimensions when a video stream is active.
    pub fn video_size(&self) -> Option<(u32, u32)> {
        #[cfg(feature = "web")]
        {
            self.video
                .read()
                .as_ref()
                .filter(|v| v.video_width() > 0)
                .map(|v| (v.video_width(), v.video_height()))
        }
        #[cfg(feature = "desktop")]
        {
            (self.video_size)()
        }
    }

    /// Opens a file picker; call it from a click or a key press.
    pub fn pick(self, pick: Pick) {
        #[cfg(feature = "web")]
        {
            let input = match pick {
                Pick::Files => self.pick_files,
                Pick::Folder => self.pick_folder,
            };
            if let Some(input) = input.peek().as_ref() {
                input.click();
            }
        }
        #[cfg(feature = "desktop")]
        self.pick_desktop(pick);
    }
}
