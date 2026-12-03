//! One visualizer drawn on its own canvas.

use wasm_bindgen::{Clamped, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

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

/// How a layer's pixels go onto its canvas.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Blend {
    Opaque,
    /// Brightness becomes opacity.
    Overlay,
}

impl Layer {
    /// Matches the frame to the canvas size in CSS pixels; a hidden canvas gets an empty
    /// frame.
    ///
    /// FFplay draws in logical pixels and SDL scales the picture to a HiDPI screen with
    /// linear filtering, which softens single dark pixels. Drawing in CSS pixels and letting
    /// the browser scale the canvas gives the same look; device pixels show sharp specks.
    pub(super) fn fit(&mut self) {
        let shown = (
            self.canvas.client_width().max(0) as u32,
            self.canvas.client_height().max(0) as u32,
        );
        let (width, height) = if shown.0 == 0 || shown.1 == 0 {
            (0, 0)
        } else {
            shown
        };
        if (width, height) != (self.frame.width(), self.frame.height()) {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
            self.frame.resize(width, height);
            self.visualizer.reset();
        }
    }

    pub(super) fn restart(&mut self) {
        self.frame.resize(self.frame.width(), self.frame.height());
        self.visualizer.reset();
    }

    /// Uploads the changed regions with `blend` and returns whether there were any.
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
