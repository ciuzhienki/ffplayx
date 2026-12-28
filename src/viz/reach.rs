//! How far a picture reaches past full scale.

/// Peaks up to 1 dB past the edge stay there. A change of sample rate rounds the flat tops of a clipped master up by about as much, and making room for that would bring the flat tops into the picture.
const SLACK: f32 = 1.122;

/// From here on, sound counts as past the edge. A clipped wave lies flat at full scale, and drawn there it would trace a line along the edge.
const EDGE: f32 = 0.995;

/// Returns whether an amplitude is at the edge, which is 1, or past it.
pub(super) fn is_past(amplitude: f32) -> bool {
    amplitude.abs() >= EDGE
}

/// The most that a picture shrinks, 12 dB, so that one broken sample does not leave a tiny picture.
const MAX_PEAK: f32 = 4.0;

/// Fits peaks that run off the picture into it as the volume goes down.
///
/// The picture shows the sound before the volume, so that what fills it at full volume fills it at any. A lower volume shrinks it only as far as its highest peak so far needs, and sound that never passed the edge, not at all: a master clipped at full scale would else end in a flat line short of the edge.
pub(super) struct Reach {
    volume: f32,
    peak: f32,
}

impl Default for Reach {
    fn default() -> Self {
        Self {
            volume: 1.0,
            peak: 1.0,
        }
    }
}

impl Reach {
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
    }

    /// Notes a peak, 1 at the edge of the picture.
    pub fn note(&mut self, peak: f32) {
        if peak.is_finite() && peak > SLACK {
            self.peak = self.peak.max(peak.min(MAX_PEAK));
        }
    }

    /// Notes the highest sample of `channels`.
    pub fn note_samples(&mut self, channels: [&[f32]; 2]) {
        for channel in channels {
            let peak = channel
                .iter()
                .filter(|s| s.is_finite())
                .fold(0.0, |peak: f32, s| peak.max(s.abs()));
            self.note(peak);
        }
    }

    /// What to multiply amplitudes by.
    pub fn gain(&self) -> f32 {
        self.volume.max(self.peak.recip())
    }

    /// Forgets the peaks, for another sound.
    pub fn reset(&mut self) {
        self.peak = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lower_volume_shrinks_the_picture_only_as_far_as_its_peaks_need() {
        let mut reach = Reach::default();
        reach.set_volume(0.1);
        reach.note_samples([&[0.5, -1.0], &[f32::NAN]]);
        assert_eq!(reach.gain(), 1.0);
        reach.note(1.1);
        assert_eq!(reach.gain(), 1.0);
        reach.note(1.25);
        assert_eq!(reach.gain(), 0.8);
        reach.set_volume(0.9);
        assert_eq!(reach.gain(), 0.9);
        reach.set_volume(1.0);
        assert_eq!(reach.gain(), 1.0);
        reach.set_volume(0.0);
        reach.note(1e9);
        assert_eq!(reach.gain(), 0.25);
        reach.reset();
        assert_eq!(reach.gain(), 1.0);
    }
}
