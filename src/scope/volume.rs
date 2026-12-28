//! Undoes the volume of a media element, which browsers apply before Web Audio gets the samples.

/// How long a new volume may take to reach the samples, in milliseconds.
const LAG_MS: f64 = 60.0;

/// How long the longest window of samples is at most, in milliseconds, with room to spare.
const KEEP_MS: f64 = 2000.0;

/// Samples that share a factor.
const BLOCK: usize = 128;

/// The volumes of late, each with the time it was set, oldest first.
#[derive(Default)]
pub(super) struct Volumes(Vec<(f64, f32)>);

impl Volumes {
    pub fn note(&mut self, now: f64, volume: f32) {
        if self.0.last().is_none_or(|&(_, last)| last != volume) {
            self.0.push((now, volume));
        }
        // The last volume set before the window still holds at its start.
        let old = self.0.partition_point(|&(set, _)| set < now - KEEP_MS);
        self.0.drain(..old.saturating_sub(1));
    }

    /// The loudest volume that samples from `first` to `last` may have, as the picture had better dip than flash while a new one is on its way.
    fn loudest(&self, first: f64, last: f64) -> f32 {
        let end = self.0.partition_point(|&(set, _)| set <= last).max(1);
        let start = self.0.partition_point(|&(set, _)| set <= first - LAG_MS);
        self.0
            .iter()
            .take(end)
            .skip(start.saturating_sub(1))
            .fold(0.0, |loudest, &(_, volume)| loudest.max(volume))
    }

    /// Brings `samples`, the newest of which plays `now`, back to what they were before the volume. Nothing comes back from volume 0.
    pub fn undo(&self, now: f64, sample_rate: f32, samples: &mut [f32]) {
        if self.0.iter().all(|&(_, volume)| volume == 1.0) {
            return;
        }
        let ms = 1000.0 / f64::from(sample_rate.max(1.0));
        for (i, block) in samples.rchunks_mut(BLOCK).enumerate() {
            let last = now - (i * BLOCK) as f64 * ms;
            let volume = self.loudest(last - BLOCK as f64 * ms, last);
            if volume > 0.0 && volume != 1.0 {
                let gain = volume.recip();
                for s in block {
                    *s *= gain;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_come_back_as_they_were_before_each_volume_without_a_flash_between() {
        let mut volumes = Volumes::default();
        volumes.note(0.0, 1.0);
        let mut samples = [0.5; 300];
        volumes.undo(10.0, 1000.0, &mut samples);
        assert_eq!(samples, [0.5; 300]);

        // At 1 kHz a sample lasts a millisecond. The volume halves at 3000, and reaches the samples 40 ms later.
        volumes.note(3000.0, 0.5);
        let now = 3400.0;
        let mut samples: Vec<f32> = (0..1024)
            .map(|i| {
                if now - f64::from(1023 - i) < 3040.0 {
                    0.8
                } else {
                    0.4
                }
            })
            .collect();
        volumes.undo(now, 1000.0, &mut samples);
        assert!(samples.iter().all(|&s| s <= 0.8));
        assert_eq!((samples[0], samples[1023]), (0.8, 0.8));

        // Old volumes go, but for the one that holds.
        volumes.note(9000.0, 0.5);
        assert_eq!(volumes.0, [(3000.0, 0.5)]);
        volumes.note(9001.0, 0.0);
        let mut silent = [0.0; 200];
        volumes.undo(9500.0, 1000.0, &mut silent);
        assert_eq!(silent, [0.0; 200]);
    }
}
