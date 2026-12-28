//! Joins the sound on both sides of a pause.
//!
//! Web Audio goes on while the media is paused, and fills the analysers with silence. Its sound stops and goes on at the same sample, so without that silence the picture continues as if there had been no pause.
//!
//! Where the rate of the media is not that of the context, the browser converts the sound, and its filter rings at both edges of the pause. The filter is linear, so the two ends, overlapped by its length and added up, give the sound that it would have made without the pause.

/// The longest that the media may play on without a sound before that counts as silence of its own, in seconds.
const PATIENCE: f64 = 0.1;

/// Zeros in a row that count as the pause: a block of Web Audio.
const BLOCK: usize = 128;

/// The most samples that the ringing of a rate converter covers.
const RINGING: usize = 96;

/// How many samples around that are smoothed with it.
const SMOOTH: usize = 8;

/// How many times to look for the end of the sound after a pause, one a frame.
const LOOKS: u8 = 30;

/// How far the clock of the audio context may be off the samples of the analysers, in samples.
const DRIFT: usize = 4096;

#[derive(Default)]
pub(super) struct Joint {
    /// The sound up to the pause.
    kept: [Vec<f32>; 2],
    /// How many samples at its end overlap the sound after the pause.
    overlap: usize,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    /// No pause is near.
    #[default]
    Playing,
    /// The media is paused, and its last sound may be on its way, for as many looks more.
    Ending(u8),
    Paused,
    /// Waits for the first sound since the media was at this time.
    Waiting(f64),
    /// The sound goes on since this frame of the audio context.
    Joined(u64),
}

impl Joint {
    /// Whether the sound stopped, and none came since.
    pub fn is_waiting(&self) -> bool {
        !matches!(self.stage, Stage::Playing | Stage::Joined(_))
    }

    /// Whether to look for the end of the sound on the next frame.
    pub fn is_ending(&self) -> bool {
        matches!(self.stage, Stage::Ending(_))
    }

    /// Keeps the newest sound, as [`Joint::join`] left it, at a pause.
    pub fn pause(&mut self, left: &[f32], right: &[f32]) {
        let quiet = quiet_end(left, right);
        let end = left.len().min(right.len()) - quiet;
        self.kept = [left, right].map(|channel| channel.iter().take(end).copied().collect());
        let looks = match self.stage {
            Stage::Ending(looks) => looks,
            _ => LOOKS,
        };
        self.stage = if quiet >= BLOCK || looks == 0 {
            Stage::Paused
        } else {
            Stage::Ending(looks - 1)
        };
    }

    /// Looks for the first sound after the pause in the newest samples, at `frame` of the audio context and `time` of the media. Returns how many samples of it there are, or `None` while there are none.
    pub fn hear(&mut self, frame: u64, time: f64, left: &[f32], right: &[f32]) -> Option<usize> {
        let since = match self.stage {
            Stage::Waiting(since) => since,
            _ => time,
        };
        self.stage = Stage::Waiting(since);
        let len = left.len().min(right.len());
        if quiet_end(left, right) >= BLOCK {
            // A track may be silent here, or the media muted. A seek may have moved the time either way.
            if (time - since).abs() > PATIENCE {
                self.reset();
                return Some(0);
            }
            return None;
        }
        let Some(start) = starts(left, right).last().filter(|&start| start >= BLOCK) else {
            self.reset();
            return Some(0);
        };
        let heard = len - start;
        if heard < 2 * BLOCK {
            // Too little to find how the two ends overlap.
            return None;
        }
        self.overlap = self.find_overlap([left, right].map(|channel| channel.split_at(start).1));
        self.stage = Stage::Joined(frame.saturating_sub(heard as u64));
        Some(heard)
    }

    /// Puts the sound before the pause in place of the silence, in samples read at `frame` of the audio context.
    pub fn join(&mut self, frame: u64, left: &mut [f32], right: &mut [f32]) {
        let Stage::Joined(since) = self.stage else {
            return;
        };
        let len = left.len().min(right.len());
        let heard = frame.saturating_sub(since) as usize;
        if heard >= len + DRIFT {
            // The widest window that a visual reads is over it soon too, but another may still want more.
            if heard >= self.kept[0].len() + DRIFT {
                self.reset();
            }
            return;
        }
        let expected = len.saturating_sub(heard);
        let Some((_, start)) = starts(left, right)
            .map(|start| (start.abs_diff(expected), start))
            .filter(|&(off, _)| off <= DRIFT)
            .min()
        else {
            return;
        };
        self.stage = Stage::Joined(frame.saturating_sub((len - start) as u64));
        for (channel, kept) in [left, right].into_iter().zip(&self.kept) {
            if let Some(before) = channel.get_mut(..start) {
                before.fill(0.0);
            }
            if let Some(before) = channel.get_mut(..start + self.overlap) {
                for (slot, &sample) in before.iter_mut().rev().zip(kept.iter().rev()) {
                    *slot += sample;
                }
            }
            if self.overlap > 0 {
                let from = start.saturating_sub(SMOOTH);
                let to = (start + self.overlap + SMOOTH).min(len);
                smooth(channel.get_mut(from..to).unwrap_or_default());
            }
        }
    }

    /// Returns the overlap at which the sound goes on most smoothly from what was kept to `next`.
    fn find_overlap(&self, next: [&[f32]; 2]) -> usize {
        let roughness = |overlap: usize| -> f32 {
            let channels = self.kept.iter().zip(next);
            channels
                .map(|(kept, next)| {
                    let at = |i: usize| {
                        let before = (kept.len() + i).checked_sub(2 * RINGING);
                        let before = before.and_then(|i| kept.get(i));
                        let after = (i + overlap).checked_sub(2 * RINGING);
                        let after = after.and_then(|i| next.get(i));
                        before.unwrap_or(&0.0) + after.unwrap_or(&0.0)
                    };
                    (1..4 * RINGING - overlap)
                        .map(|i| (at(i - 1) - 2.0 * at(i) + at(i + 1)).powi(2))
                        .sum::<f32>()
                })
                .sum()
        };
        (0..=RINGING)
            .min_by(|&a, &b| roughness(a).total_cmp(&roughness(b)))
            .unwrap_or(0)
    }

    /// Forgets the sound before the pause, as another follows it.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Takes out what is left of the ringing, close to the highest frequency, as the two ends may lie a fraction of a sample apart.
fn smooth(samples: &mut [f32]) {
    let mut before = samples.first().copied().unwrap_or(0.0);
    for i in 1..samples.len().saturating_sub(1) {
        if let Some([_, now, after]) = samples.get_mut(i - 1..i + 2) {
            let mean = 0.25 * before + 0.5 * *now + 0.25 * *after;
            before = std::mem::replace(now, mean);
        }
    }
}

fn quiet_end(left: &[f32], right: &[f32]) -> usize {
    let pairs = left.iter().rev().zip(right.iter().rev());
    pairs.take_while(|&(&l, &r)| l == 0.0 && r == 0.0).count()
}

/// Where sound follows a block of silence or more, of which the samples may hold only the end.
fn starts<'a>(left: &'a [f32], right: &'a [f32]) -> impl Iterator<Item = usize> + 'a {
    let mut quiet = BLOCK - 1;
    left.iter()
        .zip(right)
        .enumerate()
        .filter_map(move |(i, (&l, &r))| {
            if l == 0.0 && r == 0.0 {
                quiet += 1;
                return None;
            }
            (std::mem::take(&mut quiet) >= BLOCK).then_some(i)
        })
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{PI, TAU};

    use super::*;

    const LEN: usize = 1024;

    /// What the analysers hold at `frame`: a ramp that tells each sample, which pauses for `pause` frames after 5000.
    fn heard_at(frame: usize, pause: usize) -> Vec<f32> {
        (frame - LEN..frame)
            .map(|at| match at {
                ..5000 => at as f32,
                _ if at < 5000 + pause => 0.0,
                _ => (at - pause) as f32,
            })
            .collect()
    }

    fn ramp_to(end: usize) -> Vec<f32> {
        (end - LEN..end).map(|at| at as f32).collect()
    }

    #[test]
    fn the_sound_goes_on_after_a_pause_as_if_there_had_been_none() {
        for pause in [300, 100_000] {
            let mut joint = Joint::default();
            // The page notices the pause before the last sound is there.
            joint.pause(&heard_at(4990, pause), &heard_at(4990, pause));
            assert!(joint.is_ending());
            let now = heard_at(5200, pause);
            joint.pause(&now, &now);
            assert!(joint.is_waiting() && !joint.is_ending());
            let quiet = heard_at(5000 + pause, pause);
            assert_eq!(joint.hear(5000, 1.0, &quiet, &quiet), None);
            let frame = 5000 + pause + 300;
            let now = heard_at(frame, pause);
            // The clock of the context is a block off.
            assert_eq!(joint.hear(frame as u64 + 128, 1.0, &now, &now), Some(300));
            assert!(!joint.is_waiting());
            for more in [300, 500, 900, 1023, 1500, 9000] {
                let frame = 5000 + pause + more;
                let (mut left, mut right) = (heard_at(frame, pause), heard_at(frame, pause));
                joint.join(frame as u64, &mut left, &mut right);
                assert!(left == ramp_to(5000 + more), "{more} after {pause}");
                assert!(left == right);
            }
            assert_eq!(joint.stage, Stage::Playing);
        }
    }

    #[test]
    fn the_ringing_of_a_rate_converter_at_both_ends_adds_up_to_the_sound() {
        const TAPS: usize = 61;
        let middle = TAPS as f32 / 2.0 - 0.5;
        let filter: Vec<f32> = (0..TAPS)
            .map(|i| {
                let x = (i as f32 - middle) * 0.9;
                let sinc = if x == 0.0 {
                    1.0
                } else {
                    (x * PI).sin() / (x * PI)
                };
                0.9 * sinc * (0.5 + 0.5 * ((i as f32 - middle) / (middle + 1.0) * PI).cos())
            })
            .collect();
        // Music that stops at one of its samples and goes on with the next, with zeros around each part.
        let music = |at: usize| {
            let t = at as f32 / 48_000.0;
            0.5 * (TAU * 440.0 * t).sin() + 0.2 * (TAU * 3100.0 * t).cos()
        };
        let filtered = |sound: &dyn Fn(usize) -> f32, len: usize| -> Vec<f32> {
            (0..len)
                .map(|i| {
                    filter
                        .iter()
                        .enumerate()
                        .map(|(j, f)| f * sound(i + j))
                        .sum()
                })
                .collect()
        };
        let whole = filtered(&music, 2048);
        let first = filtered(&|i| if i < 1000 { music(i) } else { 0.0 }, 2048);
        let second = filtered(&|i| if i < 1000 { 0.0 } else { music(i) }, 2048);
        let mut joint = Joint::default();
        joint.pause(&first, &first);
        let paused = [vec![0.0; 1500], second].concat();
        assert_eq!(joint.hear(9000, 0.0, &paused, &paused), Some(2048 - 940));
        assert_eq!(joint.overlap, TAPS - 1);
        let (mut left, mut right) = (paused.clone(), paused);
        joint.join(9000, &mut left, &mut right);
        for (i, (a, b)) in left[1500..].iter().zip(&whole).enumerate() {
            // Smoothing takes a little off the high tone.
            assert!((a - b).abs() < 0.01, "{i}: {a} {b}");
        }
    }

    #[test]
    fn silence_of_the_track_itself_is_drawn_once_the_media_plays_on() {
        let mut joint = Joint::default();
        let sound = [0.5; LEN];
        let silence = [0.0; LEN];
        joint.pause(&sound, &sound);
        assert_eq!(joint.hear(0, 3.0, &silence, &silence), None);
        // A media that waits for data does not move on.
        assert_eq!(joint.hear(90_000, 3.0, &silence, &silence), None);
        assert_eq!(joint.hear(96_000, 3.2, &silence, &silence), Some(0));
        let (mut left, mut right) = (silence, silence);
        joint.join(96_000, &mut left, &mut right);
        assert_eq!((left, right), (silence, silence));
    }
}
