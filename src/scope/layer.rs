//! One visualizer drawn on its own canvas.

use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, ImageData, Window};

use crate::viz::{Frame, Visualizer, brightness_to_alpha};

pub(super) struct Layer {
    pub(super) key: String,
    pub(super) order: usize,
    pub(super) canvas: HtmlCanvasElement,
    pub(super) context: CanvasRenderingContext2d,
    pub(super) visualizer: Box<dyn Visualizer>,
    pub(super) frame: Frame,
    pub(super) scratch: Vec<u8>,
    /// The blend the canvas pixels were uploaded with; `None` before the first upload.
    pub(super) blend: Option<Blend>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Blend {
    Opaque,
    /// Brightness becomes opacity.
    Overlay,
}

impl Layer {
    /// Matches the frame to the canvas size in CSS pixels, or the smaller size that the visualizer draws for it, which the canvas stretches; a hidden canvas gets an empty frame.
    ///
    /// FFplay draws in logical pixels and SDL scales the picture to a HiDPI screen with linear filtering, which softens single dark pixels. Drawing in CSS pixels and letting the browser scale the canvas gives the same look; device pixels show sharp specks.
    ///
    /// Returns whether the size changed, which restarts the visualizer.
    pub(super) fn fit(&mut self) -> bool {
        let shown = (
            self.canvas.client_width().max(0) as u32,
            self.canvas.client_height().max(0) as u32,
        );
        let (width, height) = if shown.0 == 0 || shown.1 == 0 {
            (0, 0)
        } else {
            self.visualizer.frame_size(shown.0, shown.1)
        };
        if (width, height) == (self.frame.width(), self.frame.height()) {
            return false;
        }
        self.canvas.set_width(width);
        self.canvas.set_height(height);
        self.frame.resize(width, height);
        self.visualizer.reset();
        true
    }

    pub(super) fn restart(&mut self) {
        self.frame.resize(self.frame.width(), self.frame.height());
        self.visualizer.reset();
    }

    pub(super) fn present(&mut self, blend: Blend) -> Result<bool, JsValue> {
        // A layer whose blend changed must upload all of its pixels again.
        if self.blend.replace(blend) != Some(blend) {
            self.frame.mark(self.frame.bounds());
        }
        let dirty = self.frame.take_dirty();
        for &rect in &dirty {
            self.frame.copy_rect(rect, &mut self.scratch);
            if blend == Blend::Overlay {
                brightness_to_alpha(&mut self.scratch);
            }
            let image = ImageData::new_with_u8_clamped_array_and_sh(
                Clamped(&self.scratch),
                rect.width,
                rect.height,
            )?;
            self.context
                .put_image_data(&image, f64::from(rect.x), f64::from(rect.y))?;
        }
        Ok(!dirty.is_empty())
    }
}

/// Returns the 2D context of `canvas`.
///
/// A canvas of another window fails `instanceof` checks against this window's classes, so the context is not checked.
pub(super) fn context_2d(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, JsValue> {
    Ok(canvas
        .get_context("2d")?
        .ok_or_else(|| JsValue::from_str("canvas has no 2d context"))?
        .unchecked_into())
}

/// A canvas that receives a picture or all layers blended over it, such as picture-in-picture.
pub(super) struct Mix {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
    pub(super) picture: Option<HtmlVideoElement>,
    pub(super) window: Option<Window>,
}

impl Mix {
    pub(super) fn new(
        canvas: HtmlCanvasElement,
        picture: Option<HtmlVideoElement>,
    ) -> Result<Self, JsValue> {
        let context = context_2d(&canvas)?;
        let window = canvas
            .owner_document()
            .and_then(|d| d.default_view())
            .map(|w| w.unchecked_into::<Window>());
        Ok(Self {
            canvas,
            context,
            picture,
            window,
        })
    }

    pub(super) fn compose(&self, layers: &[Layer]) -> Result<(), JsValue> {
        let (w, h) = (
            f64::from(self.canvas.width()),
            f64::from(self.canvas.height()),
        );
        self.context.set_fill_style_str("#000");
        self.context.fill_rect(0.0, 0.0, w, h);
        if let Some(video) = &self.picture {
            let (vw, vh) = (
                f64::from(video.video_width()),
                f64::from(video.video_height()),
            );
            if vw > 0.0 && vh > 0.0 {
                let scale = (w / vw).min(h / vh);
                let (dw, dh) = (vw * scale, vh * scale);
                self.context
                    .draw_image_with_html_video_element_and_dw_and_dh(
                        video,
                        (w - dw) / 2.0,
                        (h - dh) / 2.0,
                        dw,
                        dh,
                    )?;
            }
            return Ok(());
        }
        for layer in layers.iter().filter(|l| l.frame.width() > 0) {
            self.context
                .draw_image_with_html_canvas_element_and_dw_and_dh(&layer.canvas, 0.0, 0.0, w, h)?;
        }
        Ok(())
    }
}
