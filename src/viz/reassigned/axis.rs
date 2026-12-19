//! Map bins to rows once for each window and logarithmic frequency axis.

use super::super::low_band::bass_share;
use super::super::spectrum::LOG_MIN_HZ;
use super::padding;

#[derive(PartialEq)]
struct Geometry {
    len: usize,
    rate: f64,
    bins: usize,
    height: u32,
    top: f64,
}

pub(super) struct Bin {
    pub index: usize,
    /// Where several bins share a row, divide their energy so noise stays as bright.
    pub share: f64,
    pub stride: f64,
    /// The original span when the phase cannot place the energy.
    pub fallback: Option<(f32, f32)>,
}

#[derive(Default)]
pub(super) struct Axis {
    geometry: Option<Geometry>,
    pub bottom: f64,
    pub hz_per_bin: f64,
    per_row: f64,
    rows: Vec<f64>,
    pub bins: Vec<Bin>,
}

impl Axis {
    pub fn update(&mut self, len: usize, rate: f64, bins: usize, height: u32, top: f64) -> bool {
        let geometry = Geometry {
            len,
            rate,
            bins,
            height,
            top,
        };
        if self.geometry.as_ref() == Some(&geometry) {
            return false;
        }
        self.geometry = Some(geometry);
        let bottom = LOG_MIN_HZ.min(top / 2.0);
        let per_row = (top / bottom).ln() / f64::from(height);
        let pad = padding(len);
        let hz_per_bin = rate / (len * pad) as f64;
        self.bottom = bottom;
        self.per_row = per_row;
        self.hz_per_bin = hz_per_bin;
        self.rows.clear();
        self.rows.extend(
            (0..=bins * pad + 1).map(|k| (k as f64 * hz_per_bin / bottom).ln() / per_row - 0.5),
        );

        // Where one row spans a whole bin or more, use the original bin for the group.
        let bins_per_row = len as f64 / rate * per_row;
        self.bins.clear();
        let mut k = 1;
        while k < bins * pad {
            let stride = if k % pad == 0 && k as f64 * per_row >= pad as f64 {
                pad
            } else {
                1
            };
            let half = stride as f64 / 2.0;
            let lo = ((k as f64 - half) * hz_per_bin).max(bottom);
            let hi = ((k as f64 + half) * hz_per_bin).min(top);
            let fallback = (hi > lo).then(|| {
                (
                    self.row_at(lo / hz_per_bin) as f32,
                    self.row_at(hi / hz_per_bin) as f32,
                )
            });
            self.bins.push(Bin {
                index: k,
                stride: stride as f64,
                share: (k as f64 * hz_per_bin * bins_per_row).max(1.0),
                fallback,
            });
            k += stride;
        }
        true
    }

    /// Interpolate between bins except at low frequencies where the log bends more steeply.
    pub fn row_at(&self, bin: f64) -> f64 {
        let k = bin as usize;
        match (self.rows.get(k), self.rows.get(k + 1)) {
            (Some(&a), Some(&b)) if bin >= 32.0 => a + (b - a) * (bin - k as f64),
            _ => (bin * self.hz_per_bin / self.bottom).ln() / self.per_row - 0.5,
        }
    }

    pub fn bass_weights(&self, height: u32) -> impl Iterator<Item = f32> + '_ {
        (0..height)
            .map(|y| bass_share(self.bottom * ((f64::from(y) + 0.5) * self.per_row).exp()))
            .take_while(|&mix| mix > 0.0)
    }
}
