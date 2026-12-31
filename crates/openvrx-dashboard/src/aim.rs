//! Steadies what hands do.
//!
//! Hands tremble, and tracking adds a little noise of its own: with
//! lighthouses about a third of a millimetre and a few hundredths of a
//! degree, which is a lot at the end of a beam.  The filters here take that
//! out at rest and follow a moving hand without a delay.
//!
//! What counts as moving is a speed that is measured *with its direction*
//! and averaged over time.  Noise goes to and fro and averages out; its
//! length alone never would, and a hand at rest would seem to move.

use std::collections::VecDeque;
use std::f32::consts::TAU;

use glam::{Quat, Vec3};
use openvrx_config::Steadiness;
use openvrx_ipc::shared::Placement;

use crate::geometry::Ray;

/// Noise is told apart from moving by averaging the speed below this many
/// hertz.
const SPEED: f32 = 3.0;
/// The speed a hand at rest seems to have even so, with the noise of
/// lighthouses: metres and radians per second.
const REST: (f32, f32) = (0.01, 0.015);

/// How a filter behaves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// What passes at rest, in hertz.
    calm: f32,
    /// By how many hertz that rises for each unit per second.
    lively: f32,
    /// What is left of the noise in the speed: slower than this is at rest.
    rest: f32,
    /// Farther behind than this it hurries, because the hand has clearly
    /// moved: metres or radians.
    reach: f32,
}

/// Goes a part of the way in `seconds`, the same whatever the refresh rate.
fn part(hertz: f32, seconds: f32) -> f32 {
    1.0 - (-TAU * hertz * seconds).exp()
}

impl Tuning {
    /// What passes when something moves this fast and is this far off.
    fn hertz(&self, speed: f32, off: f32) -> f32 {
        self.calm + self.lively * (speed - self.rest).max(0.0) + 12.0 * (off / self.reach - 1.0).max(0.0)
    }
}

/// How the pointer is steadied: its place, its direction, and by what angle
/// a hand may turn with the trigger pulled before it counts as dragging.
/// `None` for not at all.
fn tuning(steadiness: Steadiness) -> Option<(Tuning, Tuning, f32)> {
    let make = |origin: f32, direction: f32, lively: f32, hold: f32| {
        let origin = Tuning { calm: origin, lively: 60.0, rest: REST.0, reach: 0.012 };
        Some((origin, Tuning { calm: direction, lively, rest: REST.1, reach: 0.008 }, hold.to_radians()))
    };
    match steadiness {
        Steadiness::Off => None,
        Steadiness::Low => make(3.0, 3.0, 40.0, 0.7),
        Steadiness::Normal => make(1.5, 1.2, 30.0, 1.2),
        Steadiness::High => make(0.8, 0.5, 20.0, 2.0),
    }
}

/// Steadies a point or a direction.
#[derive(Debug, Clone, Copy)]
pub struct Smooth {
    value: Vec3,
    before: Vec3,
    speed: Vec3,
}

impl Smooth {
    /// Start there.
    pub fn at(value: Vec3) -> Self {
        Self { value, before: value, speed: Vec3::ZERO }
    }

    /// Where it is steadied to when it is measured at `value`, `seconds`
    /// after the last time.
    pub fn next(&mut self, value: Vec3, seconds: f32, tuning: &Tuning) -> Vec3 {
        let speed = (value - self.before) / seconds.max(1e-4);
        self.before = value;
        self.speed += (speed - self.speed) * part(SPEED, seconds);
        let hertz = tuning.hertz(self.speed.length(), value.distance(self.value));
        self.value = self.value.lerp(value, part(hertz, seconds));
        self.value
    }
}

/// The same for how something is turned.
#[derive(Debug, Clone, Copy)]
struct SmoothTurn {
    value: Quat,
    before: Quat,
    speed: Vec3,
}

/// The turn from one rotation to another: its axis, as long as its angle.
fn turned(from: Quat, to: Quat) -> Vec3 {
    let turn = to * from.inverse();
    (if turn.w < 0.0 { -turn } else { turn }).to_scaled_axis()
}

impl SmoothTurn {
    fn next(&mut self, value: Quat, seconds: f32, tuning: &Tuning) -> Quat {
        let speed = turned(self.before, value) / seconds.max(1e-4);
        self.before = value;
        self.speed += (speed - self.speed) * part(SPEED, seconds);
        let hertz = tuning.hertz(self.speed.length(), turned(self.value, value).length());
        self.value = self.value.slerp(value, part(hertz, seconds)).normalize();
        self.value
    }
}

/// Whether a hand is calm, so that what it holds is better kept where it was
/// steadied to than hung on the controller, which carries the noise along.
#[derive(Debug, Clone, Copy, Default)]
struct Calm(bool);

impl Calm {
    /// Metres and radians per second.  It has to be clearly faster to count
    /// as moving than to count as calm again.
    fn next(&mut self, metres: f32, radians: f32) -> bool {
        let most = if self.0 { 1.0 } else { 0.5 };
        self.0 = metres < 0.15 * most && radians < 0.7 * most;
        self.0
    }
}

/// What a steadied hand does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aim {
    /// Where it points.
    pub ray: Ray,
    /// It hardly moves.
    pub calm: bool,
}

/// The trigger is being pulled from here on.
const SQUEEZING: f32 = 0.15;
/// Pulling a trigger tilts the hand a while before that is noticed, so a
/// click counts where the hand pointed this many seconds earlier.
const LOOK_BACK: f32 = 0.1;
/// How fast the pointer catches up with the hand after a click, in seconds.
const CATCH_UP: f32 = 0.06;
/// A hand that has moved this far is dragging, however little it turned.
const HOLD_PLACE: f32 = 0.025;

/// Holds the ray still while the trigger is pulled.
#[derive(Debug, Clone, Copy)]
struct Hold {
    anchor: Option<Ray>,
    /// From where the hand points to where the pointer is, and from where it
    /// is to where the beam starts.
    turn: Quat,
    shift: Vec3,
    /// The hand has moved on since the trigger was pulled.
    moved: bool,
}

/// The pointer of one hand.
#[derive(Debug, Clone)]
pub struct Aiming {
    origin: Smooth,
    direction: Smooth,
    calm: Calm,
    hold: Hold,
    /// Where it pointed lately, the newest last, with how long ago that is.
    lately: VecDeque<(f32, Ray)>,
}

impl Aiming {
    /// Start with a hand that points there.
    pub fn at(ray: &Ray) -> Self {
        let hold = Hold { anchor: None, turn: Quat::IDENTITY, shift: Vec3::ZERO, moved: false };
        Self { origin: Smooth::at(ray.origin), direction: Smooth::at(ray.direction), calm: Calm::default(), hold, lately: VecDeque::new() }
    }

    /// Where the pointer is when the hand points along `ray` and pulls its
    /// trigger by `squeeze`, `seconds` after the last time.
    pub fn next(&mut self, ray: &Ray, squeeze: f32, seconds: f32, steadiness: Steadiness) -> Aim {
        let Some((place, direction, hold)) = tuning(steadiness) else {
            // It goes on from here when it is turned on again.
            *self = Self::at(ray);
            return Aim { ray: *ray, calm: false };
        };
        let steadied = Ray {
            origin: self.origin.next(ray.origin, seconds, &place),
            direction: self.direction.next(ray.direction, seconds, &direction).normalize_or(ray.direction),
        };
        let calm = self.calm.next(self.origin.speed.length(), self.direction.speed.length());
        self.lately.iter_mut().for_each(|(ago, _)| *ago += seconds);
        // One that is older than needed stays, so that there always is one.
        while self.lately.get(1).is_some_and(|(ago, _)| *ago >= LOOK_BACK) {
            self.lately.pop_front();
        }
        self.lately.push_back((0.0, steadied));
        let earlier = self.lately.front().map_or(steadied, |(_, ray)| *ray);
        // A hand that sweeps along clicks where it is.
        let meant = earlier.direction.angle_between(steadied.direction) < hold * 0.6 && earlier.origin.distance(steadied.origin) < HOLD_PLACE * 0.6;
        Aim { ray: self.hold.next(&steadied, if meant { earlier } else { steadied }, squeeze, seconds, hold), calm }
    }
}

impl Hold {
    /// Where the pointer is for a hand that points along `ray`; `meant` is
    /// where it pointed before the trigger was pulled.
    fn next(&mut self, ray: &Ray, meant: Ray, squeeze: f32, seconds: f32, most: f32) -> Ray {
        let squeezing = squeeze > SQUEEZING;
        let shifted = |hold: &Self, ray: &Ray| Ray { origin: ray.origin + hold.shift, direction: (hold.turn * ray.direction).normalize() };
        match self.anchor {
            Some(anchor) if squeezing && anchor.direction.angle_between(ray.direction) <= most && anchor.origin.distance(ray.origin) <= HOLD_PLACE => {
                return anchor;
            }
            Some(anchor) => {
                (self.turn, self.shift) = (Quat::from_rotation_arc(ray.direction, anchor.direction), anchor.origin - ray.origin);
                (self.anchor, self.moved) = (None, squeezing);
            }
            None if !squeezing => self.moved = false,
            None if !self.moved => {
                let anchor = shifted(self, &meant);
                self.anchor = Some(anchor);
                return anchor;
            }
            None => {}
        }
        let part = 1.0 - (-seconds / CATCH_UP).exp();
        (self.turn, self.shift) = (self.turn.slerp(Quat::IDENTITY, part), self.shift * (1.0 - part));
        shifted(self, ray)
    }
}

/// Steadies the pose of a hand that holds something.
#[derive(Debug, Clone, Copy)]
pub struct Holding {
    place: Smooth,
    turn: SmoothTurn,
    calm: Calm,
    /// From 0 where the filter has it to 1 where the controller is.
    loose: f32,
}

impl Holding {
    /// Start there.
    pub fn at(pose: &Placement) -> Self {
        let turn = SmoothTurn { value: pose.rotation(), before: pose.rotation(), speed: Vec3::ZERO };
        Self { place: Smooth::at(pose.translation()), turn, calm: Calm::default(), loose: 0.0 }
    }

    /// Where something in the hand belongs, and whether the hand is calm.
    /// While it moves the answer goes over to the controller's own pose, so
    /// that nothing lags behind.
    pub fn next(&mut self, pose: &Placement, seconds: f32) -> (Placement, bool) {
        const PLACE: Tuning = Tuning { calm: 0.8, lively: 60.0, rest: REST.0, reach: 0.008 };
        const TURN: Tuning = Tuning { calm: 0.6, lively: 25.0, rest: REST.1, reach: 0.015 };
        let place = self.place.next(pose.translation(), seconds, &PLACE);
        let turn = self.turn.next(pose.rotation(), seconds, &TURN);
        let calm = self.calm.next(self.place.speed.length(), self.turn.speed.length());
        let way = 1.0 - (-seconds / CATCH_UP).exp();
        self.loose += (if calm { 0.0 } else { 1.0 } - self.loose) * way;
        (Placement::new(place.lerp(pose.translation(), self.loose), turn.slerp(pose.rotation(), self.loose).normalize()), calm)
    }
}

/// Steadies the eye, for what is only as large as it has to look, or follows
/// it from afar.
#[derive(Debug, Clone, Copy)]
pub struct Eye(Smooth);

impl Eye {
    /// Start there.
    pub fn at(eye: Vec3) -> Self {
        Self(Smooth::at(eye))
    }

    /// Where it is, without the noise.
    pub fn next(&mut self, eye: Vec3, seconds: f32) -> Vec3 {
        self.0.next(eye, seconds, &Tuning { calm: 0.5, lively: 25.0, rest: REST.0, reach: 0.02 })
    }
}

#[cfg(test)]
#[path = "aim/tests.rs"]
mod tests;
