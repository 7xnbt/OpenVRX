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
        let goal = if tuning.upright { levelled(goal) } else { goal };
        // A head that is tilted needs a smaller window for a level picture.
        let room = if tuning.upright {
            let level = to_head * levelled(head);
            super::framing::largest(CLOSEST, 1.0, |scale| fits(level, scale))
        } else {
            1.0
        };
        let last = self.now.filter(|last| {
            let passed_ns = at_ns.saturating_sub(last.at_ns);
            let turned = rotation(last.goal.inverse() * goal).length();
            passed_ns < PAUSE_NS && turned < LEAST_JUMP.max(FASTEST * passed_ns as f32 / 1e9)
        });
        let mut state = match last {
            Some(last) => self::catch_up(last, to_head, goal, at_ns, tuning, room, &fits),
            None => State { at_ns, view: goal, goal, closer: room },
        };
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
    let closer = last.closer + (room - last.closer) * (1.0 - (-passed / CLOSER_S).exp());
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
    State { at_ns, view: view.normalize(), goal, closer }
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

/// The same direction with the horizon level.  Somebody who looks at the floor
/// has no horizon, and who lies on the side wants to see it that way.
fn levelled(head: Quat) -> Quat {
    let (ahead, up) = (head * Vec3::NEG_Z, head * Vec3::Y);
    let Some(level) = (Vec3::Y - ahead * ahead.y).try_normalize() else { return head };
    let tilt = ahead.dot(up.cross(level)).atan2(up.dot(level));
    let along = Vec3::new(ahead.x, 0.0, ahead.z).length();
    let seen = ((along - 0.2) / 0.25).clamp(0.0, 1.0);
    let quarter = std::f32::consts::FRAC_PI_4;
    let undone = if tilt.abs() <= quarter { tilt } else { tilt.signum() * (2.0 * quarter - tilt.abs()).max(0.0) };
    (Quat::from_axis_angle(ahead, undone * seen * seen * (3.0 - 2.0 * seen)) * head).normalize()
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
        assert!(rotation(down.inverse() * levelled(down)).length() < 1e-3);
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
