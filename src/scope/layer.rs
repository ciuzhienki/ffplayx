//! One visualizer drawn on its own canvas.

use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{
    CanvasGradient, CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, ImageData,
    Window,
};

use crate::viz::Blend;

/// The height of a peak marker in rows, as [`Bars`](crate::viz::Bars) draws it.
const CAP_ROWS: f64 = 2.0;

/// What the page keeps with a layer of [`crate::viz::Stage`]: its canvas, and what it needs to draw on it.
pub(super) struct Canvas {
    pub(super) canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
    /// The bytes of the rectangle that is uploaded.
    scratch: Vec<u8>,
    gradients: Option<Gradients>,
}

pub(super) type Layer = crate::viz::Layer<Canvas>;

impl Canvas {
    pub(super) fn new(canvas: HtmlCanvasElement, context: CanvasRenderingContext2d) -> Self {
        Self {
            canvas,
            context,
            scratch: Vec::new(),
            gradients: None,
        }
    }
}

/// The ramps of brightness from the bottom of the canvas to its top, one a color of bar, for a canvas `height` pixels tall.
struct Gradients {
    height: u32,
    blend: Blend,
    both: CanvasGradient,
    left: CanvasGradient,
    right: CanvasGradient,
}

/// Matches the layer to its canvas, the size that it has on the page in CSS pixels, or the smaller size that the visualizer draws for it, which the canvas stretches; a hidden canvas gets none.
///
/// FFplay draws in logical pixels and SDL scales the picture to a HiDPI screen with linear filtering, which softens single dark pixels. Drawing in CSS pixels and letting the browser scale the canvas gives the same look; device pixels show sharp specks.
///
/// Returns whether the size changed, which restarts the layer.
pub(super) fn fit(layer: &mut Layer) -> bool {
    let canvas = &layer.target.canvas;
    let shown = (
        canvas.client_width().max(0) as u32,
        canvas.client_height().max(0) as u32,
    );
    if !layer.fit(shown.0, shown.1) {
        return false;
    }
    let (width, height) = layer.size();
    layer.target.canvas.set_width(width);
    layer.target.canvas.set_height(height);
    true
}

/// Shows what changed in the layer since the last time, as it is joined to the layers below by `blend`.
pub(super) fn present(layer: &mut Layer, blend: Blend) -> Result<(), JsValue> {
    let update = layer.update(blend);
    if update.is_empty() {
        return Ok(());
    }
    let (width, height) = layer.size();
    if width == 0 || height == 0 {
        return Ok(());
    }
    let (w, h) = (f64::from(width), f64::from(height));
    if layer.draws_bars() {
        return paint_bars(layer, blend, (w, h));
    }
    let ctx = &layer.target.context;
    if update.clear {
        clear(ctx, blend, (w, h));
    }
    for &rect in &update.rects {
        let pixels = if blend == Blend::Opaque
            && let Some(bytes) = layer.frame.contiguous(rect)
        {
            bytes
        } else {
            blend.copy_rect(&layer.frame, rect, &mut layer.target.scratch);
            &layer.target.scratch
        };
        let image =
            ImageData::new_with_u8_clamped_array_and_sh(Clamped(pixels), rect.width, rect.height)?;
        ctx.put_image_data(&image, f64::from(rect.x), f64::from(rect.y))?;
    }
    Ok(())
}

/// Makes the canvas black, or, over another, clear.
fn clear(ctx: &CanvasRenderingContext2d, blend: Blend, (w, h): (f64, f64)) {
    match blend {
        Blend::Opaque => {
            ctx.set_fill_style_str("#000");
            ctx.fill_rect(0.0, 0.0, w, h);
        }
        Blend::Overlay => ctx.clear_rect(0.0, 0.0, w, h),
    }
}

/// Paints the bars over a black or clear canvas, from ramps that stretch over its whole height, so that every row of a bar is as bright as it is high, whatever the bar: a few rectangles a bar, and no pixels to upload.
fn paint_bars(layer: &mut Layer, blend: Blend, (w, h): (f64, f64)) -> Result<(), JsValue> {
    let height = layer.size().1;
    let target = &mut layer.target;
    let ctx = &target.context;
    let ramps = match &mut target.gradients {
        Some(g) if g.height == height && g.blend == blend => g,
        slot => slot.insert(Gradients::new(ctx, height, blend)?),
    };
    clear(ctx, blend, (w, h));
    let top = |rows: u16| h - f64::from(rows).min(h);
    // Where both channels reach.
    ctx.set_fill_style_canvas_gradient(&ramps.both);
    for bar in &layer.bars {
        let shared = bar.left_height.min(bar.right_height);
        if shared > 0 {
            ctx.fill_rect(
                f64::from(bar.x),
                top(shared),
                f64::from(bar.width),
                h - top(shared),
            );
        }
    }
    // Above it, where only one does.
    for (ramp, left) in [(&ramps.left, true), (&ramps.right, false)] {
        ctx.set_fill_style_canvas_gradient(ramp);
        for bar in &layer.bars {
            let (own, other) = if left {
                (bar.left_height, bar.right_height)
            } else {
                (bar.right_height, bar.left_height)
            };
            if own > other {
                ctx.fill_rect(
                    f64::from(bar.x),
                    top(own),
                    f64::from(bar.width),
                    top(other) - top(own),
                );
            }
        }
    }
    // The peak markers, each in its own color, set again only where it changes.
    let mut last = None;
    for bar in &layer.bars {
        if bar.cap_row == 0 {
            continue;
        }
        let bottom = top(bar.cap_row);
        let [r, g, b] = bar.cap_rgb;
        if blend == Blend::Overlay && r.max(g).max(b) == 0 {
            continue;
        }
        if last != Some(bar.cap_rgb) {
            last = Some(bar.cap_rgb);
            ctx.set_fill_style_str(&cap_style(bar.cap_rgb, blend));
        }
        let start = (bottom - CAP_ROWS).max(0.0);
        ctx.fill_rect(
            f64::from(bar.x),
            start,
            f64::from(bar.width),
            bottom - start,
        );
    }
    Ok(())
}

impl Gradients {
    /// Returns the ramps for a canvas `height` tall: black at the bottom to the full color at the top, or the full color from clear to opaque, for a layer over another. The color of a bar of one channel is the one [`brightness_to_alpha`] gives it.
    fn new(ctx: &CanvasRenderingContext2d, height: u32, blend: Blend) -> Result<Self, JsValue> {
        let make = |[r, g, b]: [u8; 3]| -> Result<CanvasGradient, JsValue> {
            let ramp = ctx.create_linear_gradient(0.0, f64::from(height), 0.0, 0.0);
            match blend {
                Blend::Opaque => {
                    ramp.add_color_stop(0.0, "rgb(0,0,0)")?;
                    ramp.add_color_stop(1.0, &format!("rgb({r},{g},{b})"))?;
                }
                Blend::Overlay => {
                    ramp.add_color_stop(0.0, &format!("rgba({r},{g},{b},0)"))?;
                    ramp.add_color_stop(1.0, &format!("rgba({r},{g},{b},1)"))?;
                }
            }
            Ok(ramp)
        };
        Ok(Self {
            height,
            blend,
            both: make([255, 255, 255])?,
            left: make([255, 0, 128])?,
            right: make([0, 255, 128])?,
        })
    }
}

/// Returns the fill of a peak marker of `rgb`: as it is, or, over another layer, as bright as opaque as its brightest channel, which [`brightness_to_alpha`] does for pixels.
fn cap_style([r, g, b]: [u8; 3], blend: Blend) -> String {
    match blend {
        Blend::Opaque => format!("rgb({r},{g},{b})"),
        Blend::Overlay => {
            let max = u16::from(r.max(g).max(b)).max(1);
            let norm = |c: u8| (u16::from(c) * 255 + max / 2) / max;
            format!(
                "rgba({},{},{},{})",
                norm(r),
                norm(g),
                norm(b),
                f64::from(max) / 255.0
            )
        }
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
        for layer in layers.iter().filter(|l| l.size().0 > 0) {
            self.context
                .draw_image_with_html_canvas_element_and_dw_and_dh(
                    &layer.target.canvas,
                    0.0,
                    0.0,
                    w,
                    h,
                )?;
        }
        Ok(())
    }
}
