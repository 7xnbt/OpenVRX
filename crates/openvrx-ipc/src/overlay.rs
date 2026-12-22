//! Overlays: panels over the world, pages of the dashboard, the keyboard and
//! short notices.

use serde::{Deserialize, Serialize};

/// Where an overlay is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "to")]
pub enum OverlayAnchor {
    /// Fixed in the room: row-major 3x4, in the standing or seated space.
    Room {
        /// Placement.
        transform: [[f32; 4]; 3],
        /// Relative to the seated origin instead of the standing one.
        seated: bool,
    },
    /// Attached to a device.
    Device {
        /// OpenVR index of the device.
        index: u32,
        /// Placement relative to the device.
        transform: [[f32; 4]; 3],
    },
}

/// What an overlay is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum OverlayPurpose {
    /// A panel in the world; the program that made it decides where.
    #[default]
    World,
    /// A page of the dashboard, shown in its panel while the user has picked
    /// it.  The dashboard decides where and when.
    DashboardPage,
    /// The icon of a page, in the dashboard's bar.
    DashboardIcon {
        /// The page.
        page: u32,
    },
    /// A part of the dashboard itself.  Only OpenVRX's own programs may.
    Dashboard,
}

/// What the two eyes see of an overlay's picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayStereo {
    /// The same.
    #[default]
    Mono,
    /// The left eye its left half, the right eye its right half.
    SideBySide,
    /// The left eye its right half, the right eye its left half.
    SideBySideCrossed,
    /// Only the left eye sees it, the whole of it.
    LeftEye,
    /// Only the right eye sees it, the whole of it.
    RightEye,
}

/// Appearance of an overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayState {
    /// Shown at all.
    pub visible: bool,
    /// Placement.
    pub anchor: OverlayAnchor,
    /// Width in metres; the height follows from the image.
    pub width_m: f32,
    /// 0 flat, 1 a full cylinder.
    pub curvature: f32,
    /// Angle in radians the picture is tilted by before it is curved, which
    /// turns a cylinder into a part of a cone.
    #[serde(default)]
    pub pre_curve_pitch: f32,
    /// Tint and opacity.
    pub color: [f32; 4],
    /// Part of the texture shown: u0, v0, u1, v1.
    pub bounds: [f32; 4],
    /// Width of a texel relative to its height.
    pub texel_aspect: f32,
    /// What each eye sees.  The width is that of one eye's half.
    #[serde(default)]
    pub stereo: OverlayStereo,
    /// Overlays with a higher number are drawn later.
    pub sort_order: u32,
    /// The colours are already multiplied by alpha.
    pub premultiplied: bool,
    /// The texture's alpha means nothing: it is opaque.
    #[serde(default)]
    pub ignore_alpha: bool,
    /// Not shown while the dashboard is open.
    #[serde(default)]
    pub hidden_by_dashboard: bool,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            visible: false,
            anchor: OverlayAnchor::Room {
                transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
                seated: false,
            },
            width_m: 1.0,
            curvature: 0.0,
            pre_curve_pitch: 0.0,
            color: [1.0; 4],
            bounds: [0.0, 0.0, 1.0, 1.0],
            texel_aspect: 1.0,
            stereo: OverlayStereo::Mono,
            sort_order: 0,
            premultiplied: false,
            ignore_alpha: false,
            hidden_by_dashboard: false,
        }
    }
}

/// How an overlay wants to be scrolled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayScroll {
    /// Not at all.
    #[default]
    None,
    /// In steps, like a mouse wheel.
    Steps,
    /// Smoothly, like a touchpad.
    Smooth,
}

/// What an overlay wants of the pointer in the user's hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayInput {
    /// The pointer is its mouse.  Nothing below counts without this.
    pub mouse: bool,
    /// Also while the dashboard is closed, whenever the overlay is visible.
    /// Otherwise only while it is open.
    pub always: bool,
    /// Scrolling.
    pub scroll: OverlayScroll,
    /// It draws a cursor of its own.
    pub own_cursor: bool,
}

/// What the dashboard shows around a page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageOptions {
    /// It has no place in the bar; only its program can have it shown.
    pub unlisted: bool,
    /// A button that opens and closes the keyboard for it.
    pub keyboard_button: bool,
    /// A button that closes it.  The page only hears about it
    /// ([`crate::events::OVERLAY_CLOSED`]); its program has to act.
    pub close_button: bool,
}

/// What is known about an overlay of any program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayDetail {
    /// Its number.
    pub overlay: u32,
    /// Session it belongs to.
    pub session: u32,
    /// Its key.
    pub key: String,
    /// Its name.
    pub name: String,
    /// What it is for.
    pub purpose: OverlayPurpose,
    /// How it is drawn: a page where the dashboard put it, for example.
    pub state: OverlayState,
    /// Size of its picture in pixels, 0 while it has none.
    pub image_size: [u32; 2],
    /// What it wants of the pointer.
    pub input: OverlayInput,
    /// Its size in the units of its mouse events.
    pub mouse_scale: [f32; 2],
}

impl OverlayState {
    /// Height of the overlay relative to its width with a picture of this
    /// many pixels; `None` for a picture without any.
    pub fn aspect(&self, image_size: [u32; 2]) -> Option<f32> {
        let [width, height] = image_size.map(|s| s as f32);
        let [u0, v0, u1, v1] = self.bounds;
        let shown = match self.stereo {
            OverlayStereo::Mono | OverlayStereo::LeftEye | OverlayStereo::RightEye => width * (u1 - u0).abs(),
            OverlayStereo::SideBySide | OverlayStereo::SideBySideCrossed => width * (u1 - u0).abs() / 2.0,
        };
        let aspect = height * (v1 - v0).abs() / (shown * self.texel_aspect);
        (aspect.is_finite() && aspect > 0.0).then_some(aspect)
    }
}

impl OverlayDetail {
    /// Height in metres, once there is a picture.
    pub fn height_m(&self) -> Option<f32> {
        self.state.aspect(self.image_size).map(|aspect| aspect * self.state.width_m)
    }
}

/// A page another program adds to the dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DashboardPage {
    /// The overlay with the page.
    pub overlay: u32,
    /// The overlay with its icon, once there is one.
    pub icon: Option<u32>,
    /// Its key.
    pub key: String,
    /// Its name.
    pub name: String,
    /// Session it belongs to.
    pub session: u32,
    /// Size of the page in the units of its mouse events.
    pub mouse_scale: [f32; 2],
    /// Height of the page relative to its width, once it has a picture.
    #[serde(default)]
    pub aspect: Option<f32>,
    /// What the page wants of the pointer.
    #[serde(default)]
    pub input: OverlayInput,
    /// What to show around it.
    #[serde(default)]
    pub options: PageOptions,
}

/// Text a program wants the user to type.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardRequest {
    /// Overlay of the program the text is for; without one it is for the
    /// program as a whole.
    pub overlay: Option<u32>,
    /// What to type, for the user.
    pub description: String,
    /// Text that is there already.
    pub text: String,
    /// Most characters the text may have, 0 for no limit.
    pub max_chars: u32,
    /// Show dots instead of the text.
    pub password: bool,
    /// The text may have several lines.
    pub multiline: bool,
    /// Every key goes to the program at once, and the program shows the
    /// text: the keyboard is only keys.
    pub direct: bool,
    /// Show arrow keys on a [`Self::direct`] keyboard.
    pub arrow_keys: bool,
    /// A key that hides the keyboard takes the place of the one that says
    /// the text is finished.
    pub no_done_key: bool,
    /// Clicking anywhere else closes it.
    pub modal: bool,
    /// Number that goes with every event.
    pub user_value: u64,
    /// Where it is, row-major 3x4 in the standing space; without it the
    /// dashboard finds a place.
    pub transform: Option<[[f32; 4]; 3]>,
}

/// The keyboard that is open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenKeyboard {
    /// Session that asked for it.
    pub session: u32,
    /// What it asked for.  The text is kept up to date.
    pub request: KeyboardRequest,
}

/// A short message a program shows the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    /// Its number.
    pub notice: u32,
    /// Session it comes from.
    pub session: u32,
    /// Name of the program or of the overlay it is about.
    pub from: String,
    /// The message.
    pub text: String,
    /// It stays until the user or the program removes it.
    pub lasting: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overlay_is_as_high_as_its_picture_says() {
        let mut overlay = OverlayDetail {
            overlay: 1,
            session: 1,
            key: "a.panel".into(),
            name: "A panel".into(),
            purpose: OverlayPurpose::World,
            state: OverlayState { width_m: 2.0, ..OverlayState::default() },
            image_size: [0, 0],
            input: OverlayInput::default(),
            mouse_scale: [1.0; 2],
        };
        assert_eq!(overlay.height_m(), None, "it has no picture yet");
        overlay.image_size = [800, 400];
        assert_eq!(overlay.height_m(), Some(1.0));
        overlay.state.bounds = [0.0, 1.0, 0.5, 0.0];
        assert_eq!(overlay.height_m(), Some(2.0), "the left half of it, upside down");
        overlay.state.bounds = [0.0, 0.0, 1.0, 1.0];
        overlay.state.stereo = OverlayStereo::SideBySide;
        assert_eq!(overlay.height_m(), Some(2.0), "each eye sees one half");
        overlay.state.texel_aspect = 2.0;
        assert_eq!(overlay.height_m(), Some(1.0));
    }

    #[test]
    fn an_older_programs_overlay_state_is_understood() {
        let text = r#"{"visible":true,"anchor":{"to":"device","index":1,"transform":[[1.0,0.0,0.0,0.0],[0.0,1.0,0.0,0.0],[0.0,0.0,1.0,0.0]]},
            "width_m":0.2,"curvature":0.0,"color":[1.0,1.0,1.0,1.0],"bounds":[0.0,0.0,1.0,1.0],"texel_aspect":1.0,"sort_order":3,"premultiplied":true}"#;
        let state: OverlayState = serde_json::from_str(text).unwrap();
        assert_eq!((state.stereo, state.ignore_alpha, state.pre_curve_pitch), (OverlayStereo::Mono, false, 0.0));
        assert!(state.visible && state.premultiplied);
    }
}
