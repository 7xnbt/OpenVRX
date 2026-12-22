//! The interface size, which the setting and egui both change: egui answers
//! Ctrl with +, − and 0 itself, in every window.

use std::ops::RangeInclusive;

/// Sizes that can be used.
pub const RANGE: RangeInclusive<f32> = 0.7..=2.0;

/// Keeps the setting and egui's zoom factor the same.
pub struct Zoom {
    /// What both were last made to be.
    agreed: f32,
    /// What egui had in the last frame.  It takes a new factor over with the
    /// next one.
    seen: f32,
}

impl Zoom {
    /// `setting` was just handed to egui, which still has `seen`.
    pub fn new(setting: f32, seen: f32) -> Zoom {
        Zoom { agreed: setting, seen }
    }

    /// Call once a frame with egui's factor and the setting.  Changes the
    /// setting when the user pressed the keys.  Returns the factor for egui
    /// when it needs another one.
    pub fn step(&mut self, shown: f32, setting: &mut f32) -> Option<f32> {
        let changed = shown != std::mem::replace(&mut self.seen, shown);
        if changed && shown != self.agreed {
            self.agreed = shown.clamp(*RANGE.start(), *RANGE.end());
            *setting = self.agreed;
            return (self.agreed != shown).then_some(self.agreed);
        }
        if *setting != self.agreed {
            self.agreed = *setting;
            return Some(self.agreed);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_reaches_egui_once() {
        let (mut zoom, mut setting) = (Zoom::new(1.0, 1.0), 1.0);
        assert_eq!(zoom.step(1.0, &mut setting), None);
        setting = 1.25;
        assert_eq!(zoom.step(1.0, &mut setting), Some(1.25));
        // egui takes it over a frame later; that isn't the user's doing.
        assert_eq!(zoom.step(1.0, &mut setting), None);
        assert_eq!(zoom.step(1.25, &mut setting), None);
        assert_eq!(setting, 1.25);
    }

    #[test]
    fn the_keys_change_the_setting_within_its_range() {
        // Started with a saved size that egui gets with its first frame.
        let (mut zoom, mut setting) = (Zoom::new(1.5, 1.0), 1.5);
        assert_eq!(zoom.step(1.5, &mut setting), None);
        assert_eq!(zoom.step(1.6, &mut setting), None);
        assert_eq!(setting, 1.6);
        assert_eq!(zoom.step(4.0, &mut setting), Some(2.0));
        assert_eq!(setting, 2.0);
        assert_eq!(zoom.step(2.0, &mut setting), None);
    }
}
