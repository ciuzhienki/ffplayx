//! The parts of FFplayx that do not need `dioxus`: the visualizers ([`viz`]), the browser
//! glue that taps a media element and draws them (`scope`, `web` feature), and the native
//! FFmpeg playback engine (`engine`, `desktop` feature).

#[cfg(feature = "desktop")]
pub mod engine;
pub mod noted;
#[cfg(feature = "web")]
pub mod scope;
pub mod viz;
