//! Switching between the light and the dark look without the user.

use openvrx_brand::color::Mode;
use serde::{Deserialize, Serialize};

/// What decides between light and dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Follow {
    /// The user.
    #[default]
    Off,
    /// Windows' own setting for apps.
    Windows,
    /// The time of day.
    Schedule,
}

impl Follow {
    pub const ALL: [Follow; 3] = [Follow::Off, Follow::Windows, Follow::Schedule];

    pub fn label(self) -> &'static str {
        match self {
            Follow::Off => "I choose",
            Follow::Windows => if cfg!(windows) { "Like Windows" } else { "Like the desktop" },
            Follow::Schedule => "By time of day",
        }
    }
}

/// Minutes after midnight, written as `"07:30"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    const DAY: u16 = 24 * 60;

    /// `hour` and `minute` as on a clock; more than a day wraps around.
    pub const fn at(hour: u16, minute: u16) -> TimeOfDay {
        TimeOfDay((hour % 24 * 60 + minute) % Self::DAY)
    }

    /// Minutes after midnight.
    pub fn minutes(self) -> u16 {
        self.0
    }

    /// `minutes` later (or earlier), around the clock.
    pub fn moved(self, minutes: i32) -> TimeOfDay {
        TimeOfDay((self.0 as i32 + minutes).rem_euclid(Self::DAY as i32) as u16)
    }

    /// Reads `7:30`, `07:30` and `7`.
    pub fn parse(text: &str) -> Option<TimeOfDay> {
        let (hour, minute) = text.trim().split_once(':').unwrap_or((text.trim(), "0"));
        let number = |s: &str| if s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<u16>().ok() } else { None };
        let (hour, minute) = (number(hour)?, number(minute)?);
        (hour < 24 && minute < 60).then(|| TimeOfDay::at(hour, minute))
    }
}

impl std::fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        TimeOfDay::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not a time like 07:30")))
    }
}

/// When the interface changes between light and dark by itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoMode {
    /// What decides.
    pub follow: Follow,
    /// The time from which it is light, for [`Follow::Schedule`].
    pub light_from: TimeOfDay,
    /// The time from which it is dark.
    pub dark_from: TimeOfDay,
}

impl Default for AutoMode {
    fn default() -> Self {
        AutoMode { follow: Follow::Off, light_from: TimeOfDay::at(7, 0), dark_from: TimeOfDay::at(19, 0) }
    }
}

impl AutoMode {
    /// The look the interface should have now, given the look Windows uses
    /// for apps and the local time.  `None` leaves it as it is: nothing is
    /// followed, or what is followed isn't known.
    pub fn wanted(&self, windows: Option<Mode>, time: Option<TimeOfDay>) -> Option<Mode> {
        match self.follow {
            Follow::Off => None,
            Follow::Windows => windows,
            Follow::Schedule => {
                // Whichever of the two began last.
                let since = |from: TimeOfDay, now: TimeOfDay| now.moved(-(from.minutes() as i32));
                let now = time?;
                match since(self.light_from, now).cmp(&since(self.dark_from, now)) {
                    std::cmp::Ordering::Less => Some(Mode::Light),
                    std::cmp::Ordering::Greater => Some(Mode::Dark),
                    // Both begin at the same time.
                    std::cmp::Ordering::Equal => None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_and_written_like_on_a_clock() {
        for (text, time) in
            [("07:30", TimeOfDay::at(7, 30)), ("7:30", TimeOfDay::at(7, 30)), (" 19 ", TimeOfDay::at(19, 0)), ("00:00", TimeOfDay::at(0, 0))]
        {
            assert_eq!(TimeOfDay::parse(text), Some(time));
            assert_eq!(TimeOfDay::parse(&time.to_string()), Some(time));
        }
        for text in ["", ":", "24:00", "7:60", "-1:00", "+7:00", "7:3x", "7:30:00", "noon"] {
            assert_eq!(TimeOfDay::parse(text), None, "{text:?}");
        }
        assert_eq!(TimeOfDay::at(23, 45).moved(30), TimeOfDay::at(0, 15));
        assert_eq!(TimeOfDay::at(0, 15).moved(-30), TimeOfDay::at(23, 45));
    }

    #[test]
    fn the_schedule_changes_the_look_twice_a_day() {
        let auto = AutoMode { follow: Follow::Schedule, ..AutoMode::default() };
        let at = |auto: &AutoMode, hour, minute| auto.wanted(None, Some(TimeOfDay::at(hour, minute)));
        for (hour, minute, mode) in
            [(0, 0, Mode::Dark), (6, 59, Mode::Dark), (7, 0, Mode::Light), (18, 59, Mode::Light), (19, 0, Mode::Dark), (23, 59, Mode::Dark)]
        {
            assert_eq!(at(&auto, hour, minute), Some(mode), "{hour}:{minute:02}");
        }
        // Dark during the day, for somebody who works at night.
        let night = AutoMode { light_from: TimeOfDay::at(22, 0), dark_from: TimeOfDay::at(6, 0), ..auto.clone() };
        for (hour, mode) in [(23, Mode::Light), (3, Mode::Light), (6, Mode::Dark), (12, Mode::Dark), (22, Mode::Light)] {
            assert_eq!(at(&night, hour, 0), Some(mode), "{hour}:00");
        }
        let same = AutoMode { dark_from: auto.light_from, ..auto.clone() };
        assert_eq!(at(&same, 12, 0), None);
        assert_eq!(auto.wanted(Some(Mode::Dark), None), None, "without a clock nothing changes");
    }

    #[test]
    fn only_what_is_followed_counts() {
        let noon = Some(TimeOfDay::at(12, 0));
        let follow = |follow| AutoMode { follow, ..AutoMode::default() };
        assert_eq!(follow(Follow::Off).wanted(Some(Mode::Dark), noon), None);
        assert_eq!(follow(Follow::Windows).wanted(Some(Mode::Dark), noon), Some(Mode::Dark));
        assert_eq!(follow(Follow::Windows).wanted(None, noon), None);
    }
}
