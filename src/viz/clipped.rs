//! Made-up music that is mastered too loud, for tests: a string-like chord that swells for half of its length into hard clipping, the right channel more than the left, and sinks back. Runs of samples lie flat at full scale, which a visual must not show as a line short of its edge.

use std::f32::consts::{PI, TAU};

/// The notes of the chord, in Hz: A minor from A1 to E5.
const NOTES: [f32; 7] = [55.0, 110.0, 164.81, 220.0, 329.63, 440.0, 659.26];

/// Returns `seconds` of the left and right channel at `sample_rate`.
pub fn clipped_master(sample_rate: f32, seconds: f32) -> [Vec<f32>; 2] {
    let len = (sample_rate * seconds) as usize;
    [(0.0, 1.7), (1.3, 2.4)].map(|(phase, drive)| {
        (0..len)
            .map(|i| {
                let t = i as f32 / sample_rate;
                let swell = (PI * t / seconds).sin().powi(2);
                let mut sum = 0.0;
                for (n, &hz) in NOTES.iter().enumerate() {
                    let n = n as f32;
                    // Each note comes and goes on its own, with a vibrato of a few cents.
                    let bow = 0.6 + 0.4 * (TAU * (0.23 + 0.07 * n) * t + n + phase).sin();
                    let angle = TAU * hz * t + 0.8 * (TAU * 5.3 * t + n).sin() + phase * n;
                    for harmonic in 1..=5_u8 {
                        let h = f32::from(harmonic);
                        sum += bow * (h * angle).sin() / (h * (1.0 + 0.5 * n));
                    }
                }
                (sum * (0.05 + swell) * drive * 0.45).clamp(-1.0, 1.0)
            })
            .collect()
    })
}
