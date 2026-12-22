//! What a program has set about an overlay, and what becomes of it here.

use openvrx_ipc::session::{OverlayAnchor, OverlayDetail, OverlayInput, OverlayPurpose, OverlayScroll, OverlayState, OverlayStereo, PageOptions};

use super::placing::{Panel, Place};
use crate::types::overlay::MaskPrimitive;
use crate::types::{color_space, Matrix34, TextureBounds, Vector2};

/// `VROverlayFlags` that mean something here.  All others are only kept.
pub mod flag {
    /// The dashboard has no button for it.
    pub const NO_DASHBOARD_TAB: u32 = 1 << 3;
    /// The user scrolls it in steps.
    pub const DISCRETE_SCROLL: u32 = 1 << 6;
    /// The left half of the picture is for the left eye.
    pub const SIDE_BY_SIDE: u32 = 1 << 10;
    /// The left half of the picture is for the right eye.
    pub const SIDE_BY_SIDE_CROSSED: u32 = 1 << 11;
    /// The picture is a panorama, for one eye or for both.
    pub const PANORAMAS: u32 = 1 << 12 | 1 << 13;
    /// An overlay of the scene application is drawn like those of others.
    pub const SORT_WITH_OTHERS: u32 = 1 << 14;
    /// It stays while the dashboard is open.
    pub const VISIBLE_IN_DASHBOARD: u32 = 1 << 15;
    /// The pointer appears as soon as it is visible.
    pub const INTERACTIVE_IF_VISIBLE: u32 = 1 << 16;
    /// The user scrolls it smoothly.
    pub const SMOOTH_SCROLL: u32 = 1 << 17;
    /// The program draws the pointer's end itself.
    pub const HIDE_LASER_INTERSECTION: u32 = 1 << 19;
    /// The colours are multiplied by alpha already.
    pub const PREMULTIPLIED: u32 = 1 << 21;
    /// The picture is opaque whatever its alpha says.
    pub const IGNORE_ALPHA: u32 = 1 << 22;
    /// The dashboard shows a button for the keyboard.
    pub const KEYBOARD_BUTTON: u32 = 1 << 24;
    /// The dashboard shows a button that closes it.
    pub const CLOSE_BUTTON: u32 = 1 << 25;
    /// Nothing special is drawn behind it, which OpenVRX never does.
    pub const NO_BACKSIDE: u32 = 1 << 29;
}

/// The picture on an overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// Width and height of the program's picture.
    pub size: [u32; 2],
    /// The same of the texture that the compositor has.
    pub image_size: [u32; 2],
    /// Where the edges of the program's picture are in that, from 0 to 1:
    /// left, top, right, bottom.  Pictures of OpenGL are stored upside down.
    pub area: [f32; 4],
    /// The program's rows begin at the bottom.
    pub bottom_up: bool,
}

impl Shown {
    /// The part that counts, in the compositor's texture.  With OpenGL
    /// `v_min` is the lower edge, as it is for `Submit`.
    fn part(&self, bounds: &TextureBounds) -> [f32; 4] {
        let [left, top, right, bottom] = self.area;
        let (upper, lower) = if self.bottom_up { (bounds.v_max, bounds.v_min) } else { (bounds.v_min, bounds.v_max) };
        // `top` and `bottom` count as the texture is stored.
        let across = |u: f32| left + u * (right - left);
        let down = |v: f32| top + v * (bottom - top);
        [across(bounds.u_min), down(upper), across(bounds.u_max), down(lower)]
    }
}

/// Everything that can be set about an overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct Looks {
    /// What it is for.
    pub purpose: OverlayPurpose,
    /// Its key.
    pub key: String,
    /// Its name.
    pub name: String,
    /// `ShowOverlay`.
    pub shown: bool,
    /// `VROverlayFlags`.
    pub flags: u32,
    /// Red, green and blue that the picture is multiplied with.
    pub color: [f32; 3],
    /// Opacity.
    pub alpha: f32,
    /// Width of a texel relative to its height.
    pub texel_aspect: f32,
    /// Higher ones are drawn later.
    pub sort_order: u32,
    /// Width in metres.
    pub width_m: f32,
    /// 0 for a flat one, 1 for a whole cylinder.
    pub curvature: f32,
    /// How far it is tilted before it is curved, in radians.
    pub pre_curve_pitch: f32,
    /// `EColorSpace`.
    pub color_space: i32,
    /// The part of the picture that counts.
    pub bounds: TextureBounds,
    /// Where it is.
    pub place: Place,
    /// `VROverlayInputMethod`.
    pub input_method: i32,
    /// Its size in the units of its mouse events.
    pub mouse_scale: Vector2,
    /// The parts that the pointer can touch; all of it when empty.
    pub mask: Vec<MaskPrimitive>,
    /// The overlay that is its cursor, 0 for none.
    pub cursor: u32,
    /// Where its cursor is, if the program says so itself.
    pub cursor_at: Option<Vector2>,
    /// While it is a cursor: which overlay it is on, and where.
    pub on: Option<(u32, Vector2)>,
    /// Process that has to draw the world for the dashboard to show it; 0 for
    /// any.
    pub scene_process: u32,
    /// Its picture.
    pub picture: Option<Shown>,
    /// It had a picture, which the program took away.
    pub cleared: bool,
}

impl Looks {
    /// A new one, as SteamVR begins.
    pub fn new(key: &str, name: &str, purpose: OverlayPurpose) -> Self {
        Self {
            purpose,
            key: key.to_owned(),
            name: name.to_owned(),
            shown: false,
            flags: flag::NO_BACKSIDE,
            color: [1.0; 3],
            alpha: 1.0,
            texel_aspect: 1.0,
            sort_order: 0,
            width_m: 1.0,
            curvature: 0.0,
            pre_curve_pitch: 0.0,
            color_space: color_space::AUTO,
            bounds: TextureBounds::default(),
            place: Place::Absolute { origin: 1, transform: Matrix34::IDENTITY },
            input_method: 0,
            mouse_scale: Vector2([1.0; 2]),
            mask: Vec::new(),
            cursor: 0,
            cursor_at: None,
            on: None,
            scene_process: 0,
            picture: None,
            cleared: false,
        }
    }

    /// What can be known of another program's.
    pub fn of_other(detail: &OverlayDetail) -> Self {
        let OverlayDetail { state, input, .. } = detail;
        let [red, green, blue, alpha] = state.color;
        let mut flags = flag::NO_BACKSIDE;
        for (mask, set) in [
            (flag::DISCRETE_SCROLL, input.scroll == OverlayScroll::Steps),
            (flag::SMOOTH_SCROLL, input.scroll == OverlayScroll::Smooth),
            (flag::SIDE_BY_SIDE, state.stereo == OverlayStereo::SideBySide),
            (flag::SIDE_BY_SIDE_CROSSED, state.stereo == OverlayStereo::SideBySideCrossed),
            (flag::VISIBLE_IN_DASHBOARD, !state.hidden_by_dashboard),
            (flag::INTERACTIVE_IF_VISIBLE, input.always),
            (flag::HIDE_LASER_INTERSECTION, input.own_cursor),
            (flag::PREMULTIPLIED, state.premultiplied),
            (flag::IGNORE_ALPHA, state.ignore_alpha),
        ] {
            if set {
                flags |= mask;
            }
        }
        let [u_min, v_min, u_max, v_max] = state.bounds;
        let place = match (detail.purpose, state.anchor) {
            (OverlayPurpose::DashboardPage, _) => Place::DashboardTab,
            (OverlayPurpose::DashboardIcon { .. }, _) => Place::DashboardThumb,
            (_, OverlayAnchor::Room { transform, seated }) => {
                Place::Absolute { origin: i32::from(!seated), transform: Matrix34(transform) }
            }
            (_, OverlayAnchor::Device { index, transform }) => Place::Device { device: index, transform: Matrix34(transform) },
        };
        let has_picture = detail.image_size.iter().all(|side| *side > 0);
        Self {
            shown: state.visible,
            flags,
            color: [red, green, blue],
            alpha,
            texel_aspect: state.texel_aspect,
            sort_order: order::decode(state.sort_order),
            width_m: state.width_m,
            curvature: state.curvature,
            pre_curve_pitch: state.pre_curve_pitch,
            bounds: TextureBounds { u_min, v_min, u_max, v_max },
            place,
            input_method: i32::from(input.mouse),
            mouse_scale: Vector2(detail.mouse_scale),
            picture: has_picture.then_some(Shown {
                size: detail.image_size,
                image_size: detail.image_size,
                area: [0.0, 0.0, 1.0, 1.0],
                bottom_up: false,
            }),
            ..Self::new(&detail.key, &detail.name, detail.purpose)
        }
    }

    /// Any of these flags is set.
    pub fn has(&self, flags: u32) -> bool {
        self.flags & flags != 0
    }

    /// The dashboard decides where and when it is shown.
    pub fn in_dashboard(&self) -> bool {
        matches!(self.purpose, OverlayPurpose::DashboardPage | OverlayPurpose::DashboardIcon { .. })
    }

    /// Width and height in pixels of the part of the picture that counts.
    pub fn shown_pixels(&self) -> Option<[f32; 2]> {
        let Shown { size: [width, height], .. } = self.picture?;
        let TextureBounds { u_min, v_min, u_max, v_max } = self.bounds;
        let size = [width as f32 * (u_max - u_min).abs(), height as f32 * (v_max - v_min).abs()];
        size.iter().all(|side| side.is_finite() && *side > 0.0).then_some(size)
    }

    /// What the runtime is told.  Programs may set any number, and SteamVR
    /// gives each of them back; nothing is drawn of an overlay that has no
    /// usable size or place.
    pub fn state(&self, panel: Option<&Panel>) -> OverlayState {
        let nowhere = Panel::nowhere();
        let drawable = |panel: &&Panel| panel.is_usable();
        let panel = panel.filter(drawable);
        let visible = panel.is_some_and(|panel| panel.visible);
        let panel = panel.unwrap_or(&nowhere);
        let or = |value: f32, otherwise: f32| if value.is_finite() { value } else { otherwise };
        let [red, green, blue] = self.color.map(|value| or(value, 0.0));
        // A page is shown when the dashboard says so, whatever is on it.
        let alpha = if self.cleared { 0.0 } else { or(self.alpha, 0.0).clamp(0.0, 1.0) };
        let whole = Shown { size: [1; 2], image_size: [1; 2], area: [0.0, 0.0, 1.0, 1.0], bottom_up: false };
        OverlayState {
            visible,
            anchor: panel.anchor,
            width_m: panel.width_m,
            curvature: or(panel.curvature, 0.0).clamp(0.0, 1.0),
            pre_curve_pitch: or(self.pre_curve_pitch, 0.0),
            color: [red, green, blue, alpha],
            bounds: self.picture.unwrap_or(whole).part(&self.bounds).map(|edge| or(edge, 0.0)),
            texel_aspect: panel.texel_aspect.unwrap_or(self.texel_aspect),
            stereo: panel.eye.unwrap_or(if self.has(flag::SIDE_BY_SIDE) {
                OverlayStereo::SideBySide
            } else if self.has(flag::SIDE_BY_SIDE_CROSSED) {
                OverlayStereo::SideBySideCrossed
            } else {
                OverlayStereo::Mono
            }),
            sort_order: panel.order,
            premultiplied: self.has(flag::PREMULTIPLIED),
            ignore_alpha: self.has(flag::IGNORE_ALPHA),
            hidden_by_dashboard: panel.hidden_by_dashboard,
        }
    }

    /// What it wants of the pointer.
    pub fn input(&self) -> OverlayInput {
        OverlayInput {
            mouse: self.input_method == 1 && !self.cleared,
            always: self.has(flag::INTERACTIVE_IF_VISIBLE) && !self.cleared,
            scroll: if self.has(flag::SMOOTH_SCROLL) {
                OverlayScroll::Smooth
            } else if self.has(flag::DISCRETE_SCROLL) {
                OverlayScroll::Steps
            } else {
                OverlayScroll::None
            },
            own_cursor: self.has(flag::HIDE_LASER_INTERSECTION) || self.cursor != 0,
        }
    }

    /// What the dashboard shows around it.  `scene` is the process that draws
    /// the world.
    pub fn page_options(&self, scene: u32) -> PageOptions {
        PageOptions {
            unlisted: self.has(flag::NO_DASHBOARD_TAB) || (self.scene_process != 0 && self.scene_process != scene),
            keyboard_button: self.has(flag::KEYBOARD_BUTTON),
            close_button: self.has(flag::CLOSE_BUTTON),
        }
    }
}

/// The order overlays are drawn in.
///
/// OpenVR draws those of the scene application first, then those of all
/// others, each group by its numbers, and parts of an overlay
/// (`CreateSubviewOverlay`) right after it.  The runtime has one number for
/// all of that.
pub mod order {
    /// Places for the parts of an overlay.
    const PARTS: u32 = 64;
    const OTHERS: u32 = 1 << 31;
    /// Above this, all numbers of a program count the same.
    pub const HIGHEST: u32 = OTHERS / PARTS - 1;

    /// Of an overlay.
    pub fn encode(order: u32, of_scene: bool) -> u32 {
        let group = if of_scene { 0 } else { OTHERS };
        group | (order.min(HIGHEST) * PARTS)
    }

    /// Of a part, which has a number of its own among the parts.
    pub fn of_part(parent: u32, order: u32) -> u32 {
        (parent - parent % PARTS) + 1 + order.min(PARTS - 2)
    }

    /// The number the program has set.
    pub fn decode(order: u32) -> u32 {
        (order & !OTHERS) / PARTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looks() -> Looks {
        Looks::new("a.key", "A name", OverlayPurpose::World)
    }

    #[test]
    fn the_scenes_overlays_are_below_those_of_others() {
        assert!(order::encode(1000, true) < order::encode(0, false));
        assert!(order::encode(1, true) < order::encode(2, true));
        let (parent, next) = (order::encode(5, false), order::encode(6, false));
        for part in [0, 1, u32::MAX] {
            let part = order::of_part(parent, part);
            assert!(parent < part && part < next, "{part}");
        }
        assert_eq!([0, 5, 1000].map(|n| order::decode(order::encode(n, false))), [0, 5, 1000]);
        assert!(order::encode(u32::MAX, true) < order::encode(0, false));
    }

    #[test]
    fn numbers_that_are_none_are_not_passed_on() {
        let wild = Looks { color: [f32::NAN, f32::INFINITY, 2.0], alpha: f32::NAN, curvature: f32::NAN, ..looks() };
        let state = wild.state(Some(&Panel::nowhere()));
        assert_eq!(state.color, [0.0, 0.0, 2.0, 0.0]);
        assert!(!state.visible && state.width_m > 0.0);
        let strong = Looks { alpha: 1.5, ..looks() };
        assert_eq!(strong.state(None).color[3], 1.0);
    }

    #[test]
    fn parts_of_pictures_are_found_where_they_are_stored() {
        let bounds = TextureBounds { u_min: 0.5, v_min: 0.25, u_max: 1.0, v_max: 1.0 };
        // The compositor's texture is twice as large as the picture.
        let mut shown = Shown { size: [64, 32], image_size: [128, 64], area: [0.0, 0.0, 0.5, 0.5], bottom_up: false };
        assert_eq!(shown.part(&bounds), [0.25, 0.125, 0.5, 0.5]);
        shown.bottom_up = true;
        assert_eq!(shown.part(&bounds), [0.25, 0.5, 0.5, 0.125], "the upper edge is in the last row");
    }

    #[test]
    fn flags_say_what_the_dashboard_does() {
        let mut page = Looks { flags: flag::KEYBOARD_BUTTON, scene_process: 12, ..looks() };
        assert_eq!(page.page_options(12), PageOptions { unlisted: false, keyboard_button: true, close_button: false });
        assert!(page.page_options(13).unlisted, "another game is running");
        page.flags = flag::DISCRETE_SCROLL | flag::SMOOTH_SCROLL;
        page.input_method = 1;
        assert_eq!(page.input(), OverlayInput { mouse: true, scroll: OverlayScroll::Smooth, ..Default::default() });
        page.cursor = 4;
        assert!(page.input().own_cursor);
    }
}
