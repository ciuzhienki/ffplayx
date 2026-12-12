use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// Marks one column of its frame each time it draws.
struct Pixels {
    draws: Arc<AtomicUsize>,
}

impl Visualizer for Pixels {
    fn window_len(&self, _width: u32, _height: u32, _sample_rate: f32) -> usize {
        100
    }

    fn draw(&mut self, _samples: Samples<'_>, _elapsed: f64, frame: &mut Frame) {
        self.draws.fetch_add(1, Ordering::Relaxed);
        frame.mark(Rect {
            x: 0,
            y: 0,
            width: 1,
            height: frame.height(),
        });
    }

    fn reset(&mut self) {}
}

/// Lights one bar the first time it draws.
struct OneBar {
    lit: bool,
}

impl Visualizer for OneBar {
    fn window_len(&self, _width: u32, _height: u32, _sample_rate: f32) -> usize {
        50
    }

    fn draw(&mut self, _samples: Samples<'_>, _elapsed: f64, _frame: &mut Frame) {}

    fn draws_bars(&self) -> bool {
        true
    }

    fn draw_bars(
        &mut self,
        _width: u32,
        _height: u32,
        _samples: Samples<'_>,
        _elapsed: f64,
        out: &mut Vec<BarSlice>,
    ) -> Option<bool> {
        if self.lit {
            return Some(false);
        }
        self.lit = true;
        out.push(BarSlice {
            x: 0,
            width: 3,
            left_height: 5,
            right_height: 2,
            cap_row: 0,
            cap_rgb: [0; 3],
        });
        Some(true)
    }

    fn reset(&mut self) {
        self.lit = false;
    }
}

fn pixels(key: &str, order: usize) -> (Layer<()>, Arc<AtomicUsize>) {
    let draws = Arc::new(AtomicUsize::new(0));
    let visualizer = Box::new(Pixels {
        draws: draws.clone(),
    });
    (Layer::new(key, order, visualizer, ()), draws)
}

fn bars(key: &str, order: usize) -> Layer<()> {
    Layer::new(key, order, Box::new(OneBar { lit: false }), ())
}

fn tone(_len: usize, left: &mut Vec<f32>, right: &mut Vec<f32>) {
    left.clear();
    right.clear();
}

#[test]
fn a_new_layer_clears_once_and_a_restart_clears_again_without_a_black_frame() {
    let (mut layer, _) = pixels("a", 0);
    assert!(layer.fit(40, 20));
    assert!(!layer.fit(40, 20));
    assert_eq!(layer.size(), (40, 20));
    let first = layer.update(Blend::Opaque);
    assert!(first.clear && first.rects.is_empty());
    assert!(layer.update(Blend::Opaque).is_empty());

    layer.restart();
    let again = layer.update(Blend::Opaque);
    assert!(again.clear, "a restart clears the picture");
    assert!(
        again.rects.is_empty(),
        "the target clears, so no black frame"
    );
}

#[test]
fn a_canvas_without_area_gets_no_picture() {
    let (mut layer, _) = pixels("a", 0);
    assert!(layer.fit(40, 20));
    assert!(layer.fit(0, 20));
    assert_eq!(layer.size(), (0, 0));
}

#[test]
fn a_layer_whose_blend_changes_shows_all_of_itself_again() {
    let (mut layer, _) = pixels("a", 1);
    layer.fit(8, 4);
    layer.update(Blend::Opaque);
    layer.draw(
        Samples {
            left: &[],
            right: &[],
            sample_rate: 48_000.0,
        },
        0.02,
    );
    let drawn = layer.update(Blend::Opaque);
    assert_eq!(drawn.rects.len(), 1);
    assert_eq!(drawn.rects[0].width, 1);

    let overlaid = layer.update(Blend::Overlay);
    assert_eq!(overlaid.rects, [layer.frame.bounds()]);
    assert!(layer.update(Blend::Overlay).is_empty());

    let mut bars = bars("b", 1);
    bars.fit(8, 4);
    bars.update(Blend::Opaque);
    assert!(!bars.update(Blend::Opaque).repaint);
    assert!(bars.update(Blend::Overlay).repaint);
}

#[test]
fn bars_repaint_when_they_change_and_not_otherwise() {
    let mut layer = bars("b", 0);
    assert!(layer.draws_bars());
    layer.fit(30, 10);
    layer.update(Blend::Opaque);
    let samples = Samples {
        left: &[],
        right: &[],
        sample_rate: 48_000.0,
    };
    layer.draw(samples, 0.02);
    assert_eq!(layer.bars.len(), 1);
    let update = layer.update(Blend::Opaque);
    assert!(update.repaint && !update.clear && update.rects.is_empty());
    layer.draw(samples, 0.02);
    assert!(layer.update(Blend::Opaque).is_empty());

    // A restart drops the bars and clears.
    layer.restart();
    assert!(layer.bars.is_empty());
    let cleared = layer.update(Blend::Opaque);
    assert!(cleared.clear && !cleared.repaint);
}

#[test]
fn layers_are_kept_in_order_and_replaced_by_key() {
    let mut stage = Stage::default();
    assert!(stage.set_layer(pixels("top", 1).0).is_none());
    assert!(stage.set_layer(pixels("bottom", 0).0).is_none());
    let keys: Vec<_> = stage.layers.iter().map(|l| l.key.as_str()).collect();
    assert_eq!(keys, ["bottom", "top"]);
    assert!(stage.has_layer("top"));
    assert!(stage.set_layer(bars("top", 1)).is_some());
    assert!(
        stage
            .layers
            .iter()
            .any(|l| l.key == "top" && l.draws_bars())
    );
    assert!(stage.remove_layer("top").is_some());
    assert!(stage.remove_layer("top").is_none());
    assert_eq!(stage.layers.len(), 1);
}

#[test]
fn a_column_reads_the_audio_once_and_steps_every_layer_by_it() {
    let mut stage = Stage::default();
    let (layer, draws) = pixels("a", 0);
    stage.set_layer(layer);
    stage.set_layer(bars("b", 1));
    stage.fit(|l| l.fit(30, 10));

    // Not yet due: the audio is not read.
    let mut reads = 0;
    assert!(!stage.step(0.005, 48_000.0, |_, _, _| reads += 1));
    assert_eq!((reads, draws.load(Ordering::Relaxed)), (0, 0));

    let mut asked = 0;
    let stepped = stage.step(0.02, 48_000.0, |len, left, right| {
        asked = len;
        left.resize(len, 0.0);
        right.resize(len, 0.0);
    });
    assert!(stepped);
    // The longer window of the two, for one column.
    assert_eq!(asked, 100);
    assert_eq!(draws.load(Ordering::Relaxed), 1);
    assert!(stage.layers.iter().any(|l| !l.bars.is_empty()));

    // After a stall, each column of the catch-up steps on its own, from older audio.
    assert!(stage.step(0.06, 48_000.0, |len, left, right| {
        assert_eq!(len, 100 + 2 * 960);
        left.resize(len, 0.0);
        right.resize(len, 0.0);
    }));
    assert_eq!(draws.load(Ordering::Relaxed), 4);
    assert!(!stage.step(0.0, 48_000.0, tone));
    assert_eq!(stage.layer_stats(48_000.0).len(), 2);
}

#[test]
fn a_layer_that_restarts_on_a_new_size_holds_the_beat_back() {
    let mut stage = Stage::default();
    stage.set_layer(pixels("a", 0).0);
    stage.fit(|l| l.fit(30, 10));
    assert!(stage.step(0.03, 48_000.0, tone));
    // The beat carries what is left of a column over, until a layer restarts.
    assert!(!stage.step(0.005, 48_000.0, tone));
    stage.fit(|l| l.fit(31, 10));
    assert!(
        !stage.step(0.015, 48_000.0, tone),
        "a whole period is waited"
    );
}
