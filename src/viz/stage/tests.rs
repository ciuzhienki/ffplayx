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

#[test]
fn catch_up_takes_each_layers_newest_samples_from_a_larger_window() {
    struct WindowEdges(u32);
    impl Visualizer for WindowEdges {
        fn window_len(&self, width: u32, _: u32, _: f32) -> usize {
            width as usize
        }

        fn draw(&mut self, samples: Samples<'_>, _: f64, frame: &mut Frame) {
            assert_eq!(samples.left.len(), frame.width() as usize);
            frame.set(
                self.0,
                0,
                [
                    samples.left[0] as u8,
                    samples.right.last().copied().unwrap() as u8,
                    0,
                ],
            );
            self.0 += 1;
        }

        fn reset(&mut self) {}
    }

    let mut stage = Stage::default();
    for width in [3, 5] {
        let mut layer = Layer::new(&width.to_string(), 0, Box::new(WindowEdges(0)), ());
        layer.fit(width, 1);
        stage.set_layer(layer);
    }
    stage.step(0.06, 100.0, |len, left, right| {
        assert_eq!(len, 9);
        left.extend((0..16).map(|i| i as f32));
        right.extend((16..32).map(|i| i as f32));
    });
    for layer in stage.layers {
        let width = layer.frame.width() as u8;
        for x in 0..3 {
            let end = 12 + x as u8 * 2;
            assert_eq!(layer.frame.get(x, 0), [end - width, end + 15, 0]);
        }
    }
}

#[test]
fn catching_up_matches_four_presentations_and_uploads_only_the_final_trace() {
    use crate::viz::{Chroma, Envelope, Persistence, Rdft, Reassigned, Stereo, Vectorscope, Waves};

    fn setup() -> Stage<()> {
        let mut stage = Stage::default();
        stage.set_layer(Layer::new("columns", 0, Box::new(Rdft::new()), ()));
        stage.set_layer(Layer::new("glow", 1, Box::new(Persistence::new()), ()));
        stage.set_layer(Layer::new("trace", 2, Box::new(Vectorscope::new()), ()));
        stage.set_layer(Layer::new("waves", 3, Box::new(Waves::new()), ()));
        stage.set_layer(Layer::new("stereo", 4, Box::new(Stereo::new()), ()));
        stage.set_layer(Layer::new("chroma", 5, Box::new(Chroma::new()), ()));
        stage.set_layer(Layer::new("reassigned", 6, Box::new(Reassigned::new()), ()));
        stage.set_layer(Layer::new("envelope", 7, Box::new(Envelope::new()), ()));
        stage.fit(|layer| layer.fit(129, 73));
        stage
    }
    let advance = |stage: &mut Stage<()>, end: usize, steps: u32| {
        stage.step(0.02 * f64::from(steps), 48000.0, |len, l, r| {
            l.clear();
            r.clear();
            for i in end - len..end {
                l.push((i as f32 * 0.07).sin() * 0.3);
                r.push((i as f32 * 0.11).sin() * 0.35);
            }
        });
    };
    let (mut batch, mut single) = (setup(), setup());
    for start in [24000, 27840, 31680, 35520] {
        advance(&mut batch, start + 4 * 960, 4);
        for i in 1..=4 {
            advance(&mut single, start + i * 960, 1);
        }
        for (a, b) in batch.layers.iter_mut().zip(&mut single.layers) {
            assert!(a.frame.pixels() == b.frame.pixels(), "{}", a.key);
            let update = a.update(Blend::Opaque);
            if a.key == "reassigned" && start > 24000 {
                // Four steps still need only one upload each for full columns and bass corrections.
                assert_eq!(update.rects.len(), 2, "{:?}", update.rects);
                assert!(update.rects[0].height > update.rects[1].height);
            } else {
                assert_eq!(update.rects.len(), 1, "{}", a.key);
            }
            if a.key == "columns" {
                assert_eq!(update.rects[0].width, 4);
            }
            b.update(Blend::Opaque);
        }
    }
}

/// How many rows at the top stay dark for a tone that peaks at `peak`, played at `volume`.
fn dark_rows(mut visual: Box<dyn Visualizer + Send>, peak: f32, volume: f32) -> usize {
    let mut frame = Frame::new(201, 201);
    let tone: Vec<f32> = (0..16_384)
        .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin() * peak)
        .collect();
    let samples = Samples {
        left: &tone,
        right: &tone,
        sample_rate: 48_000.0,
    };
    visual.set_volume(volume);
    // A spectrum learns its peak in the first step, whose glow fades in the next ones.
    for _ in 0..20 {
        visual.draw(samples, 0.5, &mut frame);
    }
    (0..201)
        .take_while(|&y| (0..201).all(|x| frame.get(x, y) == [0; 3]))
        .count()
}

#[test]
fn a_lower_volume_brings_peaks_past_the_edge_into_the_picture_and_leaves_no_margin() {
    use crate::viz::{Bars, Envelope, Persistence, Vectorscope, Waves};

    let amplitudes: [fn() -> Box<dyn Visualizer + Send>; 3] = [
        || Box::new(Envelope::new()),
        || Box::new(Vectorscope::new()),
        || Box::new(Waves::new()),
    ];
    for create in amplitudes {
        // Sound within full scale looks the same at every volume, and fills the picture.
        for volume in [1.0, 0.5, 0.0] {
            assert!(dark_rows(create(), 1.0, volume) <= 1);
            assert!(dark_rows(create(), 1.25, volume) <= 1);
        }
        assert_eq!(dark_rows(create(), 0.5, 1.0), dark_rows(create(), 0.5, 0.2));
    }
    let spectra: [fn() -> Box<dyn Visualizer + Send>; 2] =
        [|| Box::new(Bars::new()), || Box::new(Persistence::new())];
    for create in spectra {
        // A quiet tone stays as it is. One past the top comes down to it and no further.
        assert_eq!(dark_rows(create(), 0.1, 1.0), dark_rows(create(), 0.1, 0.2));
        assert!(dark_rows(create(), 0.1, 1.0) > 5);
        assert!(dark_rows(create(), 3.9, 0.01) <= 5);
    }
}

#[test]
fn a_master_clipped_at_full_scale_reaches_the_edge_at_every_volume() {
    use crate::viz::clipped::clipped_master;
    use crate::viz::{Envelope, Vectorscope, Waves};

    let rate = 8000.0;
    let [left, right] = clipped_master(rate, 6.0);
    let flat = right
        .windows(3)
        .filter(|w| w.iter().all(|s| s.abs() == 1.0));
    assert!(flat.count() > 100);

    let visuals: [fn() -> Box<dyn Visualizer + Send>; 3] = [
        || Box::new(Envelope::new()),
        || Box::new(Vectorscope::new()),
        || Box::new(Waves::new()),
    ];
    for create in visuals {
        let [full, half, none] = [1.0, 0.5, 0.0].map(|volume| {
            let mut visual = create();
            visual.set_volume(volume);
            let mut frame = Frame::new(320, 201);
            let mut reached = false;
            // The loudest two seconds, in steps of 20 ms.
            for end in (16_000..32_000).step_by(160) {
                let samples = Samples {
                    left: &left[..end],
                    right: &right[..end],
                    sample_rate: rate,
                };
                visual.draw(samples, 0.02, &mut frame);
                reached |= (0..320).any(|x| frame.get(x, 200) != [0; 3]);
            }
            assert!(reached, "at volume {volume}");
            frame.pixels().to_vec()
        });
        assert!(full == half && full == none);
    }
}

#[test]
fn a_clipped_master_draws_no_line_along_the_edge() {
    use crate::viz::clipped::clipped_master;
    use crate::viz::{Vectorscope, Waves};

    let rate = 48_000.0;
    let [left, right] = clipped_master(rate, 2.0);
    let visuals: [Box<dyn Visualizer + Send>; 2] =
        [Box::new(Vectorscope::new()), Box::new(Waves::new())];
    for mut visual in visuals {
        let mut frame = Frame::new(320, 201);
        for end in (36_000..60_000).step_by(960) {
            let samples = Samples {
                left: &left[..end],
                right: &right[..end],
                sample_rate: rate,
            };
            // Without the glow of the sweeps before.
            visual.reset();
            visual.draw(samples, 0.02, &mut frame);
            let lit = |x: u32, y: u32| frame.get(x, y).into_iter().max().unwrap() > 128;
            // The sides of the vectorscope lie 100 columns from the middle.
            let along = [
                longest((0..320).map(|x| lit(x, 0))),
                longest((0..320).map(|x| lit(x, 200))),
                longest((0..201).map(|y| lit(59, y))),
                longest((0..201).map(|y| lit(260, y))),
            ];
            assert!(along[..2].iter().all(|&run| run < 16), "{along:?} at {end}");
            if visual.window_len(320, 201, rate) < 1000 {
                assert!(along[2..].iter().all(|&run| run < 16), "{along:?} at {end}");
            }
        }
    }
}

fn longest(lit: impl Iterator<Item = bool>) -> usize {
    let mut run = 0;
    lit.map(|lit| {
        run = if lit { run + 1 } else { 0 };
        run
    })
    .max()
    .unwrap_or(0)
}
