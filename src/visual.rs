//! Visual modes for audio in two groups, over time and in place: one of each group at most, shown alone or one blended over the other; videos show them instead of their picture when the user asks.

use crate::i18n::t;

/// The two kinds of visual, each drawn on a canvas of its own: at most one of each shows, and one of each can show together, the visual over time below and the one in place above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Visuals that move on with time, a strip each period.
    OverTime,
    /// Visuals that redraw in place what sounds now.
    InPlace,
}

impl Group {
    /// Both groups, bottom canvas first.
    pub const ALL: [Self; 2] = [Self::OverTime, Self::InPlace];

    /// Returns the name used in CSS classes.
    pub fn key(self) -> &'static str {
        match self {
            Self::OverTime => "over-time",
            Self::InPlace => "in-place",
        }
    }

    /// Returns the name that the menu shows above the group.
    pub fn name(self) -> &'static str {
        match self {
            Self::OverTime => t!("Over time"),
            Self::InPlace => t!("In place"),
        }
    }

    /// Returns the position of the group's canvas from the bottom.
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visual {
    Spectrogram,
    Reassigned,
    Stereo,
    Chroma,
    Envelope,
    Bars,
    Persistence,
    Vectorscope,
    Waves,
}

impl Visual {
    /// All modes, by group, bottom group first.
    pub const ALL: [Self; 9] = [
        Self::Spectrogram,
        Self::Reassigned,
        Self::Stereo,
        Self::Chroma,
        Self::Envelope,
        Self::Bars,
        Self::Persistence,
        Self::Vectorscope,
        Self::Waves,
    ];

    /// Returns the name used in storage, layer keys, and CSS classes.
    pub fn key(self) -> &'static str {
        match self {
            Self::Spectrogram => "spectrogram",
            Self::Reassigned => "reassigned",
            Self::Stereo => "stereo",
            Self::Chroma => "chroma",
            Self::Envelope => "envelope",
            Self::Bars => "bars",
            Self::Persistence => "persistence",
            Self::Vectorscope => "vectorscope",
            Self::Waves => "waves",
        }
    }

    /// Returns the name that menus and notices show.
    pub fn name(self) -> &'static str {
        match self {
            Self::Spectrogram => t!("Spectrogram"),
            Self::Reassigned => t!("Reassigned spectrogram"),
            Self::Stereo => t!("Stereo field"),
            Self::Chroma => t!("Chromagram"),
            Self::Envelope => t!("Stereo envelope"),
            Self::Bars => t!("Bars"),
            Self::Persistence => t!("Persistence spectrum"),
            Self::Vectorscope => t!("Vectorscope"),
            Self::Waves => t!("Oscilloscope"),
        }
    }

    pub fn group(self) -> Group {
        match self {
            Self::Spectrogram | Self::Reassigned | Self::Stereo | Self::Chroma | Self::Envelope => {
                Group::OverTime
            }
            Self::Bars | Self::Persistence | Self::Vectorscope | Self::Waves => Group::InPlace,
        }
    }

    /// Returns the visual named `key`.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == key)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Visuals {
    /// At most one visual of each group, bottom group first.
    pub shown: Vec<Visual>,
}

impl Default for Visuals {
    /// The spectrogram alone, as `ffplay -showmode rdft` shows it.
    fn default() -> Self {
        Self {
            shown: vec![Visual::Spectrogram],
        }
    }
}

impl Visuals {
    /// Parses a comma-separated list of keys, ignoring unknown keys and every visual after the first of its group; an empty text means no visuals. An option after a colon, as in `bars:log`, which versions before 0.2 saved, is dropped.
    pub fn parse(text: &str) -> Self {
        let mut chosen: Vec<Visual> = Vec::new();
        for item in text.split(',') {
            let key = item.split_once(':').map_or(item, |(key, _)| key);
            let Some(visual) = Visual::from_key(key.trim()) else {
                continue;
            };
            if chosen.iter().all(|v| v.group() != visual.group()) {
                chosen.push(visual);
            }
        }
        let shown = Visual::ALL
            .into_iter()
            .filter(|v| chosen.contains(v))
            .collect();
        Self { shown }
    }

    pub fn format(&self) -> String {
        self.shown
            .iter()
            .map(|v| v.key())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Returns the visuals after a click on `visual`: a visual that is off turns on in place of the other of its group, and one that is on turns off.
    pub fn click(&self, visual: Visual) -> Self {
        let on = self.shown.contains(&visual);
        let shown = Visual::ALL
            .into_iter()
            .filter(|&v| {
                if v == visual {
                    !on
                } else {
                    self.shown.contains(&v) && v.group() != visual.group()
                }
            })
            .collect();
        Self { shown }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_in_layer_order() {
        let visuals = Visuals::parse("bars, spectrogram,bogus");
        assert_eq!(visuals.shown, [Visual::Spectrogram, Visual::Bars]);
        assert_eq!(visuals.format(), "spectrogram,bars");
        assert_eq!(Visuals::parse("").shown, []);
        let none = Visuals { shown: Vec::new() };
        assert_eq!(Visuals::parse(&none.format()), none);
        let new = Visuals::parse("persistence,reassigned");
        assert_eq!(new.shown, [Visual::Reassigned, Visual::Persistence]);
        assert_eq!(Visuals::parse(&new.format()), new);
        let pair = Visuals::parse("vectorscope,spectrogram");
        assert_eq!(pair.shown, [Visual::Spectrogram, Visual::Vectorscope]);
        assert_eq!(Visuals::parse(&pair.format()), pair);
        assert_eq!(
            Visuals::parse("spectrogram,bars:log").shown,
            [Visual::Spectrogram, Visual::Bars]
        );
    }

    #[test]
    fn a_group_shows_its_first_visual_only() {
        let visuals = Visuals::parse("reassigned,spectrogram,persistence,bars");
        assert_eq!(visuals.shown, [Visual::Reassigned, Visual::Persistence]);
        assert_eq!(
            Visuals::parse("bars,persistence").shown,
            [Visual::Bars],
            "{:?}",
            Group::ALL.map(Group::key)
        );
        for visual in Visual::ALL {
            assert_eq!(Visual::from_key(visual.key()), Some(visual));
        }
    }

    #[test]
    fn clicks_turn_a_visual_on_and_off() {
        let start = Visuals::default();
        let mut visuals = start.clone();
        let mut seen = Vec::new();
        for _ in 0..3 {
            visuals = visuals.click(Visual::Bars);
            seen.push(visuals.shown.contains(&Visual::Bars));
        }
        assert_eq!(seen, [true, false, true]);
        assert_eq!(visuals.shown, [Visual::Spectrogram, Visual::Bars]);
        assert_eq!(visuals.click(Visual::Spectrogram).shown, [Visual::Bars]);
        assert_eq!(start.click(Visual::Spectrogram).shown, []);
    }

    #[test]
    fn a_click_takes_the_place_of_the_other_visual_of_its_group() {
        let both = Visuals::parse("spectrogram,bars");
        let swapped = both.click(Visual::Reassigned).click(Visual::Persistence);
        assert_eq!(swapped.shown, [Visual::Reassigned, Visual::Persistence]);
        assert_eq!(
            swapped.click(Visual::Persistence).shown,
            [Visual::Reassigned]
        );
        let back = swapped.click(Visual::Bars);
        assert_eq!(back.shown, [Visual::Reassigned, Visual::Bars]);
        assert_eq!(back.click(Visual::Reassigned).shown, [Visual::Bars]);
    }
}
