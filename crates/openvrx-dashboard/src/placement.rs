//! Where the dashboard's panels are.
//!
//! Everything is arranged around the eye of the user as it was when the
//! dashboard opened: the large panel straight ahead and a little below eye
//! level, a narrow rail with the pages to the left of it (or to the right, if
//! the user wants it there), buttons for what it shows right below it, and
//! the bar under those, tilted up.  The proportions are those of SteamVR's
//! dashboard, because people know where to reach.  From then on the
//! dashboard stays where it is in the room; only its handle moves it.

use egui::Vec2 as Points;
use glam::{Quat, Vec2, Vec3};
use openvrx_config::{DashboardConfig, RailSide};
use openvrx_ipc::shared::Placement;

use crate::geometry::{Ray, Surface};

/// Pixels of a panel's texture per point of its layout.  With the sizes
/// below that is about 28 pixels per degree, more than headsets resolve.
pub const PIXELS_PER_POINT: f32 = 2.0;
/// Size of the main panel in points.
pub const PANEL: Points = Points::new(930.0, 523.0);
/// Size of the bar in points, with what is above and below it.
pub const BAR: Points = Points::new(900.0, 140.0);
/// Height of the bar itself.
pub const BAR_HEIGHT: f32 = 80.0;
/// Above the bar is room for the names of its buttons; below it, in what is
/// left of [`BAR`], is the handle.
pub const BAR_TOP: f32 = 30.0;
/// Size of the rail beside the main panel, in points, with the room for the
/// names of its buttons on the side away from the panel.  It is as high as
/// the panel.
pub const RAIL: Points = Points::new(210.0, PANEL.y);
/// Space between the rail and the main panel in points.
const RAIL_GAP: f32 = 14.0;
/// Size of the space for the buttons below the main panel, in points, with
/// their names under them.
pub const CONTROLS: Points = Points::new(900.0, 70.0);
/// Space between those and the main panel in points.
const CONTROLS_GAP: f32 = 8.0;
/// Size of the space for menus above the bar in points.
pub const POPOVER: Points = Points::new(340.0, 500.0);
/// Size of the keyboard in points, with the line for a text.
pub const KEYBOARD: Points = Points::new(900.0, 362.0);
/// Size of a notice in points.
pub const NOTICE: Points = Points::new(380.0, 92.0);

/// Width of the main panel in metres at the normal size.
const PANEL_WIDTH: f32 = 1.2;
/// The middle of the main panel below the eye, in metres at the normal size.
const PANEL_BELOW: f32 = 0.13;
/// From the lower edge of the main panel to the middle of the bar.
const BAR_BELOW_PANEL: f32 = 0.15;
/// How much closer the bar is than the main panel.
const BAR_CLOSER: f32 = 0.04;
/// How far the bar is tilted up.
const BAR_TILT: f32 = 40.0_f32 * std::f32::consts::PI / 180.0;
/// From the lower edge of the main panel to the upper one of the keyboard,
/// with room for the buttons between them.
const KEYBOARD_BELOW_PANEL: f32 = 0.072;
/// The same for the keyboard.
const KEYBOARD_TILT: f32 = 42.0_f32 * std::f32::consts::PI / 180.0;
/// How much closer than the bar a menu is, in points.
const CLEARANCE: f32 = 80.0;
/// How much lower than on the dashboard the keyboard is at the most, to leave
/// a screen in view, in metres.
const KEYBOARD_LOWER: f32 = 0.35;
/// The distances the dashboard can be dragged to, in metres.
const REACH: (f32, f32) = (0.35, 4.0);
/// How far it can be dragged up and down.
const LIFT: f32 = 1.5;
/// A notice is this far away, and this far below the line of sight.
const NOTICE_DISTANCE: f32 = 1.1;
const NOTICE_BELOW: f32 = 14.0_f32 * std::f32::consts::PI / 180.0;

/// Metres per point at the normal size, the same for every panel.
pub const METRES_PER_POINT: f32 = PANEL_WIDTH / PANEL.x;

/// The heading (rotation about the vertical axis) of a direction; 0 is
/// along the negative z axis.
pub(crate) fn heading(direction: Vec3) -> f32 {
    (-direction.x).atan2(-direction.z)
}

/// The smallest turn from one heading to another.
pub(crate) fn turn(from: f32, to: f32) -> f32 {
    let difference = (to - from).rem_euclid(std::f32::consts::TAU);
    if difference > std::f32::consts::PI {
        difference - std::f32::consts::TAU
    } else {
        difference
    }
}

/// Where the user looks, as a heading.  Somebody who looks at the floor or
/// the ceiling has one too: the direction the top of the head points to.
pub fn heading_of(head: &Placement) -> f32 {
    let rotation = head.rotation();
    let forward = rotation * Vec3::NEG_Z;
    let level = Vec3::new(forward.x, 0.0, forward.z);
    if level.length() > 0.35 {
        return heading(level);
    }
    let up = rotation * Vec3::Y * -forward.y.signum();
    heading(Vec3::new(up.x, 0.0, up.z) + level)
}

/// Where the dashboard stands, in the tracking space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stand {
    /// The eye it was placed for.
    pub eye: Vec3,
    /// The heading it was placed in.
    pub heading: f32,
    /// Metres it was dragged away.
    pub reach: f32,
    /// Metres it was dragged up.
    pub lift: f32,
}

impl Stand {
    /// In front of a user whose head is there.
    pub fn in_front_of(head: &Placement) -> Self {
        Self { eye: head.translation(), heading: heading_of(head), reach: 0.0, lift: 0.0 }
    }

    /// Before a screen in the room, for a keyboard that types on it: the
    /// `middle` of the screen is above the keyboard, and what belongs to it
    /// stays in view down to its `end`.
    pub fn to_type_on(middle: Vec3, end: Vec3, head: &Placement, config: &DashboardConfig) -> Self {
        let eye = head.translation();
        let stand = Self { heading: heading(middle - eye), ..Self::in_front_of(head) };
        let level = |way: Vec3| Vec2::new(way.x, way.z).length().max(0.1);
        let (end, top) = (end - eye, Arrangement::new(&stand, config, 1.0).keyboard.point(Vec2::new(0.5, 0.0)) - eye);
        Self { lift: (end.y / level(end) * level(top) - top.y).clamp(-KEYBOARD_LOWER, 0.0), ..stand }
    }

    /// The eye, turned towards the dashboard.
    fn root(&self) -> Placement {
        Placement::new(self.eye, Quat::from_rotation_y(self.heading))
    }

    /// Go a part of the way to `target`, 1 being all of it.
    pub fn approach(&mut self, target: &Stand, part: f32) {
        let part = part.clamp(0.0, 1.0);
        self.eye = self.eye.lerp(target.eye, part);
        self.heading += turn(self.heading, target.heading) * part;
        self.reach += (target.reach - self.reach) * part;
        self.lift += (target.lift - self.lift) * part;
        if self.eye.abs_diff_eq(target.eye, 2e-4)
            && turn(self.heading, target.heading).abs() < 2e-4
            && (self.reach - target.reach).abs() < 2e-4
            && (self.lift - target.lift).abs() < 2e-4
        {
            *self = *target;
        }
    }
}

/// Somebody has the dashboard by its handle.
#[derive(Debug, Clone, Copy)]
pub struct Drag {
    /// Metres from the hand to the handle.
    distance: f32,
    /// The stand and the handle when it was grabbed.
    stand: Stand,
    grabbed: Vec3,
    /// The configured distance.
    configured: f32,
}

impl Drag {
    /// Grab the handle with a ray that meets it after `distance` metres.
    pub fn begin(stand: Stand, ray: &Ray, distance: f32, config: &DashboardConfig) -> Self {
        Self { distance, stand, grabbed: ray.at(distance) - stand.eye, configured: config.distance }
    }

    /// Where the dashboard goes when the hand points along `ray`.
    pub fn follow(&self, ray: &Ray) -> Stand {
        let held = ray.at(self.distance) - self.stand.eye;
        let level = |v: Vec3| Vec2::new(v.x, v.z).length();
        // Right above or below the eye there is no heading to speak of.
        let heading = if level(held) > 0.1 { self.stand.heading + turn(heading(self.grabbed), heading(held)) } else { self.stand.heading };
        let reach = self.stand.reach + level(held) - level(self.grabbed);
        Stand {
            eye: self.stand.eye,
            heading,
            reach: reach.clamp(REACH.0 - self.configured, REACH.1 - self.configured),
            lift: (self.stand.lift + held.y - self.grabbed.y).clamp(-LIFT, LIFT),
        }
    }

    /// Push it away (or pull it closer) by this part of its distance.
    pub fn push(&mut self, part: f32) {
        self.distance = (self.distance * (1.0 + part)).clamp(0.1, 5.0);
    }
}

/// Every panel of the dashboard in the tracking space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrangement {
    /// The main panel.
    pub panel: Surface,
    /// The rail beside it.
    pub rail: Surface,
    /// The buttons right below it.
    pub controls: Surface,
    /// The bar with its handle.
    pub bar: Surface,
    /// The keyboard, which takes the bar's place.
    pub keyboard: Surface,
    root: Placement,
    metres_per_point: f32,
    rail_side: RailSide,
}

impl Arrangement {
    /// Arrange the panels.  `appearing` goes from 0 to 1 while the dashboard
    /// opens; it grows a little towards its size then.
    pub fn new(stand: &Stand, config: &DashboardConfig, appearing: f32) -> Self {
        let size = config.scale;
        let away = (config.distance + stand.reach).max(REACH.0);
        let up = config.height_offset + stand.lift;
        let metres_per_point = METRES_PER_POINT * size;
        // 1 bends the panels around the user, so that every part of them is
        // equally far away.
        let radius = (config.curvature > 1e-3).then(|| away / config.curvature);
        let surface = |middle: Vec3, tilt: f32, points: Points| {
            let size = Vec2::new(points.x, points.y) * metres_per_point;
            Surface {
                placement: Placement::new(middle, Quat::from_rotation_x(-tilt)),
                size,
                curvature: radius.map_or(0.0, |r| Surface::curvature_for(size.x, r)),
            }
        };
        let panel_middle = Vec3::new(0.0, up - PANEL_BELOW * size, -away);
        let panel = surface(panel_middle, 0.0, PANEL);
        let lower_edge = panel_middle.y - panel.size.y / 2.0;

        // The texture goes on above and below the bar.
        let bar_middle = Vec3::new(0.0, lower_edge - BAR_BELOW_PANEL * size, -(away - BAR_CLOSER * size));
        let down_the_bar = Quat::from_rotation_x(-BAR_TILT) * Vec3::NEG_Y;
        let lower = BAR.y / 2.0 - BAR_TOP - BAR_HEIGHT / 2.0;
        let bar = surface(bar_middle + down_the_bar * lower * metres_per_point, BAR_TILT, BAR);

        let keyboard_top = Vec3::new(0.0, lower_edge - KEYBOARD_BELOW_PANEL * size, -(away - BAR_CLOSER * size));
        let down_the_keyboard = Quat::from_rotation_x(-KEYBOARD_TILT) * Vec3::NEG_Y;
        let keyboard = surface(keyboard_top + down_the_keyboard * KEYBOARD.y / 2.0 * metres_per_point, KEYBOARD_TILT, KEYBOARD);

        let grown = 0.95 + 0.05 * appearing.clamp(0.0, 1.0);
        let root = stand.root();
        let place = |surface: Surface| {
            let middle = panel_middle + (surface.placement.translation() - panel_middle) * grown;
            let local = Placement::new(middle, surface.placement.rotation());
            Surface { placement: root.then(&local), size: surface.size * grown, curvature: surface.curvature }
        };
        let panel = place(panel);
        // Both go on where the panel ends, on the same curve.
        let beside = |min: Points, max: Points| {
            let at = |p: Points| Vec2::new(p.x / PANEL.x, p.y / PANEL.y);
            panel.part(at(min), at(max), 0.0)
        };
        let rail_side = config.layout.rail_side;
        let rail = match rail_side {
            RailSide::Left => beside(Points::new(-RAIL_GAP - RAIL.x, 0.0), Points::new(-RAIL_GAP, RAIL.y)),
            RailSide::Right => beside(Points::new(PANEL.x + RAIL_GAP, 0.0), Points::new(PANEL.x + RAIL_GAP + RAIL.x, RAIL.y)),
        };
        let left = (PANEL.x - CONTROLS.x) / 2.0;
        let top = PANEL.y + CONTROLS_GAP;
        let controls = beside(Points::new(left, top), Points::new(left + CONTROLS.x, top + CONTROLS.y));
        Self { panel, rail, controls, bar: place(bar), keyboard: place(keyboard), root, metres_per_point: metres_per_point * grown, rail_side }
    }

    /// The space for a menu that belongs to the button at `at` (in points)
    /// on the bar: above it, closer than the panel, turned towards the user.
    pub fn popover(&self, at: egui::Pos2) -> Surface {
        let local = self.local(self.bar.point(Vec2::new(at.x / BAR.x, at.y / BAR.y)));
        let per_point = self.metres_per_point;
        // Just above the button, then towards the eye (which is where the
        // coordinates start), so that all of the menu is in front of the
        // main panel and still seems to stand on the bar.
        self.stand_on(local + Quat::from_rotation_x(-BAR_TILT) * Vec3::Y * 34.0 * per_point)
    }

    /// The space for a menu that belongs to the button at `at` (in points)
    /// on the rail: beside it, over the main panel.
    pub fn popover_beside(&self, at: egui::Pos2) -> Surface {
        let local = self.local(self.rail.point(Vec2::new(at.x / RAIL.x, at.y / RAIL.y)));
        let per_point = self.metres_per_point;
        let towards_the_panel = match self.rail_side {
            RailSide::Left => 1.0,
            RailSide::Right => -1.0,
        };
        self.stand_on(local + Vec3::new(towards_the_panel * (POPOVER.x / 2.0 + 88.0) * per_point, -27.0 * per_point, 0.0))
    }

    /// A place in the tracking space, seen from the eye.
    fn local(&self, place: Vec3) -> Vec3 {
        self.root.inverse().then(&Placement::new(place, Quat::IDENTITY)).translation()
    }

    /// A menu whose lower edge seems to be at `above`, closer than what is
    /// there and turned towards the user.
    fn stand_on(&self, above: Vec3) -> Surface {
        let per_point = self.metres_per_point;
        let lower_edge = above * (1.0 - (CLEARANCE * per_point / above.length()).min(0.5));
        // Not all the way, or menus at the sides would look askew.
        let facing = Quat::from_rotation_y((-lower_edge.x).atan2(-lower_edge.z) * 0.75);
        let middle = lower_edge + facing * Vec3::Y * (POPOVER.y / 2.0 * per_point);
        Surface { placement: self.root.then(&Placement::new(middle, facing)), size: Vec2::new(POPOVER.x, POPOVER.y) * per_point, curvature: 0.0 }
    }

    /// Above the main panel, for notices while the dashboard is open.
    pub fn above(&self) -> Surface {
        let size = Vec2::new(NOTICE.x, NOTICE.y) * self.metres_per_point;
        let up = (self.panel.size.y + size.y) / 2.0 + 14.0 * self.metres_per_point;
        let placement = self.panel.placement.then(&Placement::new(Vec3::Y * up, Quat::IDENTITY));
        Surface { placement, size, curvature: 0.0 }
    }

    /// A picture `aspect` times as wide as high, as large as fits into a
    /// part of the main panel (in points), just in front of it.
    pub fn page(&self, area: egui::Rect, aspect: f32) -> Surface {
        let fitted = fit(area, aspect);
        let corner = |p: egui::Pos2| Vec2::new(p.x / PANEL.x, p.y / PANEL.y);
        self.panel.part(corner(fitted.min), corner(fitted.max), 0.002)
    }

    /// Whether some of it is in the same direction from an eye as `surface`
    /// is, or as what is `around` that, in parts of its size.
    pub fn is_in_line_with(&self, surface: &Surface, eye: Vec3, around: f32) -> bool {
        let across = [-around, 0.25, 0.5, 0.75, 1.0 + around];
        let mut rays = across.into_iter().flat_map(|x| across.map(|y| Vec2::new(x, y))).map(|uv| {
            let direction = (surface.point(uv) - eye).normalize();
            Ray { origin: eye, direction }
        });
        rays.any(|ray| [&self.panel, &self.rail, &self.controls, &self.bar].iter().any(|panel| panel.hit(&ray).is_some()))
    }

    /// Whether the middle of `surface` is to the left or to the right of the
    /// main panel for an eye, and not before, behind, above or below it.
    pub fn is_beside(&self, surface: &Surface, eye: Vec3) -> bool {
        let towards = Ray { origin: eye, direction: (surface.point(Vec2::splat(0.5)) - eye).normalize() };
        !self.panel.meet(&towards).is_some_and(|hit| (0.0..=1.0).contains(&hit.uv.x))
    }
}

/// The largest rectangle `aspect` times as wide as high in the middle of
/// `area`.
pub fn fit(area: egui::Rect, aspect: f32) -> egui::Rect {
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect.clamp(0.05, 20.0) } else { area.aspect_ratio() };
    let width = area.width().min(area.height() * aspect);
    egui::Rect::from_center_size(area.center(), Points::new(width, width / aspect))
}

/// Keeps something in view without gluing it to the head: it stays where it
/// is until the user looks away from it, and then glides after.
#[derive(Debug, Clone, Copy)]
pub struct Follower {
    heading: f32,
    pitch: f32,
    gliding: bool,
}

impl Follower {
    /// Straight ahead.
    pub fn new(head: &Placement) -> Self {
        let (heading, pitch) = Self::gaze(head);
        Self { heading, pitch, gliding: false }
    }

    fn gaze(head: &Placement) -> (f32, f32) {
        let forward = head.rotation() * Vec3::NEG_Z;
        (heading_of(head), forward.y.clamp(-1.0, 1.0).asin().clamp(-1.0, 1.0))
    }

    /// Follow for `seconds`.  Returns where a notice belongs now.
    pub fn follow(&mut self, head: &Placement, seconds: f32) -> Surface {
        let (heading, pitch) = Self::gaze(head);
        let off = turn(self.heading, heading).abs().max((pitch - self.pitch).abs());
        self.gliding = off > if self.gliding { 0.03 } else { 0.4 };
        if self.gliding {
            let part = 1.0 - (-seconds * 5.0).exp();
            self.heading += turn(self.heading, heading) * part;
            self.pitch += (pitch - self.pitch) * part;
        }
        let towards = Quat::from_rotation_y(self.heading) * Quat::from_rotation_x(self.pitch - NOTICE_BELOW);
        let middle = head.translation() + towards * Vec3::NEG_Z * NOTICE_DISTANCE;
        Surface { placement: Placement::new(middle, towards), size: Vec2::new(NOTICE.x, NOTICE.y) * METRES_PER_POINT, curvature: 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(heading: f32, pitch: f32) -> Placement {
        Placement::new(Vec3::new(0.4, 1.65, -0.2), Quat::from_rotation_y(heading) * Quat::from_rotation_x(pitch))
    }

    /// The panel's middle and the way it faces, as the user sees it.
    fn seen(stand: &Stand, config: &DashboardConfig) -> (Vec3, Vec3) {
        let panel = Arrangement::new(stand, config, 1.0).panel;
        let back = Quat::from_rotation_y(-stand.heading);
        (back * (panel.placement.translation() - stand.eye), back * (panel.placement.rotation() * Vec3::Z))
    }

    #[test]
    fn it_opens_straight_ahead_and_level_however_the_head_is_held() {
        let config = DashboardConfig::default();
        for (heading, pitch) in [(0.0, 0.0), (1.0, 0.5), (-2.5, -0.7), (3.0, -1.5), (0.7, 1.5)] {
            let stand = Stand::in_front_of(&head(heading, pitch));
            assert!(turn(stand.heading, heading).abs() < 1e-3, "{} instead of {heading} at {pitch}", stand.heading);
            let (middle, facing) = seen(&stand, &config);
            assert!(middle.abs_diff_eq(Vec3::new(0.0, -0.13, -1.05), 1e-3), "{middle}");
            assert!(facing.abs_diff_eq(Vec3::Z, 1e-3), "{facing}");
        }
    }

    #[test]
    fn the_bar_is_below_the_panel_closer_and_tilted_up() {
        let stand = Stand::in_front_of(&head(0.0, 0.0));
        let all = Arrangement::new(&stand, &DashboardConfig::default(), 1.0);
        let panel_bottom = all.panel.point(Vec2::new(0.5, 1.0));
        let bar_top = all.bar.point(Vec2::new(0.5, 0.0));
        assert!(bar_top.y < panel_bottom.y, "they don't overlap");
        assert!(panel_bottom.y - bar_top.y < 0.12, "and are close together");
        let facing = all.bar.placement.rotation() * Vec3::Z;
        let to_eye = (stand.eye - all.bar.placement.translation()).normalize();
        assert!(facing.dot(to_eye) > 0.97, "the bar faces the eye");
        let facing = all.keyboard.placement.rotation() * Vec3::Z;
        let to_eye = (stand.eye - all.keyboard.placement.translation()).normalize();
        assert!(facing.dot(to_eye) > 0.95, "the keyboard faces the eye");
    }

    #[test]
    fn the_settings_move_it() {
        let stand = Stand::in_front_of(&head(0.0, 0.0));
        let config = DashboardConfig { distance: 2.0, scale: 1.5, height_offset: 0.2, curvature: 1.0, ..Default::default() };
        let (middle, _) = seen(&stand, &config);
        assert!(middle.abs_diff_eq(Vec3::new(0.0, 0.2 - 0.195, -2.0), 1e-3), "{middle}");
        let panel = Arrangement::new(&stand, &config, 1.0).panel;
        assert!((panel.size.x - 1.8).abs() < 1e-4);
        // Wrapped around the user: every part of it is equally far.
        let level = |v: Vec3| Vec2::new(v.x, v.z).length();
        for u in [0.0, 0.25, 1.0] {
            assert!((level(panel.point(Vec2::new(u, 0.5)) - stand.eye) - 2.0).abs() < 1e-3);
        }
    }

    #[test]
    fn the_handle_stays_in_the_hand() {
        let config = DashboardConfig::default();
        let stand = Stand::in_front_of(&head(0.3, 0.0));
        let handle = |stand: &Stand| Arrangement::new(stand, &config, 1.0).bar.point(Vec2::new(0.55, 0.93));
        let hand = Vec3::new(0.6, 1.2, -0.3);
        let aim = |target: Vec3| Ray { origin: hand, direction: (target - hand).normalize() };
        let start = aim(handle(&stand));
        let drag = Drag::begin(stand, &start, hand.distance(handle(&stand)), &config);
        assert!(drag.follow(&start).eye.abs_diff_eq(stand.eye, 1e-6));
        assert!(handle(&drag.follow(&start)).abs_diff_eq(handle(&stand), 1e-4), "nothing moves before the hand does");
        let ray = aim(handle(&stand) + Vec3::new(0.25, 0.1, 0.05));
        let held = ray.at(hand.distance(handle(&stand)));
        let there = handle(&drag.follow(&ray));
        assert!(there.abs_diff_eq(held, 0.02), "{there} instead of {held}");
        // Never into the face, nor out of reach.
        let mut far = drag;
        (0..200).for_each(|_| far.push(0.1));
        assert!(config.distance + far.follow(&ray).reach <= 4.0 + 1e-4);
        let mut near = drag;
        (0..200).for_each(|_| near.push(-0.1));
        assert!(config.distance + near.follow(&ray).reach >= 0.35 - 1e-4);
    }

    #[test]
    fn menus_are_above_their_button_and_face_the_user() {
        let stand = Stand::in_front_of(&head(0.5, 0.0));
        let all = Arrangement::new(&stand, &DashboardConfig::default(), 1.0);
        for x in [60.0, 450.0, 860.0] {
            let y = BAR_TOP + BAR_HEIGHT / 2.0;
            let menu = all.popover(egui::pos2(x, y));
            let button = all.bar.point(Vec2::new(x / BAR.x, y / BAR.y));
            let bottom = menu.point(Vec2::new(0.5, 1.0));
            assert!(bottom.y > button.y && bottom.y - button.y < 0.09, "{}", bottom.y - button.y);
            assert!(bottom.distance(stand.eye) < button.distance(stand.eye));
            let facing = menu.placement.rotation() * Vec3::Z;
            assert!(facing.dot((stand.eye - menu.placement.translation()).normalize()) > 0.95);
        }
    }

    #[test]
    fn the_rail_and_the_buttons_lie_beside_the_panel() {
        let stand = Stand::in_front_of(&head(0.5, 0.0));
        for curvature in [0.0, 0.4, 1.0] {
            let config = DashboardConfig { curvature, ..Default::default() };
            let all = Arrangement::new(&stand, &config, 1.0);
            let gap = all.rail.point(Vec2::new(1.0, 0.3)).distance(all.panel.point(Vec2::new(0.0, 0.3)));
            assert!((gap / METRES_PER_POINT - RAIL_GAP).abs() < 0.5, "{gap} at {curvature}");
            let gap = all.controls.point(Vec2::new(0.5, 0.0)).distance(all.panel.point(Vec2::new(0.5, 1.0)));
            assert!((gap / METRES_PER_POINT - CONTROLS_GAP).abs() < 0.5, "{gap} at {curvature}");
            // The menu of the rail stands next to its button, before the panel.
            let at = egui::pos2(RAIL.x - 27.0, 480.0);
            let (button, menu) = (all.rail.point(Vec2::new(at.x / RAIL.x, at.y / RAIL.y)), all.popover_beside(at));
            // Seen from the eye it begins right of the rail and near it.
            let across = |place: Vec3| {
                let local = all.local(place);
                local.x.atan2(-local.z).to_degrees()
            };
            let edge = all.rail.point(Vec2::new(1.0, at.y / RAIL.y));
            let apart = across(menu.point(Vec2::new(0.0, 1.0))) - across(edge);
            assert!((0.0..4.0).contains(&apart), "{apart} degrees at {curvature}");
            let below = (menu.point(Vec2::new(0.5, 1.0)).y - button.y).abs();
            assert!(below < 0.09, "{below} at {curvature}");
            assert!(menu.point(Vec2::new(0.5, 0.5)).distance(stand.eye) < all.panel.point(Vec2::new(0.2, 0.5)).distance(stand.eye));
        }
        // The keyboard leaves room for the buttons.
        let all = Arrangement::new(&stand, &DashboardConfig::default(), 1.0);
        assert!(all.keyboard.point(Vec2::new(0.5, 0.0)).y < all.controls.point(Vec2::new(0.5, 40.0 / CONTROLS.y)).y);
    }

    #[test]
    fn a_rail_on_the_right_mirrors_the_one_on_the_left() {
        let stand = Stand::in_front_of(&head(0.5, 0.0));
        for curvature in [0.0, 0.4, 1.0] {
            let with = |rail_side| {
                let mut config = DashboardConfig { curvature, ..Default::default() };
                config.layout.rail_side = rail_side;
                Arrangement::new(&stand, &config, 1.0)
            };
            let (left, right) = (with(RailSide::Left), with(RailSide::Right));
            assert_eq!((left.panel, left.bar, left.controls), (right.panel, right.bar, right.controls));
            let mirrored = |place: Vec3| left.local(place) * Vec3::new(-1.0, 1.0, 1.0);
            for uv in [Vec2::ZERO, Vec2::new(0.9, 0.5), Vec2::ONE] {
                let there = Vec2::new(1.0 - uv.x, uv.y);
                assert!(mirrored(left.rail.point(uv)).abs_diff_eq(right.local(right.rail.point(there)), 1e-4), "{uv} at {curvature}");
                let (a, b) = (egui::pos2(RAIL.x - 27.0, 480.0), egui::pos2(27.0, 480.0));
                let (a, b) = (left.popover_beside(a).point(uv), right.popover_beside(b).point(there));
                assert!(mirrored(a).abs_diff_eq(right.local(b), 1e-4), "the menu, {uv} at {curvature}");
            }
        }
    }

    #[test]
    fn pages_keep_their_shape() {
        let stand = Stand::in_front_of(&head(0.0, 0.0));
        let all = Arrangement::new(&stand, &DashboardConfig::default(), 1.0);
        let area = egui::Rect::from_min_max(egui::pos2(10.0, 44.0), egui::pos2(920.0, 513.0));
        for aspect in [16.0 / 9.0, 9.0 / 16.0, 4.0, f32::NAN] {
            let page = all.page(area, aspect);
            let shown = page.size.x / page.size.y;
            let wanted = if aspect.is_finite() { aspect } else { area.aspect_ratio() };
            assert!((shown / wanted - 1.0).abs() < 0.01, "{shown} instead of {wanted}");
            assert!(page.size.y <= area.height() * METRES_PER_POINT + 1e-4);
        }
    }

    #[test]
    fn it_is_in_line_with_what_covers_it_however_far_away_that_is() {
        let stand = Stand::in_front_of(&head(0.7, 0.0));
        let all = Arrangement::new(&stand, &DashboardConfig::default(), 1.0);
        // As wide as 10 degrees, turned to the right by so many.
        let at = |degrees: f32, away: f32| {
            let turned = Quat::from_rotation_y(stand.heading - degrees.to_radians());
            let placement = Placement::new(stand.eye + turned * Vec3::NEG_Z * away, turned);
            Surface { placement, size: Vec2::new(0.175, 0.05) * away, curvature: 0.0 }
        };
        let edge = all.panel.point(Vec2::new(1.0, 0.5)) - stand.eye;
        let edge = turn(heading(edge), stand.heading).to_degrees();
        for away in [0.4, 3.0] {
            let is_in_line = |degrees: f32, around: f32| all.is_in_line_with(&at(degrees, away), stand.eye, around);
            assert!(is_in_line(0.0, 0.0) && is_in_line(edge + 4.0, 0.0), "{away}");
            assert!(!is_in_line(edge + 6.0, 0.0) && is_in_line(edge + 6.0, 0.2) && !is_in_line(edge + 8.0, 0.2), "{away}");
        }
    }

    #[test]
    fn something_is_beside_it_by_its_middle_and_not_by_its_edges() {
        let stand = Stand::in_front_of(&head(0.7, 0.0));
        for curvature in [0.0, 0.4, 1.0] {
            let all = Arrangement::new(&stand, &DashboardConfig { curvature, ..Default::default() }, 1.0);
            for (width, away) in [(0.3, 0.6), (1.0, 1.15), (1.5, 1.15), (4.0, 3.2)] {
                // Turned to the right by so many degrees, and that far up.
                let is_beside = |degrees: f32, up: f32| {
                    let turned = Quat::from_rotation_y(stand.heading - degrees.to_radians());
                    let placement = Placement::new(stand.eye + turned * Vec3::new(0.0, up, -away), turned);
                    all.is_beside(&Surface { placement, size: Vec2::new(width, width * 0.6), curvature: 0.0 }, stand.eye)
                };
                for up in [-0.6, 0.0, 1.0] {
                    let what = format!("{width} m wide, {away} m away and {up} m up at {curvature}");
                    assert!([-25.0, 0.0, 25.0].iter().all(|degrees| !is_beside(*degrees, up)), "{what}");
                    assert!([-58.0, 37.0, 58.0, 120.0, 180.0].iter().all(|degrees| is_beside(*degrees, up)), "{what}");
                }
            }
        }
    }

    #[test]
    fn a_notice_waits_until_it_is_out_of_sight() {
        let mut follower = Follower::new(&head(0.0, 0.0));
        let before = follower.follow(&head(0.0, 0.0), 0.01);
        let nearly = follower.follow(&head(0.3, 0.0), 0.01);
        assert!(before.placement.translation().abs_diff_eq(nearly.placement.translation(), 1e-5), "a glance doesn't move it");
        let mut last = nearly;
        for _ in 0..200 {
            last = follower.follow(&head(1.2, 0.0), 0.02);
        }
        let eye = head(1.2, 0.0).translation();
        let direction = (last.placement.translation() - eye).normalize();
        assert!(turn(heading(direction), 1.2).abs() < 0.06, "it caught up");
        assert!((last.placement.rotation() * Vec3::Z).dot(-direction) > 0.999, "and faces the user");
    }
}
