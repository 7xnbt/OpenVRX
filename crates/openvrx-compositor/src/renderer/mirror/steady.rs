//! A camera that follows the head without its trembling.
//!
//! The VR View is seen by somebody who sits still, so what the head does without
//! being noticed shows as shaking.  Its picture is therefore turned to where a
//! camera looks that is dragged along by the head:
//!
//! * Close to where the head looks, in the dead zone, it hardly moves.
//! * Farther away it catches up, the faster the farther it is, and faster still
//!   where the image of the headset is about to end.
//! * It never gets so far away that the image ends in the picture.  How far that
//!   is depends on how much is cut off around it.
//!
//! All of it depends on the time that passes and not on how many pictures there
//! are of it.

use glam::{Quat, Vec3};
use openvrx_ipc::shared::{MirrorRequest, MIRROR_UPRIGHT};

/// Time that is calculated at once.
const STEP_NS: u64 = 2_000_000;
/// After a pause of this length the camera begins anew.
const PAUSE_NS: u64 = 250_000_000;
/// A head doesn't turn faster, in radians per second, nor by less than this at
/// once when it seems to: the tracking has jumped.
const FASTEST: f32 = 26.0;
const LEAST_JUMP: f32 = 0.09;
/// The most that is cut off, of 1.
const MOST_MARGIN: f32 = 0.45;
/// How much closer the picture may come so that it can be level, as a part of
/// its size, and how long it takes for most of that, in seconds.
const CLOSEST: f32 = 0.66;
const CLOSER_S: f32 = 0.25;
/// The horizon is level up to the first tilt of the head, in radians, and goes
/// along with the head from the second on: who lies on the side wants to see it
/// that way.
const TILTS: [f32; 2] = [0.44, 1.66];
/// How fast it changes between the two, in seconds, however fast the head does.
const LETS_GO_S: f32 = 0.12;
/// Farther than this from the head, in radians, the camera never is.
const FARTHEST: f32 = 1.0;

/// How the camera follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// Angle by which the head can turn away before it follows quickly.
    pub dead_zone: f32,
    /// How much of the way it makes up for, per second, inside of that.
    pub inside: f32,
    /// And outside.
    pub outside: f32,
    /// The horizon stays level.
    pub upright: bool,
    /// The part of the picture's width that is left when the rest is cut off.
    pub keeps: f32,
}

impl Tuning {
    /// As the viewer wants it.  It can ask for anything.
    pub fn of(request: &MirrorRequest) -> Self {
        let within = |value: f32, most: f32| if value.is_finite() { value.clamp(0.0, most) } else { 0.0 };
        Self {
            dead_zone: within(request.dead_zone, 30.0).to_radians(),
            inside: within(request.speed_inside, 200.0),
            outside: within(request.speed_outside, 200.0),
            upright: request.flags & MIRROR_UPRIGHT != 0,
            keeps: 1.0 - within(request.margin, MOST_MARGIN),
        }
    }
}

/// How the picture is to be drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Held {
    /// From the camera to the head.
    pub turn: Quat,
    /// The size of its window, of 1.
    pub scale: f32,
}

/// The camera.
#[derive(Debug, Clone, Copy, Default)]
pub struct Steady {
    now: Option<State>,
}

#[derive(Debug, Clone, Copy)]
struct State {
    at_ns: u64,
    /// Where it looks.
    view: Quat,
    /// Where it was to look.
    goal: Quat,
    /// See [`CLOSEST`].
    closer: f32,
    /// How level the horizon is, and by what angle that leaves it tilted.
    level: Level,
    left: f32,
}

/// How much of the head's tilt is taken out, from 0 to 1, and how fast that
/// changes, per second.
#[derive(Debug, Clone, Copy)]
struct Level {
    part: f32,
    speed: f32,
}

impl Level {
    /// As it is to be for a head that looks there.
    fn of(head: Quat) -> Self {
        let tilt = tilt_of(head).map_or(0.0, |(_, tilt)| tilt.abs());
        Self { part: 1.0 - soft((tilt - TILTS[0]) / (TILTS[1] - TILTS[0])), speed: 0.0 }
    }

    /// Go on towards another one for this many seconds, without a jerk.
    fn towards(self, goal: Self, seconds: f32) -> Self {
        let pull = 1.0 / LETS_GO_S;
        let (off, rest) = (self.part - goal.part, (-pull * seconds).exp());
        let push = (self.speed + pull * off) * seconds;
        Self { part: (goal.part + (off + push) * rest).clamp(0.0, 1.0), speed: (self.speed - pull * push) * rest }
    }
}

impl Steady {
    /// Begin anew with the next picture.
    pub fn forget(&mut self) {
        self.now = None;
    }

    /// Go on to the picture of `at_ns`.  `head` is the pose it was drawn for,
    /// `goal` where the camera should look: there, or where the head will soon
    /// be.  `fits` says whether a window turned like this and of this size lies
    /// in the image.
    pub fn follow(&mut self, head: Quat, goal: Quat, at_ns: u64, tuning: &Tuning, fits: impl Fn(Quat, f32) -> bool) -> Held {
        let to_head = head.inverse();
        // A head that is tilted needs a smaller window for a level picture.
        let room = |level: Level| {
            let level = to_head * levelled(head, level.part);
            if tuning.upright { super::framing::largest(CLOSEST, 1.0, |scale| fits(level, scale)) } else { 1.0 }
        };
        let aim = |level: Level| if tuning.upright { levelled(goal, level.part) } else { goal };
        let now = Level::of(goal);
        let last = self.now.and_then(|last| {
            let passed_ns = at_ns.saturating_sub(last.at_ns);
            let level = last.level.towards(now, passed_ns.min(PAUSE_NS) as f32 / 1e9);
            let turned = rotation(last.goal.inverse() * aim(level)).length();
            (passed_ns < PAUSE_NS && turned < LEAST_JUMP.max(FASTEST * passed_ns as f32 / 1e9)).then_some((last, level))
        });
        let left = |level: Level| if tuning.upright { left_tilted(goal, level.part) } else { (0.0, 0.0) };
        let mut state = match last {
            Some((mut last, level)) => {
                // The camera doesn't drag behind while it lets go of the horizon:
                // that is soft already.
                let (tilt, along) = left(level);
                let on = Quat::from_axis_angle(goal * Vec3::NEG_Z, (last.left - tilt) * along);
                (last.view, last.goal) = ((on * last.view).normalize(), (on * last.goal).normalize());
                State { level, left: tilt, ..catch_up(last, to_head, aim(level), at_ns, tuning, room(level), &fits) }
            }
            None => State { at_ns, view: aim(now), goal: aim(now), closer: room(now), level: now, left: left(now).0 },
        };
        let goal = state.goal;
        let scale = state.closer * tuning.keeps;
        let mut turn = (to_head * state.view).normalize();
        if !fits(turn, scale) {
            // Back to where there is still something to show, on the shortest way.
            let straight = to_head * goal;
            let from = if fits(straight, scale) { straight } else { Quat::IDENTITY };
            let away = rotation(from.inverse() * turn);
            // Not quite to the edge, where rounding decides.
            let part = super::framing::largest(0.0, 1.0, |part| fits(from * turned(away * part), scale)) * 0.999;
            turn = (from * turned(away * part)).normalize();
            state.view = (head * turn).normalize();
        }
        self.now = Some(state);
        Held { turn, scale }
    }
}

/// Where the camera is at `at_ns`, when the goal has moved evenly since.
fn catch_up(last: State, to_head: Quat, goal: Quat, at_ns: u64, tuning: &Tuning, room: f32, fits: &impl Fn(Quat, f32) -> bool) -> State {
    let passed_ns = at_ns.saturating_sub(last.at_ns);
    let passed = passed_ns as f32 / 1e9;
    // At once as close as it has to be: a level picture that doesn't fit yet
    // would tilt, and jump back a moment later.  Not quite to the edge, where
    // rounding decides.
    let closer = (last.closer + (room - last.closer) * (1.0 - (-passed / CLOSER_S).exp())).min(room / tuning.keeps * 0.999);
    // How far away it could be in the direction it is.
    let away = rotation(goal.inverse() * last.view).try_normalize().unwrap_or(Vec3::Y);
    let straight = to_head * goal;
    let reach = super::framing::largest(0.0, FARTHEST, |angle| fits(straight * turned(away * angle), closer * tuning.keeps)).max(1e-4);
    let dead_zone = tuning.dead_zone.min(reach * 0.5);
    let steps = passed_ns.div_ceil(STEP_NS).max(1);
    let step = passed / steps as f32;
    let mut view = last.view;
    for n in 1..=steps {
        let goal = last.goal.slerp(goal, n as f32 / steps as f32);
        let away = rotation(goal.inverse() * view);
        let angle = away.length();
        let hurry = 1.0 / (1.0 - (angle / reach).min(0.95));
        let beyond = (angle - dead_zone).max(0.0) / angle.max(1e-9);
        let speed = tuning.inside + tuning.outside * hurry * beyond;
        view = goal * turned(away * (-speed * step).exp());
    }
    State { at_ns, view: view.normalize(), goal, closer, ..last }
}

/// A rotation as its axis times its angle, exact for the smallest ones too.
fn rotation(q: Quat) -> Vec3 {
    let q = if q.w < 0.0 { -q } else { q };
    let sine = q.xyz().length();
    if sine < 1e-9 {
        return q.xyz() * 2.0;
    }
    q.xyz() / sine * (2.0 * sine.atan2(q.w))
}

fn turned(rotation: Vec3) -> Quat {
    Quat::from_scaled_axis(rotation)
}

/// The middle of some orientations that are close to each other.
pub fn middle(of: impl IntoIterator<Item = Quat>) -> Option<Quat> {
    let mut of = of.into_iter();
    let first = of.next()?;
    let sum = of.fold(first, |sum, q| if first.dot(q) < 0.0 { sum - q } else { sum + q });
    Some(sum.normalize())
}

/// From 0 to 1 without an edge.
fn soft(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// Where a head looks, and by what angle it is tilted to the side.  Straight up
/// and down there is none.
fn tilt_of(head: Quat) -> Option<(Vec3, f32)> {
    let (ahead, up) = (head * Vec3::NEG_Z, head * Vec3::Y);
    let level = (Vec3::Y - ahead * ahead.y).try_normalize()?;
    Some((ahead, ahead.dot(up.cross(level)).atan2(up.dot(level))))
}

/// The same direction with this part of the tilt taken out.  Somebody who looks
/// at the floor has no horizon.
fn levelled(head: Quat, part: f32) -> Quat {
    let Some((ahead, tilt)) = tilt_of(head) else { return head };
    (Quat::from_axis_angle(ahead, tilt * part * horizon_of(ahead)) * head).normalize()
}

/// How much of a horizon there is in this direction, from 0 to 1.
fn horizon_of(ahead: Vec3) -> f32 {
    soft((Vec3::new(ahead.x, 0.0, ahead.z).length() - 0.2) / 0.25)
}

/// The tilt that [`levelled`] leaves, and how much the camera goes along with
/// what changes about it, from 0 to 1.  A head that is free, or looks at the
/// floor, is steadied like in any other direction.
fn left_tilted(head: Quat, part: f32) -> (f32, f32) {
    let Some((ahead, tilt)) = tilt_of(head) else { return (0.0, 0.0) };
    let horizon = horizon_of(ahead);
    (tilt * (1.0 - part * horizon), soft(part * 5.0) * horizon)
}

#[cfg(test)]
mod tests {
    use super::super::framing::{scaled, tests::eye, Eye, Window};
    use super::*;
    use openvrx_ipc::shared::MIRROR_STEADY;

    const MILD: MirrorRequest = MirrorRequest {
        view: 0,
        width: 1920,
        height: 1080,
        fps: 240,
        flags: MIRROR_STEADY,
        zoom: 1.0,
        margin: 0.1,
        dead_zone: 1.0,
        speed_inside: 1.5,
        speed_outside: 8.0,
        latency_ms: 0,
    };

    struct Trial {
        eyes: [Eye; 2],
        windows: [Window; 2],
        tuning: Tuning,
        camera: Steady,
        /// The highest part of the way to the border that was used.
        shown: Vec<Quat>,
    }

    impl Trial {
        fn new(request: MirrorRequest) -> Self {
            // Panels turned outwards by five degrees each, and round lenses.
            let eyes = [eye(0.087, 0.1, true), eye(-0.087, -0.1, true)];
            let windows = [0, 1].map(|n: usize| eyes[n].window(&request, 16.0 / 9.0));
            Self { eyes, windows, tuning: Tuning::of(&request), camera: Steady::default(), shown: Vec::new() }
        }

        fn fits(&self, turn: Quat, scale: f32) -> bool {
            self.eyes.iter().zip(&self.windows).all(|(eye, window)| eye.holds(eye.cant.inverse() * turn * window.plane, scaled(window.edges, scale)))
        }

        /// Let the head move for some seconds, and return where the picture
        /// looks at each refresh.  No border may show, ever.
        fn watch(&mut self, hz: u64, seconds: f32, head: impl Fn(f32) -> Quat) -> Vec<Quat> {
            self.shown.clear();
            for n in 0..(seconds * hz as f32) as u64 {
                let at_ns = 1_000_000_000 + n * 1_000_000_000 / hz;
                let head = head(n as f32 / hz as f32);
                let mut camera = self.camera;
                let held = camera.follow(head, head, at_ns, &self.tuning, |turn, scale| self.fits(turn, scale));
                self.camera = camera;
                assert!(self.fits(held.turn, held.scale), "a border shows at refresh {n}: {held:?}");
                self.shown.push(head * held.turn);
            }
            self.shown.clone()
        }
    }

    /// How much an orientation changes from one refresh to the next, in degrees
    /// per second, after the first half second.
    fn shaking(shown: &[Quat], hz: u64) -> f32 {
        let speeds: Vec<f32> = shown.windows(2).skip(hz as usize / 2).map(|two| rotation(two[0].inverse() * two[1]).length() * hz as f32).collect();
        (speeds.iter().map(|speed| speed * speed).sum::<f32>() / speeds.len() as f32).sqrt().to_degrees()
    }

    /// What a head does that keeps still: it trembles eight times a second and
    /// sways slowly.
    fn still(t: f32) -> Quat {
        let wave = |hz: f32, degrees: f32, shift: f32| (t * hz * std::f32::consts::TAU + shift).sin() * degrees.to_radians();
        Quat::from_rotation_y(wave(8.3, 0.12, 0.0) + wave(0.4, 0.4, 1.0))
            * Quat::from_rotation_x(wave(7.1, 0.15, 2.0) + wave(0.3, 0.3, 0.5))
            * Quat::from_rotation_z(wave(6.7, 0.1, 4.0))
    }

    #[test]
    fn a_trembling_head_gives_a_steady_picture_at_every_rate() {
        for hz in [90, 120, 144] {
            let head: Vec<Quat> = (0..hz * 6).map(|n| still(n as f32 / hz as f32)).collect();
            let shown = Trial::new(MILD).watch(hz, 6.0, still);
            let (before, after) = (shaking(&head, hz), shaking(&shown, hz));
            println!("{hz} Hz: {before:.2} degrees per second without, {after:.2} with");
            assert!(after < before * 0.1, "{hz} Hz: {after} instead of {before}");
        }
    }

    #[test]
    fn the_tremble_is_smaller_while_the_head_turns_too() {
        let slowly = |t: f32| Quat::from_rotation_y(t * 0.15);
        let head: Vec<Quat> = (0..90 * 6).map(|n| slowly(n as f32 / 90.0) * still(n as f32 / 90.0)).collect();
        let shown = Trial::new(MILD).watch(90, 6.0, |t| slowly(t) * still(t));
        // What is left when the even turn is taken out.
        let rest = |path: &[Quat]| -> Vec<Quat> { path.iter().enumerate().map(|(n, q)| slowly(n as f32 / 90.0).inverse() * *q).collect() };
        let (before, after) = (shaking(&rest(&head), 90), shaking(&rest(&shown), 90));
        println!("{before:.2} degrees per second without, {after:.2} with");
        assert!(after < before * 0.5, "{after} instead of {before}");
        let behind = rotation(shown[539].inverse() * head[539]).length().to_degrees();
        assert!(behind < 3.0, "it follows, {behind} degrees behind");
    }

    #[test]
    fn it_does_the_same_at_every_rate() {
        // Looks around, quickly and slowly.
        let around = |t: f32| Quat::from_rotation_y((t * 1.7).sin() * 0.8) * Quat::from_rotation_x((t * 2.3).sin() * 0.3);
        let slow = Trial::new(MILD).watch(90, 4.0, around);
        for hz in [120u64, 144, 30] {
            let other = Trial::new(MILD).watch(hz, 4.0, around);
            for second in 1..4 {
                let off = rotation(slow[second * 90].inverse() * other[second * hz as usize]).length().to_degrees();
                assert!(off < 0.25, "{hz} Hz differs by {off} degrees after {second} s");
            }
        }
    }

    #[test]
    fn no_border_shows_however_the_head_moves() {
        let wild = |t: f32| {
            Quat::from_rotation_y((t * 3.1).sin() * 2.0) * Quat::from_rotation_x((t * 4.7).sin() * 1.2) * Quat::from_rotation_z((t * 2.9).sin() * 1.4)
        };
        for flags in [MIRROR_STEADY, MIRROR_STEADY | MIRROR_UPRIGHT, MIRROR_STEADY | openvrx_ipc::shared::MIRROR_SYMMETRIC] {
            for margin in [0.0, 0.04, 0.3] {
                Trial::new(MirrorRequest { flags, margin, dead_zone: 9.0, ..MILD }).watch(90, 8.0, wild);
            }
        }
    }

    #[test]
    fn a_jump_of_the_tracking_is_a_cut_and_not_a_pan() {
        let mut trial = Trial::new(MILD);
        let turned = |t: f32| if t < 1.0 { Quat::IDENTITY } else { Quat::from_rotation_y(2.0) };
        let shown = trial.watch(90, 2.0, turned);
        assert!(rotation(shown[89]).length() < 1e-4);
        assert!(rotation(Quat::from_rotation_y(2.0).inverse() * shown[90]).length() < 1e-4, "at once, right in the middle");
    }

    #[test]
    fn the_horizon_is_level_while_the_head_is_tilted() {
        let tilted = |t: f32| Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.2) * Quat::from_rotation_z((t * 0.7).min(0.35));
        let mut trial = Trial::new(MirrorRequest { flags: MIRROR_STEADY | MIRROR_UPRIGHT, ..MILD });
        let shown = trial.watch(90, 4.0, tilted);
        let tilt = |q: Quat| (q * Vec3::X).y.asin().to_degrees();
        assert!(tilt(shown[359]).abs() < 0.1, "{}", tilt(shown[359]));
        assert!(tilt(Trial::new(MILD).watch(90, 4.0, tilted)[359]).abs() > 17.0, "only when it is wanted");
        // Straight down there is no horizon.
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        assert!(rotation(down.inverse() * levelled(down, 1.0)).length() < 1e-3);
    }

    /// Somebody tilts the head until they lie on the side, and comes back: the
    /// picture stops being level, and is again, without a jerk.
    #[test]
    fn the_horizon_goes_along_softly_when_the_head_tilts_far() {
        for seconds in [0.35, 0.8, 2.0] {
            let soft = |t: f32| t.clamp(0.0, 1.0).powi(2) * (3.0 - 2.0 * t.clamp(0.0, 1.0));
            let tilt = |t: f32| 100.0 * (soft((t - 0.5) / seconds) - soft((t - 4.0) / seconds));
            let head = |t: f32| Quat::from_rotation_y(0.3) * Quat::from_rotation_z(tilt(t).to_radians());
            let mut trial = Trial::new(MirrorRequest { flags: MIRROR_STEADY | MIRROR_UPRIGHT, ..MILD });
            let shown = trial.watch(90, 7.5, head);
            let roll = |q: &Quat| {
                let (x, y) = (*q * Vec3::X, *q * Vec3::Y);
                x.y.atan2(y.y).to_degrees()
            };
            let rolls: Vec<f32> = shown.iter().map(roll).collect();
            let speeds: Vec<f32> = rolls.windows(2).map(|two| (two[1] - two[0]) * 90.0).collect();
            let fastest = speeds.iter().fold(0f32, |most, speed| most.max(speed.abs()));
            let jerk = speeds.windows(2).map(|two| (two[1] - two[0]).abs()).fold(0f32, f32::max);
            let own = 150.0 / seconds;
            println!("{seconds} s: at most {fastest:.0} degrees per second, head {own:.0}, and {jerk:.1} more from one refresh to the next");
            assert!((rolls[350] - 100.0).abs() < 1.0, "on the side it's seen that way: {}", rolls[350]);
            assert!(rolls[674].abs() < 0.2, "and it is level again: {}", rolls[674]);
            assert!(fastest < own * 2.2, "{seconds} s: {fastest}");
            assert!(jerk < own * 0.18, "{seconds} s: {jerk}");
        }
    }

    #[test]
    fn who_knows_where_the_head_goes_stays_closer_to_it() {
        // Turns to the side within a third of a second.
        let turn = |t: f32| Quat::from_rotation_y(((t - 1.0) * 3.0).clamp(0.0, 1.0) * 0.12);
        let worst = |ahead: f32| {
            let trial = Trial::new(MirrorRequest { margin: 0.3, ..MILD });
            let mut camera = Steady::default();
            let mut worst = 0f32;
            for n in 0..180u64 {
                let t = n as f32 / 90.0;
                let goal = middle((0..=9).map(|k| turn(t + ahead * k as f32 / 9.0))).unwrap();
                let held = camera.follow(turn(t), goal, 1 + n * 11_111_111, &trial.tuning, |turn, scale| trial.fits(turn, scale));
                worst = worst.max(rotation(held.turn).length().to_degrees());
            }
            worst
        };
        let (without, with) = (worst(0.0), worst(0.1));
        assert!(with < without * 0.75, "{with} instead of {without}");
    }

    #[test]
    fn whatever_a_viewer_asks_for_is_brought_into_limits() {
        let odd = MirrorRequest { margin: 7.0, dead_zone: f32::NAN, speed_inside: f32::INFINITY, speed_outside: -3.0, ..MILD };
        assert_eq!(Tuning::of(&odd), Tuning { dead_zone: 0.0, inside: 0.0, outside: 0.0, upright: false, keeps: 1.0 - MOST_MARGIN });
    }
}
