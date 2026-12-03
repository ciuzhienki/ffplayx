//! The visuals: which show, the layers that draw them, and (on web) the mix for the
//! picture-in-picture window.

use dioxus::prelude::*;
#[cfg(feature = "web")]
use web_sys::{HtmlCanvasElement, HtmlVideoElement};

use super::Player;
#[cfg(feature = "web")]
use super::describe_js;
use super::storage::{VISUALS_KEY, VISUALS_ON_VIDEOS_KEY};
#[cfg(feature = "web")]
use crate::i18n::t;
use crate::visual::{Visual, Visuals};
use crate::viz::{self, Bars, Rdft, Scale};

/// The highest sample rate the spectrum is drawn for. Audio at a higher rate, such as 96 kHz,
/// shows up to 24 kHz, as the octave above hearing would take half the picture.
const MAX_REFERENCE_RATE: u32 = 48_000;

impl Player {
    /// Returns the visuals that show now, bottom layer first: none while a video shows its
    /// picture.
    pub fn shown_visuals(&self) -> Vec<Visual> {
        if (self.has_picture)() && !(self.visuals_on_videos)() {
            return Vec::new();
        }
        self.visuals.read().shown.clone()
    }

    /// Returns [`Player::shown_visuals`] without subscribing to the signals.
    fn peek_shown_visuals(&self) -> Vec<Visual> {
        if *self.has_picture.peek() && !*self.visuals_on_videos.peek() {
            return Vec::new();
        }
        self.visuals.peek().shown.clone()
    }

    /// Returns whether the video's picture shows; with the visuals replacing it, the stage
    /// shows them, or black when none is chosen.
    pub fn picture_shown(&self) -> bool {
        (self.has_picture)() && !(self.visuals_on_videos)()
    }

    /// Returns the video element when it shows a picture.
    #[cfg(feature = "web")]
    fn shown_picture(&self) -> Option<HtmlVideoElement> {
        let shown = *self.has_picture.peek() && !*self.visuals_on_videos.peek();
        self.video.peek().clone().filter(|_| shown)
    }

    /// Adds layers for the visuals that show now and removes the others; layers that stay
    /// keep their pictures, except bars whose scale changed, which start over.
    #[cfg(feature = "web")]
    pub(super) fn sync_layers(mut self) {
        let scope = self.scope.peek();
        let Some(scope) = scope.as_ref() else {
            return;
        };
        scope.set_mix_picture(self.shown_picture());
        let chosen = self.peek_shown_visuals();
        let scale = self.visuals.peek().bars_scale;
        let height = screen_height();
        for visual in Visual::ALL {
            let rescaled = visual == Visual::Bars && *self.layer_scale.peek() != Some(scale);
            if !chosen.contains(&visual) {
                scope.remove_layer(visual.key());
                if visual == Visual::Bars {
                    self.layer_scale.set(None);
                }
            } else if rescaled || !scope.has_layer(visual.key()) {
                let canvas = self.canvases.peek().get(visual.index()).cloned().flatten();
                let Some(canvas) = canvas else {
                    self.warn(t!(
                        "{visual}: the page has no canvas for it",
                        visual = visual.name()
                    ));
                    continue;
                };
                let result = scope.set_layer(
                    visual.key(),
                    visual.index(),
                    canvas,
                    visualizer(visual, scale, height, *self.reference_rate.peek()),
                );
                match result {
                    Ok(()) if visual == Visual::Bars => self.layer_scale.set(Some(scale)),
                    Ok(()) => {}
                    Err(err) => self.warn(t!(
                        "cannot show {visual}: {reason}",
                        visual = visual.name(),
                        reason = describe_js(&err)
                    )),
                }
            }
        }
    }

    /// Updates the native engine's visualizer layers to match the chosen visuals.
    #[cfg(feature = "desktop")]
    pub(super) fn sync_layers(mut self) {
        let engine = self.engine.peek();
        let Some(engine) = engine.as_ref() else {
            return;
        };
        let chosen = self.peek_shown_visuals();
        let scale = self.visuals.peek().bars_scale;
        let height = engine.screen_height();
        for visual in Visual::ALL {
            let rescaled = visual == Visual::Bars && *self.layer_scale.peek() != Some(scale);
            if !chosen.contains(&visual) {
                engine.remove_layer(visual.key());
                if visual == Visual::Bars {
                    self.layer_scale.set(None);
                }
            } else if rescaled || !engine.has_layer(visual.key()) {
                engine.set_layer(
                    visual.key(),
                    visual.index(),
                    visualizer(visual, scale, height, *self.reference_rate.peek()),
                );
                if visual == Visual::Bars {
                    self.layer_scale.set(Some(scale));
                }
            }
        }
    }

    /// Draws the spectrum for the sample rate of the current entry, as FFplay draws a
    /// file at its own rate, whatever rate the audio output runs at; an entry whose rate is
    /// not known yet uses the output's.
    pub(super) fn sync_reference_rate(mut self) {
        let rate = self
            .playlist
            .peek()
            .current()
            .and_then(|e| e.meta())
            .and_then(|m| m.sample_rate)
            .filter(|&r| r > 0)
            .map(|r| r.min(MAX_REFERENCE_RATE) as f32);
        if *self.reference_rate.peek() == rate {
            return;
        }
        self.reference_rate.set(rate);
        #[cfg(feature = "web")]
        if let Some(scope) = self.scope.peek().as_ref() {
            scope.set_reference_rate(rate);
        }
        #[cfg(feature = "desktop")]
        if let Some(engine) = self.engine.peek().as_ref() {
            engine.set_reference_rate(rate);
        }
    }

    /// Sets the visuals and remembers them.
    fn set_visuals(mut self, visuals: Visuals) {
        self.save_item(VISUALS_KEY, &visuals.format());
        self.visuals.set(visuals);
        self.sync_layers();
    }

    /// Turns a visual on or off, or steps the bars through their scales; see
    /// [`Visuals::click`].
    pub fn click_visual(self, visual: Visual) {
        let next = self.visuals.peek().click(visual);
        self.set_visuals(next);
    }

    /// Lets videos show the visuals instead of their picture, or not, and remembers it.
    pub fn toggle_visuals_on_videos(mut self) {
        let on = !*self.visuals_on_videos.peek();
        self.save_item(VISUALS_ON_VIDEOS_KEY, if on { "on" } else { "off" });
        self.visuals_on_videos.set(on);
        self.sync_layers();
    }

    /// Draws the picture and the visuals into `canvas` until [`Player::stop_mix`].
    #[cfg(feature = "web")]
    pub fn mix_into(self, canvas: HtmlCanvasElement) -> Result<(), String> {
        let scope = self.scope.peek();
        let scope = scope.as_ref().ok_or(t!("no audio analysis yet"))?;
        let picture = self.shown_picture();
        scope
            .mix_into(canvas, picture)
            .map_err(|err| describe_js(&err))
    }

    #[cfg(feature = "web")]
    pub fn stop_mix(self) {
        let result = self.scope.peek().as_ref().map(|s| s.stop_mix());
        if let Some(Err(err)) = result {
            self.warn(t!(
                "cannot draw the visuals: {reason}",
                reason = describe_js(&err)
            ));
        }
    }
}

/// Creates the visualizer for `visual`; the bars spread frequencies by `bars_scale`.
///
/// The spectrum is analyzed as if at `reference_rate` (see [`Player::sync_reference_rate`])
/// and sized by the screen, as `ffplay -fs` sizes it, and the bars show that same analysis.
fn visualizer(
    visual: Visual,
    bars_scale: Scale,
    reference_height: Option<u32>,
    reference_rate: Option<f32>,
) -> Box<dyn viz::Visualizer + Send> {
    let mut visualizer: Box<dyn viz::Visualizer + Send> = match visual {
        Visual::Spectrogram => {
            let mut rdft = Rdft::new();
            rdft.set_reference_height(reference_height);
            Box::new(rdft)
        }
        Visual::Bars => Box::new(
            Bars::new()
                .with_reference_height(reference_height)
                .with_scale(bars_scale),
        ),
    };
    viz::Visualizer::set_reference_rate(visualizer.as_mut(), reference_rate);
    visualizer
}

/// Returns the screen height in CSS pixels, which matches the window `ffplay -fs` opens.
#[cfg(feature = "web")]
fn screen_height() -> Option<u32> {
    let height = web_sys::window()?.screen().ok()?.height().ok()?;
    u32::try_from(height).ok().filter(|&h| h > 0)
}
