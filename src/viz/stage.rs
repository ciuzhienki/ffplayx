//! The layers of visuals and how they step, the same for the desktop player and the page: each layer's size, restart, and what changed since it was shown; the table of layers; and, for each column that is due, the audio read once and the layers drawn from it, as after a stall step by step. What differs is left to each target: where the audio comes from, and how a changed layer reaches the screen.

use super::{BarSlice, Blend, Cadence, CatchUp, Frame, LayerStats, Rect, Samples, Visualizer};

/// What changed in a layer since the target last showed it.
#[derive(Debug, Default, PartialEq)]
pub struct Update {
    /// The layer started over, so that what the target shows of it is cleared first: to black below, or to nothing above.
    pub clear: bool,
    /// For a layer of bars, the bars are to be shown again, all of them; see [`Layer::bars`].
    pub repaint: bool,
    /// For a layer of pixels, where its frame changed, which the target copies as the layer's [`Blend`] shows them.
    pub rects: Vec<Rect>,
}

impl Update {
    /// Returns whether the target has nothing to show.
    pub fn is_empty(&self) -> bool {
        !self.clear && !self.repaint && self.rects.is_empty()
    }
}

/// One visualizer, the size it draws for, and what it drew since the target showed it. `T` is what the target keeps with a layer, such as its canvas.
pub struct Layer<T> {
    pub key: String,
    /// The position from the bottom.
    pub order: usize,
    pub target: T,
    visualizer: Box<dyn Visualizer + Send>,
    size: (u32, u32),
    /// Samples wanted by this layer for each step of the current draw.
    window: usize,
    /// The pixels of a visual that draws them; empty for bars.
    pub frame: Frame,
    /// The lit bars of a visual that draws bars, as rectangles rather than pixels: a spectrum of hundreds of bars changes in as many places a frame, and a target that shows each place on its own is slowed by it.
    pub bars: Vec<BarSlice>,
    draws_bars: bool,
    bars_changed: bool,
    blend: Option<Blend>,
    needs_clear: bool,
}

impl<T> Layer<T> {
    pub fn new(key: &str, order: usize, visualizer: Box<dyn Visualizer + Send>, target: T) -> Self {
        Self {
            key: key.to_string(),
            order,
            target,
            draws_bars: visualizer.draws_bars(),
            visualizer,
            size: (0, 0),
            window: 0,
            frame: Frame::default(),
            bars: Vec::new(),
            bars_changed: false,
            blend: None,
            needs_clear: true,
        }
    }

    /// The size the visual draws for, in pixels.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Returns whether the layer draws bars, which [`Layer::bars`] holds, rather than pixels, which [`Layer::frame`] holds.
    pub fn draws_bars(&self) -> bool {
        self.draws_bars
    }

    /// Matches the layer to a canvas of `width` by `height` pixels, at the size the visualizer draws for it, which the canvas stretches; a canvas without area gets none. Returns whether the size changed, which restarts the layer.
    pub fn fit(&mut self, width: u32, height: u32) -> bool {
        let size = if width == 0 || height == 0 {
            (0, 0)
        } else {
            self.visualizer.frame_size(width, height)
        };
        if size == self.size {
            return false;
        }
        self.size = size;
        self.restart();
        true
    }

    /// Starts the picture over, black, which the target is told by [`Update::clear`].
    pub fn restart(&mut self) {
        if self.draws_bars {
            self.bars.clear();
            self.bars_changed = false;
        } else {
            // The target clears its own, so that a whole black frame is not copied to it.
            self.frame.resize(self.size.0, self.size.1);
            self.frame.take_dirty();
        }
        self.visualizer.reset();
        self.needs_clear = true;
    }

    /// Draws the latest audio, `advance` seconds after the last draw.
    pub fn draw(&mut self, samples: Samples<'_>, advance: f64) {
        let (width, height) = self.size;
        if self.draws_bars {
            let changed =
                self.visualizer
                    .draw_bars(width, height, samples, advance, &mut self.bars);
            self.bars_changed |= changed == Some(true);
        } else {
            self.visualizer.draw(samples, advance, &mut self.frame);
        }
    }

    /// Returns what the target is to show now, as `blend` joins the layer to the others, and takes it from the layer. A layer whose blend changed shows all of itself again.
    pub fn update(&mut self, blend: Blend) -> Update {
        let blend_changed = self.blend.replace(blend) != Some(blend);
        let clear = std::mem::take(&mut self.needs_clear);
        if self.draws_bars {
            let repaint = std::mem::take(&mut self.bars_changed) || blend_changed;
            return Update {
                clear,
                repaint,
                rects: Vec::new(),
            };
        }
        if blend_changed && !clear && self.frame.width() > 0 && self.frame.height() > 0 {
            self.frame.mark(self.frame.bounds());
        }
        // Consecutive spectrogram steps may repaint many of the same columns.
        // Join touching spans before either backend copies the final pixels.
        let mut rects = self.frame.take_dirty();
        // Full columns and bass corrections alternate when a redraw catches up.
        if rects.len() > 2 {
            rects.sort_unstable_by_key(|r| (r.y, r.height, r.x));
        }
        rects.dedup_by(|next, prev| {
            if prev.y == next.y
                && prev.height == next.height
                && prev.x <= next.x + next.width
                && next.x <= prev.x + prev.width
            {
                *prev = prev.union(*next);
                true
            } else {
                false
            }
        });
        Update {
            clear,
            repaint: false,
            rects,
        }
    }
}

/// The layers of one screen, from the bottom, and the beat that they step by.
pub struct Stage<T> {
    pub layers: Vec<Layer<T>>,
    pub cadence: Cadence,
    volume: f32,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl<T> Default for Stage<T> {
    fn default() -> Self {
        Self {
            layers: Vec::new(),
            cadence: Cadence::default(),
            volume: 1.0,
            left: Vec::new(),
            right: Vec::new(),
        }
    }
}

impl<T> Stage<T> {
    /// Adds `layer`, or replaces the one with its key, which is returned. Other layers keep their pictures.
    pub fn set_layer(&mut self, mut layer: Layer<T>) -> Option<Layer<T>> {
        layer.visualizer.set_period(self.cadence.period());
        layer.visualizer.set_volume(self.volume);
        let old = match self.layers.iter_mut().find(|l| l.key == layer.key) {
            Some(existing) => Some(std::mem::replace(existing, layer)),
            None => {
                self.layers.push(layer);
                None
            }
        };
        self.layers.sort_by_key(|l| l.order);
        self.cadence.reset();
        old
    }

    pub fn remove_layer(&mut self, key: &str) -> Option<Layer<T>> {
        let at = self.layers.iter().position(|l| l.key == key)?;
        Some(self.layers.remove(at))
    }

    pub fn has_layer(&self, key: &str) -> bool {
        self.layers.iter().any(|l| l.key == key)
    }

    /// Starts every layer over, and the beat with them.
    pub fn restart(&mut self) {
        for layer in &mut self.layers {
            layer.restart();
        }
        self.cadence.reset();
    }

    /// Send the current picture again after a canvas missed updates. Preserve the timeline and paused pictures, and start timing from the next frame.
    pub(crate) fn repaint(&mut self) {
        for layer in &mut self.layers {
            layer.blend = None;
        }
        self.cadence.reset();
    }

    pub fn set_reference_height(&mut self, height: Option<u32>) {
        for layer in &mut self.layers {
            layer.visualizer.set_reference_height(height);
        }
    }

    /// Draws the spectrum of every layer for `rate`; `None` uses the rate of the audio.
    pub fn set_reference_rate(&mut self, rate: Option<f32>) {
        for layer in &mut self.layers {
            layer.visualizer.set_reference_rate(rate);
        }
    }

    /// Tells every layer the volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32) {
        if self.volume == volume {
            return;
        }
        self.volume = volume;
        for layer in &mut self.layers {
            layer.visualizer.set_volume(volume);
        }
    }

    /// Locks the columns to the frames of a display of `frame` seconds, if it is known, and tells the layers of a new column.
    pub fn lock(&mut self, frame: Option<f64>) {
        if self.cadence.lock(frame) {
            let period = self.cadence.period();
            for layer in &mut self.layers {
                layer.visualizer.set_period(period);
            }
        }
    }

    /// Fits each layer by `fit`, which returns whether it restarted that layer. A restarted visualizer waits a whole period, so that the beat must not run ahead of it.
    pub fn fit(&mut self, mut fit: impl FnMut(&mut Layer<T>) -> bool) {
        let mut restarted = false;
        for layer in &mut self.layers {
            restarted |= fit(layer);
        }
        if restarted {
            self.cadence.reset();
        }
    }

    /// Takes `elapsed` seconds on the beat, and, if a column is due, steps every layer by it. `read` fills the two buffers with the newest samples of each channel, oldest first. Extra samples at the front are ignored, so a tap may return a whole power-of-two window. Returns whether the layers stepped.
    pub fn step(
        &mut self,
        elapsed: f64,
        sample_rate: f32,
        read: impl FnOnce(usize, &mut Vec<f32>, &mut Vec<f32>),
    ) -> bool {
        if self.layers.is_empty() {
            return false;
        }
        let Some(columns) = self.cadence.advance(elapsed) else {
            return false;
        };
        let mut longest = 0;
        for layer in &mut self.layers {
            layer.window = layer
                .visualizer
                .window_len(layer.size.0, layer.size.1, sample_rate);
            longest = longest.max(layer.window);
        }
        let plan = CatchUp::new(columns, self.cadence.period(), sample_rate);
        read(plan.read_len(longest), &mut self.left, &mut self.right);
        let (left, right) = (&self.left, &self.right);
        for (end, advance) in plan.steps(left.len()) {
            for layer in &mut self.layers {
                let start = end.saturating_sub(layer.window);
                let (Some(left), Some(right)) = (left.get(start..end), right.get(start..end))
                else {
                    continue;
                };
                let samples = Samples {
                    left,
                    right,
                    sample_rate,
                };
                if end < self.left.len() && !layer.draws_bars {
                    layer
                        .visualizer
                        .draw_intermediate(samples, advance, &mut layer.frame);
                } else {
                    layer.draw(samples, advance);
                }
            }
        }
        true
    }

    pub fn layer_stats(&self, sample_rate: f32) -> Vec<LayerStats> {
        self.layers
            .iter()
            .map(|l| LayerStats {
                key: l.key.clone(),
                width: l.size.0,
                height: l.size.1,
                window: l.visualizer.window_len(l.size.0, l.size.1, sample_rate),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
