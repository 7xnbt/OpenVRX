//! How notifications appear.

use std::path::PathBuf;

use openvrx_brand::theme::Tone;
use serde::{Deserialize, Serialize};

/// Which notifications are shown.  Errors always are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    /// Also devices that connect and settings that were saved.
    Everything,
    /// Warnings and errors.
    #[default]
    Warnings,
    /// Errors only.
    Errors,
}

impl NoticeLevel {
    pub const ALL: [NoticeLevel; 3] = [NoticeLevel::Everything, NoticeLevel::Warnings, NoticeLevel::Errors];

    pub fn label(self) -> &'static str {
        match self {
            NoticeLevel::Everything => "Everything",
            NoticeLevel::Warnings => "Warnings",
            NoticeLevel::Errors => "Errors only",
        }
    }

    /// Whether a notification of this tone is shown.
    pub fn shows(self, tone: Tone) -> bool {
        match tone {
            Tone::Bad => true,
            Tone::Warn => self != NoticeLevel::Errors,
            _ => self == NoticeLevel::Everything,
        }
    }
}

/// Where notifications appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoticePlace {
    /// Stacked on the status window.
    #[default]
    StatusWindow,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl NoticePlace {
    pub const ALL: [NoticePlace; 5] =
        [NoticePlace::StatusWindow, NoticePlace::TopLeft, NoticePlace::TopRight, NoticePlace::BottomLeft, NoticePlace::BottomRight];

    pub fn label(self) -> &'static str {
        match self {
            NoticePlace::StatusWindow => "Status window",
            NoticePlace::TopLeft => "Top left",
            NoticePlace::TopRight => "Top right",
            NoticePlace::BottomLeft => "Bottom left",
            NoticePlace::BottomRight => "Bottom right",
        }
    }
}

/// Which notifications make a sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSound {
    #[default]
    Off,
    /// Warnings and errors.
    Problems,
    All,
}

impl NoticeSound {
    pub const ALL: [NoticeSound; 3] = [NoticeSound::Off, NoticeSound::Problems, NoticeSound::All];

    pub fn label(self) -> &'static str {
        match self {
            NoticeSound::Off => "None",
            NoticeSound::Problems => "Problems",
            NoticeSound::All => "All",
        }
    }

    /// Whether a notification of this tone makes a sound.
    pub fn plays(self, tone: Tone) -> bool {
        match self {
            NoticeSound::Off => false,
            NoticeSound::Problems => matches!(tone, Tone::Warn | Tone::Bad),
            NoticeSound::All => true,
        }
    }
}

/// How notifications appear.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notices {
    /// Which ones.
    pub level: NoticeLevel,
    /// Where.
    pub place: NoticePlace,
    /// How long, in seconds.  Errors stay longer, see [`Notices::duration`].
    pub seconds: f32,
    /// How many at once.
    pub most: u8,
    /// Which ones make a sound.
    pub sound: NoticeSound,
    /// A `.wav` file to play instead of Windows' sounds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_file: Option<PathBuf>,
}

impl Default for Notices {
    fn default() -> Self {
        Notices { level: NoticeLevel::default(), place: NoticePlace::StatusWindow, seconds: 5.0, most: 3, sound: NoticeSound::Off, sound_file: None }
    }
}

impl Notices {
    pub const SECONDS: std::ops::RangeInclusive<f32> = 2.0..=30.0;
    pub const MOST: std::ops::RangeInclusive<u8> = 1..=6;

    /// Keep the numbers in their ranges.
    pub fn sanitize(&mut self) {
        self.seconds =
            if self.seconds.is_finite() { self.seconds.clamp(*Self::SECONDS.start(), *Self::SECONDS.end()) } else { Notices::default().seconds };
        self.most = self.most.clamp(*Self::MOST.start(), *Self::MOST.end());
    }

    /// How long a notification stays, in seconds.  There is more to read in
    /// an error.
    pub fn duration(&self, tone: Tone) -> f64 {
        self.seconds as f64 + if tone == Tone::Bad { 4.0 } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_shown_at_every_level() {
        let shown = |level: NoticeLevel| [Tone::Ok, Tone::Info, Tone::Warn, Tone::Bad].map(|tone| level.shows(tone));
        assert_eq!(shown(NoticeLevel::Everything), [true, true, true, true]);
        assert_eq!(shown(NoticeLevel::Warnings), [false, false, true, true]);
        assert_eq!(shown(NoticeLevel::Errors), [false, false, false, true]);
        assert!(Notices::default().duration(Tone::Bad) > Notices::default().duration(Tone::Ok));
    }

    #[test]
    fn warnings_and_errors_are_shown_unless_the_user_chooses_otherwise() {
        assert_eq!((NoticeLevel::default(), Notices::default().level), (NoticeLevel::Warnings, NoticeLevel::Warnings));
        let notices: Notices = toml::from_str("seconds = 6.0").unwrap();
        assert_eq!(notices.level, NoticeLevel::Warnings, "a file without a level gets the default");
        let chosen: Notices = toml::from_str("level = \"everything\"").unwrap();
        assert_eq!(chosen.level, NoticeLevel::Everything, "a level chosen before stays");
    }

    #[test]
    fn sounds_are_for_problems_or_everything_or_nothing() {
        let heard = |sound: NoticeSound| [Tone::Ok, Tone::Warn, Tone::Bad].map(|tone| sound.plays(tone));
        assert_eq!(heard(NoticeSound::Off), [false, false, false]);
        assert_eq!(heard(NoticeSound::Problems), [false, true, true]);
        assert_eq!(heard(NoticeSound::All), [true, true, true]);
    }

    #[test]
    fn numbers_stay_in_their_ranges() {
        for (seconds, most, wanted) in [(0.0, 0, (2.0, 1)), (1e9, 200, (30.0, 6)), (f32::NAN, 3, (5.0, 3)), (7.0, 2, (7.0, 2))] {
            let mut notices = Notices { seconds, most, ..Notices::default() };
            notices.sanitize();
            assert_eq!((notices.seconds, notices.most), wanted);
        }
    }
}
