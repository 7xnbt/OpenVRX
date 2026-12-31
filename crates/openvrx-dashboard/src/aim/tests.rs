//! How much the pointer and what a hand holds shake, with noise like that of
//! lighthouses: 0.3 mm and 0.03 degrees on every axis, in every picture.
//! [`Before`] is the filter that was here until version 0.1.2, to compare.

use super::*;

const PLACE_NOISE: f32 = 0.3e-3;
const TURN_NOISE: f32 = 0.03 * std::f32::consts::PI / 180.0;
/// Where the main panel is, in metres.
const PANEL: f32 = 1.05;

/// The filter of old: it measured the speed without its direction, from
/// where it was itself.
struct Before {
    value: Vec3,
    speed: f32,
    calm: f32,
    lively: f32,
}

impl Before {
    fn next(&mut self, value: Vec3, seconds: f32) -> Vec3 {
        let speed = value.distance(self.value) / seconds;
        self.speed += (speed - self.speed) * part(2.0, seconds);
        self.value = self.value.lerp(value, part(self.calm + self.lively * self.speed, seconds));
        self.value
    }
}

/// The same numbers every time, spread like noise is.
struct Noise(u64);

impl Noise {
    fn one(&mut self) -> f32 {
        let mut next = || {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        };
        // Twelve even ones together are very nearly a bell curve.
        (0..12).map(|_| next()).sum::<f32>() - 6.0
    }

    fn vector(&mut self, size: f32) -> Vec3 {
        Vec3::new(self.one(), self.one(), self.one()) * size
    }

    fn on(&mut self, pose: &Placement) -> Placement {
        let turn = Quat::from_scaled_axis(self.vector(TURN_NOISE)) * pose.rotation();
        Placement::new(pose.translation() + self.vector(PLACE_NOISE), turn.normalize())
    }
}

/// How far places are from their middle, in millimetres.
fn shake(places: &[Vec3]) -> f32 {
    let middle = places.iter().sum::<Vec3>() / places.len() as f32;
    (places.iter().map(|p| p.distance_squared(middle)).sum::<f32>() / places.len() as f32).sqrt() * 1000.0
}

fn hand() -> Placement {
    Placement::new(Vec3::new(0.2, 1.1, -0.2), Quat::from_rotation_y(0.2) * Quat::from_rotation_x(0.15))
}

/// Shake of the pointer on the panel and of the far end of the beam, before
/// and now, for a hand that is held still.
fn pointing(hz: f32, steadiness: Steadiness) -> [[f32; 2]; 2] {
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    let seconds = 1.0 / hz;
    let start = Ray::along(&hand());
    let (mut old_place, mut old_way) = (
        Before { value: start.origin, speed: 0.0, calm: 3.0, lively: 30.0 },
        Before { value: start.direction, speed: 0.0, calm: 2.0, lively: 12.0 },
    );
    let mut aiming = Aiming::at(&start);
    let mut seen: [[Vec<Vec3>; 2]; 2] = Default::default();
    for frame in 0..(hz * 12.0) as usize {
        let pose = noise.on(&hand());
        // The compositor draws what hangs on a controller with a newer pose.
        let newer = noise.on(&hand());
        let ray = Ray::along(&pose);
        let old = Ray { origin: old_place.next(ray.origin, seconds), direction: old_way.next(ray.direction, seconds).normalize() };
        let new = aiming.next(&ray, 0.0, seconds, steadiness);
        assert_eq!(new.calm, steadiness != Steadiness::Off, "a hand that is held still");
        let on_the_controller = |end: Vec3| newer.then(&pose.inverse().then(&Placement::new(end, Quat::IDENTITY))).translation();
        let ends = [old.at(PANEL), new.ray.at(PANEL)];
        if frame as f32 > hz * 2.0 {
            seen[0][0].push(ends[0]);
            seen[0][1].push(ends[1]);
            seen[1][0].push(on_the_controller(ends[0]));
            seen[1][1].push(if new.calm { ends[1] } else { on_the_controller(ends[1]) });
        }
    }
    seen.map(|kind| [shake(&kind[0]), shake(&kind[1])])
}

/// Shake of the middle and of a corner of a desktop on a hand, before and
/// now.
fn held(hz: f32) -> [f32; 2] {
    let mut noise = Noise(0xD1B5_4A32_D192_ED03);
    let mut holding = Holding::at(&hand());
    let corner = Placement::new(Vec3::new(0.15, 0.22, 0.04), Quat::IDENTITY);
    let mut seen: [Vec<Vec3>; 2] = Default::default();
    for frame in 0..(hz * 12.0) as usize {
        let pose = noise.on(&hand());
        let (steady, calm) = holding.next(&pose, 1.0 / hz);
        assert!(calm);
        if frame as f32 > hz * 2.0 {
            seen[0].push(pose.then(&corner).translation());
            seen[1].push(steady.then(&corner).translation());
        }
    }
    seen.map(|places| shake(&places))
}

#[test]
fn the_pointer_and_its_beam_shake_much_less_than_before_at_every_refresh_rate() {
    for hz in [90.0, 120.0, 144.0] {
        let [pointer, beam] = pointing(hz, Steadiness::Normal);
        println!("{hz} Hz: pointer {:.3} -> {:.3} mm, end of the beam {:.3} -> {:.3} mm", pointer[0], pointer[1], beam[0], beam[1]);
        assert!(pointer[1] < pointer[0] * 0.75, "the pointer at {hz}: {pointer:?}");
        assert!(beam[1] < beam[0] * 0.2, "the beam at {hz}: {beam:?}");
        // A quarter of a pixel of a headset with 20 of them for a degree.
        let least = PANEL * 0.05_f32.to_radians() * 1000.0 / 4.0;
        assert!(pointer[1] < least && beam[1] < least, "{pointer:?} {beam:?}, {least}");
    }
}

#[test]
fn more_steadiness_shakes_less_and_none_leaves_the_hand_alone() {
    let [off, low, normal, high] = Steadiness::ALL.map(|steadiness| pointing(144.0, steadiness)[0][1]);
    println!("144 Hz: off {off:.3}, low {low:.3}, normal {normal:.3}, high {high:.3} mm");
    assert!(off > low * 1.5 && low > normal * 1.2 && normal > high * 1.2, "{off} {low} {normal} {high}");
    let mut aiming = Aiming::at(&Ray::along(&hand()));
    let ray = Ray { origin: Vec3::X, direction: Vec3::NEG_Z };
    assert_eq!(aiming.next(&ray, 1.0, 0.01, Steadiness::Off).ray, ray);
}

#[test]
fn a_desktop_on_a_calm_hand_hardly_shakes() {
    for hz in [90.0, 120.0, 144.0] {
        let [before, now] = held(hz);
        println!("{hz} Hz: desktop on a hand {before:.3} -> {now:.3} mm");
        assert!(now < before * 0.3, "{before} -> {now} at {hz}");
    }
}

/// By how many degrees the pointer is behind a hand that turns at one radian
/// per second, before and now.
fn lag(hz: f32, steadiness: Steadiness) -> [f32; 2] {
    let ray = |angle: f32| Ray { origin: Vec3::ZERO, direction: Quat::from_rotation_y(angle) * Vec3::NEG_Z };
    let mut old = Before { value: ray(0.0).direction, speed: 0.0, calm: 2.0, lively: 12.0 };
    let mut aiming = Aiming::at(&ray(0.0));
    let mut behind = [0.0; 2];
    for frame in 1..=(hz * 0.6) as usize {
        let now = ray(frame as f32 / hz);
        let ways = [old.next(now.direction, 1.0 / hz), aiming.next(&now, 0.0, 1.0 / hz, steadiness).ray.direction];
        behind = ways.map(|way| way.angle_between(now.direction).to_degrees());
    }
    behind
}

#[test]
fn a_moving_hand_is_followed_at_once_and_the_same_at_every_refresh_rate() {
    let mut measured = Vec::new();
    for hz in [90.0, 144.0] {
        let [before, now] = lag(hz, Steadiness::Normal);
        println!("{hz} Hz: behind a hand at 57 degrees per second by {before:.3} -> {now:.3} degrees");
        assert!(now < 0.35, "{now} at {hz}");
        measured.push(now);
        // And it is there soon after a jump.
        let (from, to) = (Ray { origin: Vec3::ZERO, direction: Vec3::NEG_Z }, Quat::from_rotation_y(0.3) * Vec3::NEG_Z);
        let mut aiming = Aiming::at(&from);
        let there = Ray { direction: to, ..from };
        let end = (0..(hz * 0.15) as usize).map(|_| aiming.next(&there, 0.0, 1.0 / hz, Steadiness::Normal).ray).last().unwrap();
        assert!(end.direction.angle_between(to) < 0.01, "{} at {hz}", end.direction.angle_between(to));
    }
    assert!((measured[0] - measured[1]).abs() < 0.12, "{measured:?}");
}

#[test]
fn a_click_counts_where_the_hand_pointed_before_the_trigger_tilted_it() {
    for hz in [90.0, 144.0] {
        // The pull tilts the hand by 0.6 degrees, and that begins 60 ms
        // before the trigger is far enough to be noticed.
        let ray = |angle: f32| Ray { origin: Vec3::ZERO, direction: Quat::from_rotation_x(angle.to_radians()) * Vec3::NEG_Z };
        let mut aiming = Aiming::at(&ray(0.0));
        let mut click = None;
        for frame in 0..(hz * 1.5) as usize {
            let pull = ((frame as f32 / hz - 1.0) / 0.12).clamp(0.0, 1.0);
            let squeeze = (pull * 2.0 - 1.0).max(0.0);
            let aim = aiming.next(&ray(-0.6 * pull), squeeze, 1.0 / hz, Steadiness::Normal).ray;
            if squeeze > 0.75 && click.is_none() {
                click = Some(aim.direction);
            }
        }
        let off = click.unwrap().angle_between(Vec3::NEG_Z).to_degrees();
        assert!(off < 0.03, "{off} degrees off at {hz}");
    }
}

#[test]
fn a_hand_that_moves_takes_what_it_holds_along_without_a_delay() {
    let mut holding = Holding::at(&Placement::default());
    let mut behind = 0.0;
    for frame in 1..=144 {
        let pose = Placement::new(Vec3::X * frame as f32 / 144.0, Quat::IDENTITY);
        let (steady, calm) = holding.next(&pose, 1.0 / 144.0);
        behind = pose.translation().distance(steady.translation());
        assert!(frame < 20 || !calm);
    }
    assert!(behind < 1e-4, "{behind}");
}
