//! The desktop as a screen in the room: where it stands, how it is moved by
//! the handle below it, and how it comes along with the user.
//!
//! A screen is kept as it is seen from an eye: a direction, a height and a
//! distance, and it always faces that eye.  So it can be pulled around the
//! user without ever being askew.  Right under it are its buttons and its
//! handle, as if it went on there; they are never anywhere else, so a screen
//! that nobody has moved stays high enough for them.  A hand that moves it can
//! take it anywhere, up and down as well.

use egui::Vec2 as Points;
use glam::{Quat, Vec2, Vec3};
use openvrx_config::desktop::{
    DesktopConfig, DetachedPlace, DETACHED_AWAY_RANGE, DETACHED_LIFT_RANGE, DETACHED_WIDTH_RANGE, THEATER_DISTANCE_RANGE, THEATER_WIDTH_RANGE,
};
use openvrx_config::{DashboardConfig, RailSide};
use openvrx_ipc::shared::Placement;

use crate::geometry::{Hit, Ray, Surface};
use crate::placement::{heading, heading_of, turn, METRES_PER_POINT};
use crate::state::DesktopView;

/// Size of the space for the buttons and the handle right below a screen, in
/// points, with the names of the buttons under them.
pub const STRIP: Points = Points::new(470.0, 156.0);
/// How far below the screen its buttons begin and end, and the handle under
/// those ends.
pub const STRIP_TOP: f32 = 10.0;
pub const STRIP_BUTTONS: f32 = 94.0;
pub const STRIP_USED: f32 = 126.0;
/// Below a screen that is narrower than that everything is a little smaller,
/// but no more than this: it still has to be hit and read.
const STRIP_SMALLEST: f32 = 0.8;
/// Size of the corner a screen is pulled by, in points.
pub const CORNER: f32 = 34.0;
/// Width relative to height of a usual wide picture.
const USUAL: f32 = 16.0 / 9.0;
/// How far the theater's screen is above the eye, in metres.
const THEATER_LIFT: f32 = 0.25;
/// The handle below a screen that nobody has moved is never lower than this,
/// seen from the eye: it would be in the floor.
const STRIP_LOWEST: f32 = -1.1;
/// A hand that points almost straight up or down doesn't say in which direction
/// a screen is to be: the part of the ray that goes along the floor has to be
/// this long.
const LEVEL: f32 = 0.12;
/// Beside the dashboard: degrees from its middle, metres above the eye and
/// away.
const BESIDE: DetachedPlace = DetachedPlace { turn: -58.0, lift: -0.08, away: 1.15 };
/// Above a controller and a little towards the user.
const ON_HAND_AT: Vec3 = Vec3::new(0.0, 0.0, 0.04);
/// The lower edge of what is on a hand is this far from the controller.
const ON_HAND_CLEAR: f32 = 0.05;
/// How far from the eye a hand is that holds something to be read.
const ON_HAND_AWAY: f32 = 0.5;
/// A screen turns towards the user within about this many seconds.
const TURNING: f32 = 0.12;
/// How fast a stick moves a screen that is held away, and how fast it
/// changes its size, per second.
const PUSH: f32 = 1.1;
const GROW: f32 = 0.9;
/// A screen comes along once the user has turned or walked this far from it,
/// in radians and in metres, until it is nearly there.
const LEFT_BEHIND: (f32, f32) = (0.85, 0.6);
const THERE: (f32, f32) = (0.02, 0.02);
/// How fast it glides, per second.
const GLIDE: f32 = 4.0;

/// Where a screen stands, seen from the eye it faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// The eye, in the tracking space.
    pub eye: Vec3,
    /// The direction from there, as a heading.
    pub heading: f32,
    /// By how many radians that is turned away from where the dashboard is, or
    /// would be.
    pub turned: f32,
    /// Metres above the eye.
    pub lift: f32,
    /// Metres away, along the floor.
    pub away: f32,
    /// The width in metres it has with a usual wide picture.
    pub width: f32,
    /// How low its handle may be, seen from the eye.  Where somebody has put it
    /// themselves it may be anywhere.
    lowest: f32,
    /// What is left of the turn towards another eye.
    turning: Quat,
    /// The heading it is on its way to, to be with the user again.
    going: Option<f32>,
}

/// The direction, height and distance of a place, seen from an eye.
fn seen_from(eye: Vec3, place: Vec3) -> (f32, f32, f32) {
    let way = place - eye;
    (heading(way), way.y, Vec2::new(way.x, way.z).length())
}

fn clamp(value: f32, range: std::ops::RangeInclusive<f32>) -> f32 {
    value.clamp(*range.start(), *range.end())
}

/// Metres of a point below a screen of this width, `away` metres from the
/// eye: as large to the eye as on the dashboard, wherever the screen is.
fn per_point(away: f32, width: f32) -> f32 {
    let point = METRES_PER_POINT * away.max(0.3) / DashboardConfig::default().distance;
    point * (width / (STRIP.x * point)).clamp(STRIP_SMALLEST, 1.0)
}

/// The space for what is right below a screen, in the middle, in its plane
/// and on its curve.
fn below(screen: &Surface, per_point: f32) -> Surface {
    let size = Vec2::new(STRIP.x, STRIP.y) * per_point / screen.size;
    screen.part(Vec2::new(0.5 - size.x / 2.0, 1.0), Vec2::new(0.5 + size.x / 2.0, 1.0 + size.y), 0.0)
}

impl Screen {
    fn new(eye: Vec3, heading: f32, place: (f32, f32), width: f32) -> Self {
        let (lift, away) = place;
        Self { eye, heading, turned: 0.0, lift, away, width, lowest: STRIP_LOWEST, turning: Quat::IDENTITY, going: None }
    }

    /// The theater's screen, straight ahead of a head that is there.
    pub fn theater(head: &Placement, config: &DesktopConfig) -> Self {
        Self::new(head.translation(), heading_of(head), (THEATER_LIFT, config.theater.distance), config.theater.width)
    }

    /// A detached desktop, where the user put it seen from the dashboard,
    /// which stands ahead of `eye` in the direction `ahead`; or beside that,
    /// on the side without the rail.
    pub fn detached(eye: Vec3, ahead: f32, config: &DashboardConfig) -> Self {
        let place = Self::belongs(config);
        let turned = place.turn.to_radians();
        let lowest = if config.desktop.detached.place.is_some() { f32::NEG_INFINITY } else { STRIP_LOWEST };
        Self { turned, lowest, ..Self::new(eye, ahead + turned, (place.lift, place.away), config.desktop.detached.width) }
    }

    /// The same straight ahead of a head that is there, for somebody who
    /// wants to have it before them.
    pub fn before(head: &Placement, config: &DashboardConfig) -> Self {
        Self::new(head.translation(), heading_of(head), (BESIDE.lift, BESIDE.away), config.desktop.detached.width)
    }

    fn belongs(config: &DashboardConfig) -> DetachedPlace {
        let beside = match config.layout.rail_side {
            RailSide::Left => BESIDE,
            RailSide::Right => DetachedPlace { turn: -BESIDE.turn, ..BESIDE },
        };
        config.desktop.detached.place.unwrap_or(beside)
    }

    /// The direction it is in from somewhere else, as a heading.
    pub fn heading_from(&self, eye: Vec3) -> f32 {
        seen_from(eye, self.middle()).0
    }

    /// The middle of it.
    fn middle(&self) -> Vec3 {
        self.eye + Quat::from_rotation_y(self.heading) * Vec3::new(0.0, self.lift, -self.away)
    }

    /// Turned so that it faces the eye.
    fn facing(&self) -> Quat {
        Quat::from_rotation_y(self.heading) * Quat::from_rotation_x(self.lift.atan2(self.away))
    }

    /// Its size with a picture `aspect` times as wide as high.  A taller one
    /// than usual has the area of a usual one, and not its width: an upright
    /// monitor would reach from the floor to the ceiling.
    fn size(&self, aspect: f32) -> Vec2 {
        let width = self.width * (aspect / USUAL).min(1.0).sqrt();
        Vec2::new(width, width / aspect)
    }

    /// How low the handle below it reaches, seen from the eye.
    fn lower_end(&self, aspect: f32) -> f32 {
        let (distance, size) = (self.away.hypot(self.lift).max(0.1), self.size(aspect));
        let down = size.y / 2.0 + STRIP_USED * per_point(distance, size.x);
        // It is tilted, so its lower edge isn't straight below.
        self.lift - down * self.away / distance
    }

    /// The same one as high as it has to be: what is below it stays out of
    /// the floor, however large it is and however low somebody wants it.
    fn raised(&self, aspect: f32) -> Self {
        let has_room = |lift: f32| Self { lift, ..*self }.lower_end(aspect) >= self.lowest - 1e-4;
        if has_room(self.lift) {
            return *self;
        }
        const STEP: f32 = 0.05;
        let Some(mut high) = (1..400).map(|step| self.lift + step as f32 * STEP).find(|lift| has_room(*lift)) else { return *self };
        let mut low = high - STEP;
        for _ in 0..12 {
            let middle = (low + high) / 2.0;
            *if has_room(middle) { &mut high } else { &mut low } = middle;
        }
        Self { lift: high, ..*self }
    }

    /// Where it is, for a picture `aspect` times as wide as high.  With a
    /// `bend` of 1 all of it is equally far from the eye.
    pub fn surface(&self, aspect: f32, bend: f32) -> Surface {
        let screen = self.raised(aspect);
        let (distance, size) = (screen.away.hypot(screen.lift).max(0.1), screen.size(aspect));
        let curvature = if bend > 1e-3 { Surface::curvature_for(size.x, distance / bend) } else { 0.0 };
        let placement = Placement::new(screen.middle(), (screen.facing() * screen.turning).normalize());
        // More than half a cylinder could not be seen from anywhere.
        Surface { placement, size, curvature: curvature.min(0.5) }
    }

    /// Where a detached one with a picture `aspect` times as wide as high
    /// belongs, seen from the dashboard, which stands in the direction
    /// `ahead`.
    pub fn place(&self, ahead: f32, aspect: f32) -> DetachedPlace {
        let lift = clamp(self.raised(aspect).lift, DETACHED_LIFT_RANGE);
        DetachedPlace { turn: turn(ahead, self.heading).to_degrees(), lift, away: self.away }
    }

    /// Face another eye without going anywhere.  It turns there gently, see
    /// [`Screen::settle`].
    fn face(&mut self, eye: Vec3) {
        let (before, middle) = ((self.facing() * self.turning).normalize(), self.middle());
        (self.heading, self.lift, self.away) = seen_from(eye, middle);
        self.eye = eye;
        self.turning = (self.facing().inverse() * before).normalize();
    }

    /// Go on turning towards the eye.
    pub fn settle(&mut self, seconds: f32) {
        self.turning = self.turning.slerp(Quat::IDENTITY, 1.0 - (-seconds / TURNING).exp());
        if !self.is_turning() {
            self.turning = Quat::IDENTITY;
        }
    }

    /// It still turns to who has walked, by more than anybody sees.
    fn is_turning(&self) -> bool {
        self.turning.to_scaled_axis().length() >= 1e-3
    }

    /// Come along with a user who has turned or walked away from it: it
    /// belongs as far from where they look as it is `turned` away.
    /// It stands perfectly still until then, and while it is `used`.  Who
    /// looks at it, or anywhere between it and straight ahead, has not turned
    /// away: it would run from everybody who wants to see it.
    pub fn follow(&mut self, eye: Vec3, looks: f32, used: bool, seconds: f32) {
        let turned = self.turned;
        let mut goal = self.going.unwrap_or(self.heading);
        let from_ahead = turn(goal - turned, looks);
        let (past_ahead, past_it) = (from_ahead.abs(), turn(goal, looks).abs());
        let between = from_ahead * turned >= 0.0 && past_ahead <= turned.abs();
        let off = (if between { 0.0 } else { past_ahead.min(past_it) }, self.eye.distance(eye));
        if self.going.is_none() && (used || off.0 <= LEFT_BEHIND.0 && off.1 <= LEFT_BEHIND.1) {
            return;
        }
        // On its way it is taken along only as far as they turn on.
        if self.going.is_none() && off.0 > LEFT_BEHIND.0 || !between && past_ahead <= past_it {
            goal = looks + turned;
        } else if !between {
            goal = looks;
        }
        let part = 1.0 - (-seconds * GLIDE).exp();
        self.eye = self.eye.lerp(eye, part);
        self.heading += turn(self.heading, goal) * part;
        let there = turn(self.heading, goal).abs() <= THERE.0 && self.eye.distance(eye) <= THERE.1;
        self.going = (!there).then_some(goal);
    }

    /// The space for the buttons and the handle below it.
    pub fn strip(&self, surface: &Surface) -> Surface {
        below(surface, self.per_point(surface))
    }

    /// The corner to pull it by, just outside its lower right one.
    pub fn corner(&self, surface: &Surface) -> Surface {
        let size = CORNER * self.per_point(surface);
        // Where the buttons reach beyond a small screen it is above them.
        let clear = (surface.size.x - STRIP.x / CORNER * size) / 2.0 / size;
        let down = -0.1 + 0.35 * clear.clamp(0.0, 1.0);
        let placement = surface.pose_at(Vec2::ONE).then(&Placement::new(Vec3::new(size * 0.25, -size * down, 0.004), Quat::IDENTITY));
        Surface { placement, size: Vec2::splat(size), curvature: 0.0 }
    }

    /// Metres of a point below it.
    fn per_point(&self, surface: &Surface) -> f32 {
        per_point(surface.placement.translation().distance(self.eye), surface.size.x)
    }

    /// The place `at` of the space below it, seen from the eye, as if the screen
    /// were straight ahead.
    fn held_at(&self, (aspect, bend): Shape, at: Vec2) -> Vec3 {
        let screen = Self { heading: 0.0, lowest: f32::NEG_INFINITY, ..*self };
        screen.strip(&screen.surface(aspect, bend)).point(at) - self.eye
    }

    /// How far that place is from the eye, along the floor.
    fn reach(&self, shape: Shape, at: Vec2) -> f32 {
        let place = self.held_at(shape, at);
        Vec2::new(place.x, place.z).length()
    }

    /// Go where the hand points: up, down and around the user, but no closer to
    /// them and no farther away.  The place `at` of the space below it is on the
    /// ray then, about `distance` metres from the hand, which is brought up to
    /// date.
    fn carry(&mut self, (aspect, bend): Shape, at: Vec2, ray: &Ray, distance: &mut f32) {
        let (from, along) = (ray.origin - self.eye, Vec2::new(ray.direction.x, ray.direction.z));
        let (start, level) = (Vec2::new(from.x, from.z), along.length());
        if level < LEVEL {
            return;
        }
        let place = |lift: f32| Self { lift, ..*self }.held_at((aspect, bend), at);
        // Where the ray is as far from the eye as that, along the floor.  It is
        // that far away twice, or never: where it comes closest then.
        let near = *distance;
        let meets = |reach: f32| {
            let closest = -start.dot(along) / (level * level);
            let half = ((reach * reach - start.length_squared()) / (level * level) + closest * closest).max(0.0).sqrt();
            let both = [closest + half, closest - half].into_iter().filter(|to| *to > 0.0);
            both.min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs())).unwrap_or(near)
        };
        let reach = |place: Vec3| Vec2::new(place.x, place.z).length();
        let above = |lift: f32| {
            let place = place(lift);
            place.y - (from.y + ray.direction.y * meets(reach(place)))
        };
        // It turns to the eye while it goes up or down, which moves what is
        // below it a little, so this takes a few steps.
        const STEP: f32 = 0.002;
        let mut lift = self.lift;
        for _ in 0..12 {
            let now = above(lift);
            let slope = ((above(lift + STEP) - now) / STEP).max(0.4);
            lift = clamp(lift - now / slope, DETACHED_LIFT_RANGE);
        }
        let place = place(lift);
        let to = meets(reach(place));
        let there = start + along * to;
        (self.lift, *distance) = (lift, to);
        self.heading = heading(Vec3::new(there.x, 0.0, there.y)) - heading(place);
    }

    /// Get as large as it takes for the place `at` of its corner to be on the
    /// ray, or as close to that as it can be.
    fn stretch(&mut self, (aspect, bend): Shape, at: Vec2, ray: &Ray, (least, most): (f32, f32)) {
        // Past its plane there is nothing to pull it to.
        if (Surface { curvature: 0.0, ..self.surface(aspect, bend) }).meet(ray).is_none() {
            return;
        }
        let off = |width: f32| {
            let screen = Self { width, ..*self };
            (screen.corner(&screen.surface(aspect, bend)).point(at) - ray.origin).reject_from_normalized(ray.direction)
        };
        // One that stands on its lowest place rises while it grows, so its
        // corner doesn't go straight, and it takes a few steps.
        let mut width = self.width;
        for _ in 0..8 {
            let (now, step) = (off(width), width * 0.01);
            let slope = (off(width + step) - now) / step;
            width = (width - now.dot(slope) / slope.length_squared().max(1e-6)).clamp(least, most);
        }
        self.width = width;
    }
}

/// What a screen looks like: how many times its picture is as wide as high,
/// and how far it is bent.
pub type Shape = (f32, f32);

/// How a screen is held.  What is under the hand stays there.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    /// By its handle: metres from the hand to that, where on the space below the
    /// screen that is, and how far from the eye along the floor.
    Handle { distance: f32, at: Vec2, reach: f32 },
    /// By its corner, and where on that.
    Corner { at: Vec2 },
}

/// Somebody has a screen in their hand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grip {
    held: Held,
    shape: Shape,
    /// How large and how far away it may be.
    widths: (f32, f32),
    aways: (f32, f32),
}

impl Grip {
    fn new(held: Held, view: DesktopView, shape: Shape) -> Self {
        let (widths, aways) = match view {
            DesktopView::Theater => (THEATER_WIDTH_RANGE, THEATER_DISTANCE_RANGE),
            _ => (DETACHED_WIDTH_RANGE, DETACHED_AWAY_RANGE),
        };
        Self { held, shape, widths: widths.into_inner(), aways: aways.into_inner() }
    }

    /// Take a screen by its handle: `ray` meets the space below it at `hit`.
    /// From now on it faces the eye where that is now, and may be anywhere.
    pub fn handle(screen: &mut Screen, view: DesktopView, shape: Shape, eye: Vec3, ray: &Ray, hit: Hit) -> Self {
        *screen = screen.raised(shape.0);
        screen.face(eye);
        (screen.going, screen.lowest) = (None, f32::NEG_INFINITY);
        let (mut distance, held) = (hit.distance, ray.origin + ray.direction * hit.distance - eye);
        // For who has walked, what is below it has another size.
        screen.carry(shape, hit.uv, ray, &mut distance);
        Self::new(Held::Handle { distance, at: hit.uv, reach: Vec2::new(held.x, held.z).length() }, view, shape)
    }

    /// Take it by the place `at` of its corner.
    pub fn corner(view: DesktopView, shape: Shape, at: Vec2) -> Self {
        Self::new(Held::Corner { at }, view, shape)
    }

    /// It is held to be moved, and not only for another size.
    pub fn moves(&self) -> bool {
        matches!(self.held, Held::Handle { .. })
    }

    /// Move or resize the screen with the hand that points along `ray`.  The
    /// stick pushes it away and pulls it closer, and sideways it makes it
    /// larger and smaller.
    pub fn follow(&mut self, screen: &mut Screen, ray: &Ray, stick: Vec2, seconds: f32) {
        let clamp = |value: f32, (least, most): (f32, f32)| value.clamp(least, most);
        match &mut self.held {
            Held::Handle { distance, at, reach } => {
                let push = (stick.y * PUSH * seconds).exp();
                screen.away = clamp(screen.away * push, self.aways);
                screen.width = clamp(screen.width * (stick.x * GROW * seconds).exp(), self.widths);
                screen.carry(self.shape, *at, ray, distance);
                // While it still turns to who has walked it turns about the
                // hand, and not about its own middle: what is held would swing
                // towards them or away.
                if screen.is_turning() {
                    let (mut turned, mut to, goal) = (*screen, *distance, *reach * push);
                    for _ in 0..3 {
                        turned.away += goal - turned.reach(self.shape, *at);
                        turned.carry(self.shape, *at, ray, &mut to);
                    }
                    // Not for who stands so close that it can't be there.
                    if turned.away == clamp(turned.away, self.aways) && (turned.reach(self.shape, *at) - goal).abs() < 0.01 {
                        (*screen, *distance) = (turned, to);
                    }
                }
                *reach = screen.reach(self.shape, *at);
            }
            Held::Corner { at } => screen.stretch(self.shape, *at, ray, self.widths),
        }
    }
}

/// The desktop above a controller, relative to it, with room for its buttons
/// between them.
pub fn on_hand(aspect: f32, config: &DesktopConfig) -> Surface {
    let size = Vec2::new(config.hand.width, config.hand.width / aspect);
    let lean = Quat::from_rotation_x(-config.hand.lean.to_radians());
    let buttons = STRIP_BUTTONS * per_point(ON_HAND_AWAY, size.x);
    // They stand on their lower edge, so that a larger one doesn't cover the
    // hand.
    let placement = Placement::new(ON_HAND_AT + Vec3::Y * ON_HAND_CLEAR + lean * Vec3::Y * (buttons + size.y / 2.0), lean);
    Surface { placement, size, curvature: 0.0 }
}

/// The space for those buttons, wherever that desktop is seen from.
pub fn strip_on_hand(desktop: &Surface) -> Surface {
    below(desktop, per_point(ON_HAND_AWAY, desktop.size.x))
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;

    const EYE: Vec3 = Vec3::new(1.0, 1.6, 2.0);
    const SECOND: usize = 90;
    /// Where the buttons begin, the middle of the handle and its lower end, on
    /// the space below a screen.
    const TOP: Vec2 = Vec2::new(0.5, STRIP_TOP / STRIP.y);
    const HANDLE: Vec2 = Vec2::new(0.5, (STRIP_USED - 15.0) / STRIP.y);
    const LOWER_END: Vec2 = Vec2::new(0.5, STRIP_USED / STRIP.y);

    fn config() -> DashboardConfig {
        DashboardConfig::default()
    }

    /// The front of a surface looks at the eye.
    fn faces(surface: &Surface, eye: Vec3) -> bool {
        let front = surface.placement.rotation() * Vec3::Z;
        front.dot((eye - surface.placement.translation()).normalize()) > 0.9999
    }

    /// The space below a screen.
    fn strip(screen: &Screen, (aspect, bend): Shape) -> Surface {
        screen.strip(&screen.surface(aspect, bend))
    }

    /// Take a screen by the place `at` of the space below it, with a hand that
    /// is there.
    fn grab(screen: &mut Screen, view: DesktopView, shape: Shape, eye: Vec3, hand: Vec3, at: Vec2) -> (Grip, Ray) {
        let strip = strip(screen, shape);
        let ray = Ray { origin: hand, direction: (strip.point(at) - hand).normalize() };
        let hit = strip.meet(&ray).expect("the hand is before it");
        (Grip::handle(screen, view, shape, eye, &ray, hit), ray)
    }

    #[test]
    fn the_theater_is_far_ahead_and_faces_the_user() {
        // Looking along -x, a little down.
        let head = Placement::new(EYE, Quat::from_rotation_y(FRAC_PI_2) * Quat::from_rotation_x(-0.3));
        let desktop = DesktopConfig::default();
        let theater = Screen::theater(&head, &desktop);
        let screen = theater.surface(2.0, desktop.theater.curvature);
        let middle = screen.placement.translation() - EYE;
        assert!((middle.x + desktop.theater.distance).abs() < 1e-4 && middle.z.abs() < 1e-4, "{middle}");
        // Up only as far as its handle needs it.
        assert!((THEATER_LIFT..THEATER_LIFT + 0.3).contains(&middle.y), "{middle}");
        assert!((theater.strip(&screen).point(LOWER_END).y - EYE.y - STRIP_LOWEST).abs() < 2e-3);
        assert!(faces(&screen, EYE));
        assert_eq!(screen.size, Vec2::new(4.0, 2.0));
        // As it always was.
        assert!((screen.curvature - 0.06).abs() < 0.002, "{}", screen.curvature);
    }

    #[test]
    fn a_detached_desktop_is_beside_the_dashboard_and_not_behind_it() {
        for (side, sign) in [(RailSide::Left, 1.0), (RailSide::Right, -1.0)] {
            let mut config = config();
            config.layout.rail_side = side;
            let screen = Screen::detached(EYE, 0.3, &config);
            let surface = screen.surface(16.0 / 9.0, 0.35);
            assert!(faces(&surface, EYE));
            let stand = crate::placement::Stand { eye: EYE, heading: 0.3, reach: 0.0, lift: 0.0 };
            let panel = crate::placement::Arrangement::new(&stand, &config, 1.0).panel;
            // To the right is where headings are smaller.
            let edge = |surface: &Surface, x: f32| seen_from(EYE, surface.point(Vec2::new(x, 0.5))).0 * -sign;
            let (inner, outer) = if sign > 0.0 { (0.0, 1.0) } else { (1.0, 0.0) };
            assert!(edge(&surface, inner) > edge(&panel, outer) + 0.03, "{side:?}: {} {}", edge(&surface, inner), edge(&panel, outer));
        }
    }

    #[test]
    fn the_handle_moves_it_around_the_user_and_it_keeps_facing_them() {
        let mut screen = Screen::detached(EYE, 0.0, &config());
        let hand = EYE + Vec3::new(0.2, -0.5, -0.2);
        let towards = |place: Vec3| Ray { origin: hand, direction: (place - hand).normalize() };
        // The user has stepped aside meanwhile; it doesn't jump.
        let eye = EYE + Vec3::new(0.3, 0.0, 0.1);
        let (before, shape) = (screen.surface(1.6, 0.0), (1.6, 0.0));
        let (mut grip, ray) = grab(&mut screen, DesktopView::Detached, shape, eye, hand, HANDLE);
        grip.follow(&mut screen, &ray, Vec2::ZERO, 0.011);
        let after = screen.surface(1.6, 0.0);
        // Only what is below it has another size from here.
        assert!(after.placement.translation().distance(before.placement.translation()) < 0.03);
        assert!(after.placement.rotation().angle_between(before.placement.rotation()) < 0.03);
        // A pull to the left takes it there, and it turns to the user.
        for _ in 0..SECOND {
            grip.follow(&mut screen, &towards(eye + Vec3::new(-0.9, -0.3, -0.9)), Vec2::ZERO, 0.011);
            screen.settle(0.011);
        }
        assert!(turn(0.0, screen.heading) > 0.5, "{}", screen.heading);
        assert!(faces(&screen.surface(1.6, 0.0), eye));
        // The stick pushes it away and makes it larger, up to a limit.
        let (away, width) = (screen.away, screen.width);
        let ray = towards(eye + Vec3::new(-0.9, -0.3, -0.9));
        (0..SECOND / 3).for_each(|_| grip.follow(&mut screen, &ray, Vec2::new(0.0, 1.0), 0.011));
        assert!(screen.away > away + 0.1 && screen.width == width);
        (0..SECOND * 9).for_each(|_| grip.follow(&mut screen, &ray, Vec2::ONE, 0.011));
        assert!(screen.away <= *DETACHED_AWAY_RANGE.end() && screen.width == *DETACHED_WIDTH_RANGE.end());
        (0..SECOND * 9).for_each(|_| grip.follow(&mut screen, &ray, Vec2::NEG_ONE, 0.011));
        assert!(screen.away >= *DETACHED_AWAY_RANGE.start() && screen.width == *DETACHED_WIDTH_RANGE.start());
    }

    #[test]
    fn what_is_held_of_the_handle_stays_in_the_hand_while_the_stick_moves_the_screen() {
        let at = Vec2::new(0.4, HANDLE.y);
        for shape in [(USUAL, 0.35), (1.0 / USUAL, 0.0), (1.6, 1.0), (32.0 / 9.0, 0.35)] {
            for stick in [Vec2::Y, Vec2::NEG_Y, Vec2::X, Vec2::NEG_X] {
                let mut screen = Screen::detached(EYE, 0.0, &config());
                let before = screen;
                let (mut grip, ray) = grab(&mut screen, DesktopView::Detached, shape, EYE, EYE + Vec3::new(0.3, -0.5, -0.2), at);
                for _ in 0..SECOND / 2 {
                    grip.follow(&mut screen, &ray, stick, 1.0 / SECOND as f32);
                    let off = (strip(&screen, shape).meet(&ray).unwrap().uv - at) * Vec2::new(STRIP.x, STRIP.y);
                    assert!(off.length() < 1.0, "{off} points off with {stick} on {shape:?}");
                }
                let changed = Vec2::new((screen.width / before.width).ln(), (screen.away / before.away).ln());
                assert!(changed.dot(stick) > 0.25, "{stick} did nothing: {changed}");
            }
        }
    }

    #[test]
    fn up_and_down_it_goes_as_far_as_the_hand_points_and_comes_no_closer() {
        let views = [(DesktopView::Detached, Screen::detached(EYE, 0.0, &config())), {
            let head = Placement::new(EYE, Quat::IDENTITY);
            (DesktopView::Theater, Screen::theater(&head, &config().desktop))
        }];
        for (view, start) in views {
            for shape in [(USUAL, 0.35), (1.0 / USUAL, 0.0), (32.0 / 9.0, 1.0)] {
                let hand = EYE + Vec3::new(0.2, -0.5, -0.2);
                let mut screen = start;
                let (mut grip, ray) = grab(&mut screen, view, shape, EYE, hand, HANDLE);
                let away = screen.away;
                let side = ray.direction.with_y(0.0).normalize();
                let from = ray.direction.y.asin().to_degrees();
                // Down to the feet, up over the head and back.
                let (mut lows, mut highs) = (f32::INFINITY, f32::NEG_INFINITY);
                let goals = [-65.0, 60.0, from];
                let mut angle = from;
                for goal in goals {
                    let step = (goal - angle) / SECOND as f32;
                    for _ in 0..SECOND {
                        angle += step;
                        let before = screen.lift;
                        let (up, level) = angle.to_radians().sin_cos();
                        let ray = Ray { origin: hand, direction: side * level + Vec3::Y * up };
                        grip.follow(&mut screen, &ray, Vec2::ZERO, 0.011);
                        let what = format!("{view:?} {shape:?} at {angle}: {screen:?}");
                        assert!((screen.away - away).abs() < 1e-5, "closer or farther away: {what}");
                        assert!((screen.lift - before) * step >= -1e-4 && (screen.lift - before).abs() < 0.5, "not with the hand: {what}");
                        assert!(faces(&screen.surface(shape.0, 0.0), EYE), "{what}");
                        let at_the_end = [DETACHED_LIFT_RANGE.start(), DETACHED_LIFT_RANGE.end()].iter().any(|end| (screen.lift - **end).abs() < 1e-3);
                        let held = strip(&screen, shape).point(HANDLE) - hand;
                        assert!(at_the_end || held.angle_between(ray.direction) < 2e-3, "not in the hand: {what}");
                        (lows, highs) = (lows.min(screen.lift), highs.max(screen.lift));
                    }
                }
                assert!(lows < -0.9 && highs > 1.4, "{view:?} {shape:?}: {lows} to {highs}");
                assert!((screen.lift - start.raised(shape.0).lift).abs() < 0.01 && turn(screen.heading, start.heading).abs() < 0.01, "{screen:?}");
            }
        }
    }

    #[test]
    fn where_it_was_put_it_is_the_next_time_too_however_low() {
        let (mut config, shape) = (config(), (USUAL, 0.35));
        let mut screen = Screen::detached(EYE, 0.0, &config);
        let hand = EYE + Vec3::new(0.2, -0.5, -0.2);
        let (mut grip, ray) = grab(&mut screen, DesktopView::Detached, shape, EYE, hand, HANDLE);
        let down = Ray { origin: hand, direction: (ray.direction - Vec3::Y * 1.6).normalize() };
        grip.follow(&mut screen, &down, Vec2::ZERO, 0.011);
        assert!(screen.lower_end(shape.0) < STRIP_LOWEST - 0.2, "{screen:?}");
        config.desktop.detached.place = Some(screen.place(0.0, shape.0));
        assert!(config.validate().is_ok());
        let again = Screen::detached(EYE, 0.0, &config).surface(shape.0, shape.1).placement.translation();
        assert!(again.distance(screen.surface(shape.0, shape.1).placement.translation()) < 1e-3, "{again}");
    }

    #[test]
    fn a_hand_that_points_straight_up_or_out_of_reach_doesnt_throw_it_around() {
        let shape = (USUAL, 0.35);
        let mut screen = Screen::detached(EYE, 0.0, &config());
        let hand = EYE + Vec3::new(0.2, -0.5, -0.2);
        let (mut grip, _) = grab(&mut screen, DesktopView::Detached, shape, EYE, hand, HANDLE);
        let held = screen;
        grip.follow(&mut screen, &Ray { origin: hand, direction: Vec3::Y }, Vec2::ZERO, 0.011);
        assert_eq!(screen, held);
        // From far outside, past it.
        for direction in [Vec3::X, Vec3::NEG_Z, Vec3::new(0.3, 0.9, 0.3).normalize()] {
            grip.follow(&mut screen, &Ray { origin: hand + Vec3::X * 3.0, direction }, Vec2::ZERO, 0.011);
            assert!(screen.lift.is_finite() && screen.heading.is_finite() && DETACHED_LIFT_RANGE.contains(&screen.lift), "{screen:?}");
        }
    }

    #[test]
    fn who_has_walked_finds_the_handle_in_the_hand_where_it_was() {
        let shape = (USUAL, 0.35);
        for step in [Vec3::new(-0.8, 0.0, 0.6), Vec3::new(0.3, -0.3, -0.1), Vec3::new(0.2, 0.4, 0.3)] {
            let mut screen = Screen::detached(EYE, 0.0, &config());
            let (before, eye) = (strip(&screen, shape).point(HANDLE), EYE + step);
            let (mut grip, ray) = grab(&mut screen, DesktopView::Detached, shape, eye, eye + Vec3::new(0.2, -0.5, -0.2), HANDLE);
            // It turns to them, but not away from the hand.
            for _ in 0..SECOND {
                screen.settle(0.011);
                grip.follow(&mut screen, &ray, Vec2::ZERO, 0.011);
                let off = (strip(&screen, shape).meet(&ray).unwrap().uv - HANDLE) * Vec2::new(STRIP.x, STRIP.y);
                assert!(off.length() < 1.0, "{off} points off");
                let moved = strip(&screen, shape).point(HANDLE).distance(before);
                assert!(moved < 0.01, "{moved} m after {step}");
            }
            assert!(faces(&screen.surface(shape.0, shape.1), eye));
        }
    }

    #[test]
    fn the_corner_follows_the_hand_and_the_middle_stays() {
        let mut screen = Screen::detached(EYE, 0.0, &config());
        let (surface, before) = (screen.surface(1.6, 0.0), screen.width);
        let towards = |uv: Vec2| towards(surface.point(uv));
        let at = screen.corner(&surface).meet(&towards(Vec2::ONE)).unwrap().uv;
        let mut grip = Grip::corner(DesktopView::Detached, (1.6, 0.0), at);
        grip.follow(&mut screen, &towards(Vec2::splat(1.25)), Vec2::ONE, 0.011);
        assert!((screen.width / before - 1.5).abs() < 3e-3, "{}", screen.width);
        let larger = screen.surface(1.6, 0.0);
        assert!(larger.point(Vec2::ONE).distance(surface.point(Vec2::splat(1.25))) < 3e-3, "the corner is where the hand points");
        assert_eq!(larger.placement, surface.placement);
        // Away from it, it stays as it is.
        let width = screen.width;
        grip.follow(&mut screen, &Ray { origin: EYE, direction: (EYE - surface.placement.translation()).normalize() }, Vec2::ZERO, 0.011);
        assert_eq!(screen.width, width);
    }

    #[test]
    fn the_corner_of_a_screen_that_rises_while_it_grows_stays_in_the_hand_too() {
        // The usual theater stands on its lowest place.
        let desktop = DesktopConfig::default();
        let (shape, theater) = ((USUAL, desktop.theater.curvature), Screen::theater(&Placement::new(EYE, Quat::IDENTITY), &desktop));
        let (hand, at) = (EYE + Vec3::new(0.2, -0.5, -0.2), Vec2::new(0.6, 0.7));
        let corner = |screen: &Screen| screen.corner(&screen.surface(shape.0, shape.1)).point(at);
        for goal in [0.6, 1.3, 1.6] {
            let (mut screen, mut grip) = (theater, Grip::corner(DesktopView::Theater, shape, at));
            for step in 1..=SECOND / 3 {
                let size = 1.0 + (goal - 1.0) * step as f32 / (SECOND / 3) as f32;
                let place = corner(&Screen { width: theater.width * size, ..theater });
                let ray = Ray { origin: hand, direction: (place - hand).normalize() };
                grip.follow(&mut screen, &ray, Vec2::ZERO, 0.011);
                let off = (corner(&screen) - hand).angle_between(ray.direction).to_degrees();
                assert!(off < 0.1 && (screen.width / theater.width - size).abs() < 0.01, "{off} degrees off at {size}: {}", screen.width);
            }
        }
    }

    #[test]
    fn an_upright_monitor_gets_the_area_of_a_wide_one() {
        let config = config();
        let head = Placement::new(EYE, Quat::IDENTITY);
        for (screen, width) in [
            (Screen::detached(EYE, 0.0, &config), config.desktop.detached.width),
            (Screen::theater(&head, &config.desktop), config.desktop.theater.width),
        ] {
            let size = |aspect: f32| screen.surface(aspect, 0.35).size;
            for aspect in [USUAL, 21.0 / 9.0, 32.0 / 9.0] {
                assert!(size(aspect).abs_diff_eq(Vec2::new(width, width / aspect), 1e-4), "a wide one is as wide as it is to be");
            }
            for aspect in [1.6, 1.0, 0.75, 9.0 / 16.0] {
                let size = size(aspect);
                assert!((size.x * size.y - width * width / USUAL).abs() < 1e-3 * width * width && (size.x / size.y - aspect).abs() < 1e-3, "{size}");
            }
            assert!(size(9.0 / 16.0).y <= width * 1.001, "{}", size(9.0 / 16.0));
        }
        // Nobody has to look at the floor for its buttons.
        let detached = Screen::detached(EYE, 0.0, &config);
        let low = strip(&detached, (9.0 / 16.0, config.desktop.detached.curvature)).point(LOWER_END).y - EYE.y;
        assert!(low > -0.9, "{low}");
    }

    #[test]
    fn its_place_is_kept_seen_from_the_dashboard() {
        let mut config = config();
        let mut screen = Screen::detached(EYE, 0.4, &config);
        (screen.heading, screen.lift, screen.away) = (1.2, 0.3, 2.0);
        config.desktop.detached.place = Some(screen.place(0.4, 1.6));
        assert!(config.validate().is_ok());
        let again = Screen::detached(EYE, 0.4, &config);
        assert!((again.heading - 1.2).abs() < 1e-5 && again.lift == 0.3 && again.away == 2.0);
        assert!((again.turned - 0.8).abs() < 1e-5);
        // Brought before the user it is no longer beside anything.
        let head = Placement::new(EYE, Quat::from_rotation_y(0.4));
        assert_eq!((Screen::before(&head, &config).turned, Screen::theater(&head, &config.desktop).turned), (0.0, 0.0));
        // Another time the user stands elsewhere, and it is beside them.
        let elsewhere = Screen::detached(Vec3::ZERO, -1.0, &config);
        assert!((turn(-1.0, elsewhere.heading) - 0.8).abs() < 1e-5 && elsewhere.eye == Vec3::ZERO);
    }

    #[test]
    fn it_comes_along_only_when_the_user_turns_or_walks_away() {
        let mut screen = Screen::detached(EYE, 0.0, &config());
        let (stood, off) = (screen, screen.turned);
        for step in 0..SECOND * 4 {
            // Looking around and shifting on one's feet.
            let sway = (step as f32 * 0.1).sin();
            screen.follow(EYE + Vec3::X * 0.2 * sway, 0.6 * sway, false, 0.011);
            assert_eq!(screen, stood, "it stands still");
        }
        for _ in 0..SECOND * 3 {
            screen.follow(EYE + Vec3::Z, 2.5, false, 0.011);
        }
        assert!(turn(2.5, screen.heading) - off < 0.03 && screen.eye.distance(EYE + Vec3::Z) < 0.03, "{screen:?}");
        let there = screen;
        screen.follow(EYE + Vec3::Z * 1.02, 2.5, false, 0.011);
        assert_eq!((screen.eye, screen.heading), (there.eye, there.heading), "and it stays there");
    }

    #[test]
    fn it_does_not_set_out_while_somebody_uses_it() {
        let mut screen = Screen::detached(EYE, 0.0, &config());
        let stood = screen;
        (0..SECOND).for_each(|_| screen.follow(EYE + Vec3::Z, 2.5, true, 0.011));
        assert_eq!(screen, stood);
        screen.follow(EYE + Vec3::Z, 2.5, false, 0.011);
        assert_ne!(screen, stood);
    }

    /// Turn the look to `to` within a second and keep it there for four more,
    /// while the screen comes along.
    fn look_at(screen: &mut Screen, from: f32, to: f32) {
        for step in 0..SECOND * 5 {
            let part = (step as f32 / SECOND as f32).min(1.0);
            screen.follow(EYE, from + (to - from) * part, false, 1.0 / SECOND as f32);
        }
    }

    #[test]
    fn it_does_not_run_away_from_somebody_who_turns_to_look_at_it() {
        for (degrees, side) in [(58.0, RailSide::Right), (-58.0, RailSide::Left), (100.0, RailSide::Left), (-150.0, RailSide::Left)] {
            let mut config = config();
            config.layout.rail_side = side;
            config.desktop.detached.place = Some(DetachedPlace { turn: degrees, ..BESIDE });
            let mut screen = Screen::detached(EYE, 0.0, &config);
            let (stood, turned) = (screen, screen.turned);
            // To it, a little past it and back.
            look_at(&mut screen, 0.0, turned);
            look_at(&mut screen, turned, turned * 1.2);
            look_at(&mut screen, turned * 1.2, 0.0);
            assert_eq!(screen, stood, "{degrees}");
        }
    }

    #[test]
    fn it_stops_for_somebody_who_looks_at_it_while_it_comes() {
        let mut screen = Screen::detached(EYE, 0.0, &config());
        let turned = screen.turned;
        // Away from it, and it comes along.
        look_at(&mut screen, 0.0, 1.8);
        assert!((turn(1.8, screen.heading) - turned).abs() < 0.03, "{screen:?}");
        // It has just set out when they look for it.
        look_at(&mut screen, 1.8, 1.8 + turned);
        let mut coming = screen;
        (0..10).for_each(|_| coming.follow(EYE, 3.0, false, 0.011));
        look_at(&mut coming, 3.0, 3.0 + turned * 1.1);
        assert!(turn(coming.heading, 3.0 + turned).abs() < 0.15, "{coming:?}");
        // Somebody who turns far past it has it in view at the end too.
        look_at(&mut screen, 1.8 + turned, -1.5);
        assert!(turn(-1.5, screen.heading).abs() < 1.1, "{screen:?}");
    }

    #[test]
    fn on_a_hand_it_is_above_the_controller_whatever_its_size() {
        let mut desktop = DesktopConfig::default();
        for width in [0.15, 0.3, 0.7] {
            desktop.hand.width = width;
            let surface = on_hand(16.0 / 9.0, &desktop);
            let facing = surface.placement.rotation() * Vec3::Z;
            assert!(strip_on_hand(&surface).point(Vec2::new(0.5, STRIP_BUTTONS / STRIP.y)).y > 0.045, "the controller is free");
            assert!(surface.point(Vec2::new(0.5, 1.0)).y < 0.12, "and it isn't far above that");
            assert!(facing.y > 0.4 && facing.z > 0.6, "{facing}");
            assert_eq!(surface.size.x, width);
        }
        desktop.hand.lean = 0.0;
        assert!((on_hand(1.0, &desktop).placement.rotation() * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-6));
    }

    /// Screens of every kind with what is below them, and the eye that looks
    /// at them.
    fn screens() -> Vec<(Surface, Surface, f32)> {
        let mut all = Vec::new();
        for aspect in [16.0 / 9.0, 9.0 / 16.0, 32.0 / 9.0] {
            for bend in [0.0, 0.35, 1.0] {
                let mut config = config();
                for width in [1.5, 4.0, 8.0] {
                    config.desktop.theater.width = width;
                    let screen = Screen::theater(&Placement::new(EYE, Quat::from_rotation_y(0.8)), &config.desktop);
                    let surface = screen.surface(aspect, bend);
                    all.push((surface, screen.strip(&surface), surface.placement.translation().distance(EYE)));
                }
                for (width, away) in [(0.3, 0.4), (0.3, 1.15), (0.5, 1.15), (1.0, 1.15), (1.0, 6.0), (4.0, 3.0), (4.0, 0.4)] {
                    for (lift, turn) in [(-1.2, 0.0), (-0.08, -58.0), (0.6, 120.0), (2.0, -170.0)] {
                        config.desktop.detached.width = width;
                        config.desktop.detached.place = Some(DetachedPlace { turn, lift, away });
                        let screen = Screen::detached(EYE, 0.4, &config);
                        let surface = screen.surface(aspect, bend);
                        all.push((surface, screen.strip(&surface), surface.placement.translation().distance(EYE)));
                    }
                }
            }
            for (width, lean) in [(0.15, 0.0), (0.3, 35.0), (0.7, 90.0)] {
                let mut desktop = DesktopConfig::default();
                (desktop.hand.width, desktop.hand.lean) = (width, lean);
                let surface = on_hand(aspect, &desktop);
                all.push((surface, strip_on_hand(&surface), ON_HAND_AWAY));
            }
        }
        all
    }

    #[test]
    fn the_buttons_are_right_under_every_screen_as_if_it_went_on_there() {
        for (screen, strip, away) in screens() {
            let what = format!("{screen:?} {strip:?}");
            let point = METRES_PER_POINT * away.max(0.3) / DashboardConfig::default().distance;
            // Right under it: 8 to 10 points of the dashboard, straight down.
            let gap = strip.point(TOP) - screen.point(Vec2::new(0.5, 1.0));
            assert!((7.99..10.01).contains(&(gap.length() / point)), "{} points: {what}", gap.length() / point);
            assert!(gap.normalize().dot(screen.placement.rotation() * Vec3::NEG_Y) > 0.9999, "{what}");
            // In its middle, turned as it is, and flat or bent like it.
            assert!(strip.placement.rotation().angle_between(screen.placement.rotation()) < 1e-3, "{what}");
            let ends = [0.0, 1.0].map(|x| strip.point(Vec2::new(x, 0.0)).distance(screen.point(Vec2::new(x, 1.0))));
            assert!((ends[0] - ends[1]).abs() < 1e-3, "{what}");
            for uv in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE, HANDLE] {
                // From in front of it, where a ray meets its plane from.
                let front = screen.placement.translation() + screen.placement.rotation() * Vec3::Z * 0.05;
                let way = strip.point(uv) - front;
                let hit = screen.meet(&Ray { origin: front, direction: way.normalize() }).unwrap_or_else(|| panic!("{uv} of {what}"));
                assert!((hit.distance - way.length()).abs() < 2e-3 && hit.uv.y > 0.999, "{uv} is not in the plane of it: {what}");
            }
        }
    }

    #[test]
    fn the_buttons_are_as_large_to_the_eye_as_on_the_dashboard_and_little_smaller_below_a_small_screen() {
        let whole = STRIP.x * METRES_PER_POINT / DashboardConfig::default().distance;
        for (screen, strip, away) in screens() {
            let (size, all) = (strip.size.x, whole * away.max(0.3));
            assert!(size <= all * 1.001 && size >= all * STRIP_SMALLEST * 0.999, "{size} of {all}");
            assert!(size <= (screen.size.x * 1.001).max(all * STRIP_SMALLEST * 1.001), "wider than the screen for nothing: {size} {screen:?}");
            assert!((strip.size.x / strip.size.y - STRIP.x / STRIP.y).abs() < 1e-3);
        }
    }

    #[test]
    fn the_handle_of_a_screen_nobody_has_moved_is_never_in_the_floor() {
        let mut config = config();
        for aspect in [16.0 / 9.0, 9.0 / 16.0, 0.3] {
            for width in [0.3, 1.0, *DETACHED_WIDTH_RANGE.end()] {
                config.desktop.detached.width = width;
                let screen = Screen::detached(EYE, 0.0, &config);
                let surface = screen.surface(aspect, 0.0);
                let low = screen.strip(&surface).point(LOWER_END).y - EYE.y;
                let middle = surface.placement.translation().y - EYE.y;
                let what = format!("{width} {aspect}: {low} {middle}");
                assert!(low > STRIP_LOWEST - 2e-3 && faces(&surface, EYE), "{what}");
                // It is raised only when it has to be, and no higher.
                assert!((middle - BESIDE.lift).abs() < 1e-4 || middle > BESIDE.lift && low < STRIP_LOWEST + 2e-3, "{what}");
            }
        }
        // The usual one stays where it always was.
        config = self::config();
        let usual = Screen::detached(EYE, 0.0, &config).surface(16.0 / 9.0, 0.35).placement.translation();
        assert!((usual.y - EYE.y - BESIDE.lift).abs() < 1e-5);
    }

    #[test]
    fn somebody_who_has_stood_up_takes_it_from_where_it_is() {
        // It stands as low as it may for somebody who sits.
        let (seated, standing) = (Vec3::new(1.0, 1.2, 2.0), Vec3::new(1.0, 1.7, 2.0));
        let mut screen = Screen::theater(&Placement::new(seated, Quat::IDENTITY), &DesktopConfig::default());
        let shape = (USUAL, 0.3);
        let (before, handle) = (screen.surface(USUAL, 0.3).placement, strip(&screen, shape).point(HANDLE));
        let (mut grip, ray) = grab(&mut screen, DesktopView::Theater, shape, standing, standing, HANDLE);
        grip.follow(&mut screen, &ray, Vec2::ZERO, 0.011);
        assert!(strip(&screen, shape).point(HANDLE).distance(handle) < 0.02);
        let after = screen.surface(USUAL, 0.3).placement;
        assert!(after.translation().distance(before.translation()) < 0.01, "{} {}", before.translation(), after.translation());
        assert!(after.rotation().angle_between(before.rotation()) < 0.02);
    }

    #[test]
    fn a_keyboard_for_a_screen_is_before_it_and_leaves_its_buttons_in_view() {
        let head = Placement::new(EYE, Quat::from_rotation_y(0.4));
        let config = config();
        for (place, width, lowered) in [(BESIDE, 1.0, false), (DetachedPlace { lift: -0.35, ..BESIDE }, 1.0, true), (BESIDE, 0.3, false)] {
            let config = {
                let mut config = config.clone();
                (config.desktop.detached.place, config.desktop.detached.width) = (Some(place), width);
                config
            };
            let screen = Screen::detached(EYE, 0.4, &config);
            let surface = screen.surface(16.0 / 9.0, 0.35);
            let (middle, end) = (surface.placement.translation(), screen.strip(&surface).point(LOWER_END));
            let stand = crate::placement::Stand::to_type_on(middle, end, &head, &config);
            let keyboard = crate::placement::Arrangement::new(&stand, &config, 1.0).keyboard;
            let steep = |place: Vec3| (place.y - EYE.y) / seen_from(EYE, place).2;
            assert!(steep(keyboard.point(Vec2::new(0.5, 0.0))) <= steep(end) + 1e-3, "{place:?} {width}");
            assert!(turn(seen_from(EYE, middle).0, seen_from(EYE, keyboard.point(Vec2::splat(0.5))).0).abs() < 1e-3);
            assert_eq!(stand.lift < 0.0, lowered, "{stand:?}");
        }
    }

    #[test]
    fn the_corner_is_at_the_screen_and_never_on_the_buttons() {
        for (width, away) in [(0.3, 0.4), (0.3, 1.15), (0.5, 1.15), (0.7, 1.15), (1.0, 1.15), (4.0, 3.0)] {
            let mut config = config();
            config.desktop.detached.width = width;
            config.desktop.detached.place = Some(DetachedPlace { away, ..BESIDE });
            let screen = Screen::detached(EYE, 0.0, &config);
            let surface = screen.surface(1.6, 0.35);
            let (corner, strip) = (screen.corner(&surface), screen.strip(&surface));
            assert!(corner.point(Vec2::splat(0.5)).distance(surface.point(Vec2::ONE)) < 0.02 * away, "{width}");
            // The line of its picture ends at 0.82 of it, and the first button
            // is a few points inside of their space.
            let (low, left) = (strip.meet(&towards(corner.point(Vec2::new(0.2, 0.82)))), corner.point(Vec2::new(0.1, 0.82)));
            let (low, left) = (low.unwrap().uv, strip.meet(&towards(left)).unwrap().uv);
            assert!(low.y < TOP.y || left.x > 1.0 - 9.0 / STRIP.x, "{width}: {low} {left}");
        }
    }

    fn towards(place: Vec3) -> Ray {
        Ray { origin: EYE, direction: (place - EYE).normalize() }
    }
}
