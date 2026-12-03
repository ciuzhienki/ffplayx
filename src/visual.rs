//! Visual modes for audio, shown alone or blended together; videos show them instead of
//! their picture when the user asks.

use crate::i18n::t;
use crate::viz::Scale;

/// A visual mode; each one draws on its own layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visual {
    Spectrogram,
    Bars,
}

impl Visual {
    /// All modes, bottom layer first.
    pub const ALL: [Self; 2] = [Self::Spectrogram, Self::Bars];

    /// Returns the name used in storage, layer keys, and CSS classes.
    pub fn key(self) -> &'static str {
        match self {
            Self::Spectrogram => "spectrogram",
            Self::Bars => "bars",
        }
    }

    /// Returns the name that menus and notices show.
    pub fn name(self) -> &'static str {
        match self {
            Self::Spectrogram => t!("Spectrogram"),
            Self::Bars => t!("Bars"),
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// The visuals the user chose, bottom layer first, and the frequency scale of the bars.
#[derive(Clone, Debug, PartialEq)]
pub struct Visuals {
    pub shown: Vec<Visual>,
    pub bars_scale: Scale,
}

impl Default for Visuals {
    /// The spectrogram alone, as `ffplay -showmode rdft` shows it.
    fn default() -> Self {
        Self {
            shown: vec![Visual::Spectrogram],
            bars_scale: Scale::Linear,
        }
    }
}

impl Visuals {
    /// Parses a comma-separated list of keys into layer order, ignoring unknown keys; an
    /// empty text means no visuals. `bars:log` is the bars on a log scale.
    pub fn parse(text: &str) -> Self {
        let mut bars_scale = Scale::Linear;
        let keys: Vec<&str> = text
            .split(',')
            .map(|key| {
                let (key, option) = key.trim().split_once(':').unwrap_or((key.trim(), ""));
                if key == Visual::Bars.key() && option == scale_key(Scale::Log) {
                    bars_scale = Scale::Log;
                }
                key
            })
            .collect();
        let shown = Visual::ALL
            .into_iter()
            .filter(|v| keys.contains(&v.key()))
            .collect();
        Self { shown, bars_scale }
    }

    /// Formats the visuals as [`Visuals::parse`] reads them.
    pub fn format(&self) -> String {
        self.shown
            .iter()
            .map(|&v| match (v, self.bars_scale) {
                (Visual::Bars, Scale::Log) => format!("{}:{}", v.key(), scale_key(Scale::Log)),
                _ => v.key().to_string(),
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Returns the visuals after a click on `visual`: the spectrogram turns on or off, and
    /// the bars step from off to linear to log and off again. Bars turned off go back to
    /// linear, so the `v` key also brings them back linear.
    pub fn click(&self, visual: Visual) -> Self {
        let on = self.shown.contains(&visual);
        let mut next = self.clone();
        let keep = match visual {
            Visual::Spectrogram => !on,
            Visual::Bars if on && self.bars_scale == Scale::Linear => {
                next.bars_scale = Scale::Log;
                true
            }
            Visual::Bars => {
                next.bars_scale = Scale::Linear;
                !on
            }
        };
        next.shown = Visual::ALL
            .into_iter()
            .filter(|&v| {
                if v == visual {
                    keep
                } else {
                    self.shown.contains(&v)
                }
            })
            .collect();
        next
    }
}

/// Returns the name of a frequency scale in storage.
pub fn scale_key(scale: Scale) -> &'static str {
    match scale {
        Scale::Linear => "linear",
        Scale::Log => "log",
    }
}

/// Returns the name of a frequency scale that menus and notices show.
pub fn scale_name(scale: Scale) -> &'static str {
    match scale {
        Scale::Linear => t!("linear"),
        Scale::Log => t!("log"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_in_layer_order() {
        let visuals = Visuals::parse("bars:log, spectrogram,bogus");
        assert_eq!(visuals.shown, [Visual::Spectrogram, Visual::Bars]);
        assert_eq!(visuals.bars_scale, Scale::Log);
        assert_eq!(visuals.format(), "spectrogram,bars:log");
        assert_eq!(Visuals::parse("bars").bars_scale, Scale::Linear);
        assert_eq!(Visuals::parse("").shown, []);
        let none = Visuals {
            shown: Vec::new(),
            bars_scale: Scale::Linear,
        };
        assert_eq!(Visuals::parse(&none.format()), none);
    }

    #[test]
    fn clicks_turn_the_spectrogram_on_and_off_and_step_the_bars_through_their_scales() {
        let start = Visuals::default();
        let mut visuals = start.clone();
        let mut seen = Vec::new();
        for _ in 0..4 {
            visuals = visuals.click(Visual::Bars);
            seen.push((visuals.shown.contains(&Visual::Bars), visuals.bars_scale));
        }
        assert_eq!(
            seen,
            [
                (true, Scale::Linear),
                (true, Scale::Log),
                (false, Scale::Linear),
                (true, Scale::Linear)
            ]
        );
        assert_eq!(visuals.shown, [Visual::Spectrogram, Visual::Bars]);
        assert_eq!(visuals.click(Visual::Spectrogram).shown, [Visual::Bars]);
        assert_eq!(start.click(Visual::Spectrogram).shown, []);
    }
}
