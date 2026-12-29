//! The headset's camera, as in SteamVR's camera settings: whether it may be
//! used, how its pictures are shown, and what turns them on.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// How the camera's pictures are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraView {
    /// All around, where the camera looks, like SteamVR's room view: the
    /// pictures are turned with the head.
    #[default]
    Full,
    /// On a screen in front of the user.
    Panel,
}

/// Which camera each eye sees, for headsets with two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraEyes {
    /// Each eye its own, in depth.  With one camera, both see it.
    #[default]
    Both,
    /// Both see the left camera.
    Left,
    /// Both see the right camera.
    Right,
}

/// Settings of the headset's camera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraConfig {
    /// The camera may be used.  Off, nothing turns it on.
    pub enabled: bool,
    /// A double click of the system button turns the camera view on and
    /// off.  The settings here stay as they are.
    pub double_click: bool,
    /// All around, or on a screen.
    pub view: CameraView,
    /// Which camera each eye sees.
    pub eyes: CameraEyes,
    /// How far away the walls and things around are taken to be in the view
    /// all around, in metres; 0 finds it out from the pictures.  The floor is
    /// where it is, whatever this says.
    pub room_distance: f32,
    /// Pictures a second the camera is asked for; 0 leaves it to the driver.
    pub frame_rate: u32,
    /// Let the camera choose its exposure.
    pub auto_exposure: bool,
    /// How much of the game shows through it is 1 minus this.
    pub opacity: f32,
    /// 1 leaves the pictures as they are.
    pub brightness: f32,
    /// 1 leaves the pictures as they are.
    pub contrast: f32,
    /// 0 is gray, 1 leaves the colors as they are.
    pub saturation: f32,
    /// Distance of the screen in metres.
    pub panel_distance: f32,
    /// Width of the screen in metres.
    pub panel_width: f32,
    /// The screen stays in front of the face; otherwise it stays where it
    /// was when the camera was turned on.
    pub panel_follows_head: bool,
    /// Show the camera behind the dashboard while it is open.
    pub in_dashboard: bool,
    /// Show the camera, fading in, as the headset comes close to the
    /// boundary, like SteamVR's camera for the bounds.
    pub near_boundary: bool,
}

/// Values the frame rate may have, besides 0.
pub const FRAME_RATES: [u32; 3] = [15, 30, 60];
/// Values the distance of the room may have, besides 0.
pub const ROOM_DISTANCE_RANGE: RangeInclusive<f32> = 1.0..=5.0;
/// The distance of the room where nobody knows better.
pub const USUAL_ROOM_DISTANCE: f32 = 2.5;
pub const OPACITY_RANGE: RangeInclusive<f32> = 0.1..=1.0;
pub const BRIGHTNESS_RANGE: RangeInclusive<f32> = 0.25..=2.5;
pub const CONTRAST_RANGE: RangeInclusive<f32> = 0.25..=2.5;
pub const SATURATION_RANGE: RangeInclusive<f32> = 0.0..=2.0;
pub const PANEL_DISTANCE_RANGE: RangeInclusive<f32> = 0.4..=4.0;
pub const PANEL_WIDTH_RANGE: RangeInclusive<f32> = 0.3..=3.0;

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            double_click: true,
            view: CameraView::Full,
            eyes: CameraEyes::Both,
            room_distance: 0.0,
            frame_rate: 0,
            auto_exposure: true,
            opacity: 1.0,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            panel_distance: 1.5,
            panel_width: 1.2,
            panel_follows_head: true,
            in_dashboard: false,
            near_boundary: false,
        }
    }
}

impl CameraConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        if self.frame_rate != 0 && !FRAME_RATES.contains(&self.frame_rate) {
            return Err(format!("camera frame rate {} is none of 0, 15, 30 and 60", self.frame_rate));
        }
        if self.room_distance != 0.0 && !ROOM_DISTANCE_RANGE.contains(&self.room_distance) {
            let (least, most) = (ROOM_DISTANCE_RANGE.start(), ROOM_DISTANCE_RANGE.end());
            return Err(format!("camera room distance {} is neither 0 nor within {least}..{most}", self.room_distance));
        }
        for (name, value, range) in [
            ("camera opacity", self.opacity, OPACITY_RANGE),
            ("camera brightness", self.brightness, BRIGHTNESS_RANGE),
            ("camera contrast", self.contrast, CONTRAST_RANGE),
            ("camera saturation", self.saturation, SATURATION_RANGE),
            ("camera screen distance", self.panel_distance, PANEL_DISTANCE_RANGE),
            ("camera screen width", self.panel_width, PANEL_WIDTH_RANGE),
        ] {
            if !value.is_finite() || !range.contains(&value) {
                return Err(format!("{name} {value} outside {}..{}", range.start(), range.end()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stock_settings_are_valid_and_older_files_get_them() {
        assert!(CameraConfig::default().validate().is_ok());
        let older: CameraConfig = toml::from_str("opacity = 0.5").unwrap();
        assert_eq!(older, CameraConfig { opacity: 0.5, ..CameraConfig::default() });
        assert!(CameraConfig { frame_rate: 45, ..CameraConfig::default() }.validate().is_err());
        assert!(CameraConfig { brightness: f32::NAN, ..CameraConfig::default() }.validate().is_err());
        for (room_distance, fits) in [(0.0, true), (1.0, true), (5.0, true), (0.5, false), (-1.0, false), (f32::NAN, false)] {
            assert_eq!(CameraConfig { room_distance, ..CameraConfig::default() }.validate().is_ok(), fits, "{room_distance} m");
        }
    }
}
