//! What the presets do to made-up devices whose noise is like that of real
//! ones, in numbers.

use super::tests::reported;
use super::*;
use crate::filters::{FilterNumbers, FilterPreset};
use crate::kalman::{test_rng, TestRng};
use glam::Quat;

/// How a kind of tracking measures.
#[derive(Clone, Copy)]
struct Tracking {
    rate: u64,
    /// Standard deviation of a position, metres, and of a rotation, radians.
    position: f32,
    rotation: f32,
    /// The same for the velocities; `None` reports none at all.
    velocities: Option<(f32, f32)>,
}

const LIGHTHOUSE: Tracking = Tracking { rate: 250, position: 3e-4, rotation: 5e-4, velocities: Some((5e-3, 1e-2)) };
const CAMERAS: Tracking = Tracking { rate: 90, position: 1e-3, rotation: 2e-3, velocities: Some((1e-2, 2e-2)) };
const NO_VELOCITY: Tracking = Tracking { velocities: None, ..CAMERAS };

/// Noise with this standard deviation on every axis.
fn noise(rng: &mut TestRng, deviation: f32) -> Vec3 {
    let mut one = || (0..12).map(|_| rng.next_f32()).sum::<f32>() - 6.0;
    Vec3::new(one(), one(), one()) * deviation
}

/// What a hand does: where it is and how it is turned at a moment.
type Hand<'a> = &'a dyn Fn(f32) -> (Vec3, Vec3);

/// Poses of a hand, as they are and as this tracking reports them.
fn track(tracking: Tracking, secs: f32, hand: Hand<'_>) -> Vec<(Pose, Pose)> {
    let mut rng = test_rng(77);
    let at = |t: f32| {
        let (position, turned) = hand(t);
        (position, Quat::from_scaled_axis(turned))
    };
    (0..(secs * tracking.rate as f32) as u64)
        .map(|n| {
            let t = n as f32 / tracking.rate as f32;
            let ((position, orientation), before, after) = (at(t), at((t - 1e-2).max(0.0)), at(t + 1e-2));
            let span = t.min(1e-2) + 1e-2;
            let mut truth = reported(0, position, (after.0 - before.0) / span);
            truth.timestamp = Timestamp::from_ns(n * 1_000_000_000 / tracking.rate);
            truth.orientation = orientation;
            truth.angular_velocity = turn(before.1, after.1) / span;
            let mut seen = truth;
            seen.position += noise(&mut rng, tracking.position);
            seen.orientation = Quat::from_scaled_axis(noise(&mut rng, tracking.rotation)) * orientation;
            (seen.linear_velocity, seen.angular_velocity) = match tracking.velocities {
                Some((linear, angular)) => (truth.linear_velocity + noise(&mut rng, linear), truth.angular_velocity + noise(&mut rng, angular)),
                None => (Vec3::ZERO, Vec3::ZERO),
            };
            (truth, seen)
        })
        .collect()
}

/// Errors RMS after the first second, in millimetres and degrees, of the poses
/// moved on by `ahead` seconds as applications predict them.
fn errors(poses: impl Iterator<Item = (Pose, Pose)>, ahead: f32) -> (f32, f32) {
    let (mut n, mut position, mut rotation) = (0.0f32, 0.0f32, 0.0f32);
    for (truth, shown) in poses.filter(|(truth, _)| truth.timestamp.as_ns() > 1_000_000_000) {
        let shown = shown.predict(ahead);
        n += 1.0;
        position += shown.position.distance_squared(truth.position);
        rotation += turn(truth.orientation, shown.orientation).length_squared();
    }
    ((position / n).sqrt() * 1000.0, (rotation / n).sqrt().to_degrees())
}

fn numbers(preset: FilterPreset) -> FilterNumbers {
    preset.numbers().expect("it filters")
}

fn filtered(numbers: FilterNumbers, poses: &[(Pose, Pose)]) -> (Vec<(Pose, Pose)>, FilterEffect) {
    let mut filter = ReportedPoseFilter::new(numbers.params());
    let out = poses.iter().map(|(truth, seen)| (*truth, filter.filter(*seen, seen.timestamp).expect("nothing to drop"))).collect();
    (out, filter.effect())
}

fn at_rest(_: f32) -> (Vec3, Vec3) {
    (Vec3::new(0.2, 1.1, -0.3), Vec3::new(0.1, 0.4, 0.0))
}

/// Up to 3.8 m/s and 6 rad/s, as in a rhythm game.
fn swing(t: f32) -> (Vec3, Vec3) {
    let w = std::f32::consts::TAU * 1.5;
    (Vec3::new(0.4 * (w * t).sin(), 1.1 + 0.1 * (w * t).cos(), -0.3), Vec3::new(0.0, 0.0, 0.6 * (w * t).sin()))
}

const FILTERS: [FilterPreset; 3] = [FilterPreset::Light, FilterPreset::Balanced, FilterPreset::Strong];

#[test]
fn every_preset_steadies_a_resting_device_more_than_the_one_before() {
    for (name, tracking, most) in [("lighthouse", LIGHTHOUSE, [0.25, 0.15, 0.01]), ("cameras", CAMERAS, [0.4, 0.25, 0.05])] {
        let poses = track(tracking, 6.0, &at_rest);
        let raw = errors(poses.iter().copied(), 0.0);
        let mut last = raw;
        for (preset, most) in FILTERS.into_iter().zip(most) {
            let (out, effect) = filtered(numbers(preset), &poses);
            let left = errors(out.into_iter(), 0.0);
            println!("{name} {preset:?}: {:.3} mm {:.4} deg of {:.3} mm {:.4} deg; {effect:?}", left.0, left.1, raw.0, raw.1);
            assert!(left.0 < raw.0 && left.1 < raw.1, "{name} {preset:?}: {left:?} of {raw:?}");
            // What can be seen: how much it moves within a moment.
            let jitter = effect.jitter.expect("it rests");
            assert!(jitter.position_after_mm < raw.0 * most && jitter.rotation_after_deg < raw.1 * most, "{name} {preset:?}: {jitter:?}");
            assert!(jitter.position_after_mm < last.0 && jitter.rotation_after_deg < last.1, "{name} {preset:?} isn't steadier");
            last = (jitter.position_after_mm, jitter.rotation_after_deg);
        }
    }
}

#[test]
fn no_preset_delays_a_fast_hand() {
    for (name, tracking, most_ms) in [("lighthouse", LIGHTHOUSE, 1.0), ("cameras", CAMERAS, 1.0), ("no velocity", NO_VELOCITY, 14.0)] {
        let poses = track(tracking, 6.0, &swing);
        for preset in FILTERS {
            let (_, effect) = filtered(numbers(preset), &poses);
            println!("{name} {preset:?}: {effect:?}");
            let (position, rotation) = (effect.position_delay_ms.expect("it moves"), effect.rotation_delay_ms.expect("it turns"));
            assert!(position.abs() < most_ms && rotation.abs() < most_ms, "{name} {preset:?}: {position} and {rotation} ms");
        }
    }
}

#[test]
fn what_the_page_shows_is_what_happens() {
    // The measured jitter and delay against the truth, which only a test
    // knows.  A filter that is slow on purpose, for a driver without
    // velocities, so that there is a delay.
    let slow = FilterNumbers {
        by_hand: true,
        raw: crate::filters::RawNumbers { position_cutoff: 3.0, position_speed: 0.0, rotation_cutoff: 3.0, rotation_speed: 0.0, ..Default::default() },
        ..FilterNumbers::nothing()
    };
    // Even movement: such a filter is 1 / (2 pi 3 Hz) = 53 ms behind.
    let steady = |t: f32| (Vec3::new(0.5 * t, 1.0, 0.0), Vec3::new(0.0, 0.7 * (t - 3.0), 0.0));
    let poses = track(Tracking { position: 1e-4, rotation: 1e-4, ..NO_VELOCITY }, 4.0, &steady);
    let (_, effect) = filtered(slow, &poses);
    let delay = effect.position_delay_ms.unwrap();
    assert!((delay - 53.0).abs() < 6.0, "{delay} ms");

    let poses = track(CAMERAS, 6.0, &at_rest);
    let (out, effect) = filtered(numbers(FilterPreset::Balanced), &poses);
    let (raw, left) = (errors(poses.iter().copied(), 0.0), errors(out.into_iter(), 0.0));
    let shown = effect.jitter.unwrap();
    assert!((shown.position_before_mm / raw.0 - 1.0).abs() < 0.25, "{shown:?} for {raw:?}");
    assert!((shown.rotation_before_deg / raw.1 - 1.0).abs() < 0.25, "{shown:?} for {raw:?}");
    // Slow drift isn't jitter, so it may show less than the whole error.
    assert!(shown.position_after_mm < left.0 * 1.25 && shown.position_after_mm > left.0 * 0.3, "{shown:?} for {left:?}");
    assert!(effect.still && effect.position_delay_ms.is_none(), "nothing moved, so there is no delay to measure");
}

#[test]
fn games_predict_a_filtered_device_as_well_as_before() {
    // 30 ms ahead, as an application asks for the next frame.
    for (name, tracking) in [("lighthouse", LIGHTHOUSE), ("cameras", CAMERAS)] {
        for (what, hand) in [("rest", &at_rest as Hand<'_>), ("swing", &swing)] {
            let poses = track(tracking, 6.0, hand);
            let raw = errors(poses.iter().map(|(truth, seen)| (truth.predict(0.03), *seen)), 0.03);
            for preset in FILTERS {
                let (out, _) = filtered(numbers(preset), &poses);
                let left = errors(out.into_iter().map(|(truth, shown)| (truth.predict(0.03), shown)), 0.03);
                println!("{name} {what} {preset:?}: {left:?} of {raw:?}");
                assert!(left.0 < raw.0 * 1.6 + 0.2 && left.1 < raw.1 * 1.6 + 0.02, "{name} {what} {preset:?}: {left:?} of {raw:?}");
            }
        }
    }
}

#[test]
fn a_throw_keeps_its_velocities() {
    // From rest to 6 m/s in a sixth of a second, and let go.
    let throw = |t: f32| {
        let t = (t - 2.0).clamp(0.0, 0.2);
        (Vec3::new(0.0, 1.0, -15.0 * t * t), Vec3::new(20.0 * t * t, 0.0, 0.0))
    };
    let poses = track(LIGHTHOUSE, 2.2, &throw);
    for preset in FILTERS {
        let mut filter = ReportedPoseFilter::new(numbers(preset).params());
        for (truth, seen) in &poses {
            let out = filter.filter(*seen, seen.timestamp).expect("nothing to drop");
            let speed = truth.linear_velocity.length();
            if speed > 1.0 {
                assert!(out.linear_velocity.distance(seen.linear_velocity) < 0.05 * speed, "{preset:?}: {:?} at {speed} m/s", out.linear_velocity);
                let off = out.angular_velocity.distance(seen.angular_velocity);
                assert!(off < 0.1 * seen.angular_velocity.length(), "{preset:?}: {off} rad/s off at {speed} m/s");
            }
            // And it leaves the hand where the hand is.
            assert!(out.position.distance(truth.position) < 0.004 + speed * 0.002, "{preset:?}: {} m off", out.position.distance(truth.position));
        }
    }
}

#[test]
fn reducing_tremor_calms_a_shaking_hand_and_nothing_else() {
    let only = FilterNumbers { reduce_tremor: true, ..FilterNumbers::nothing() };
    let quiet = Tracking { position: 0.0, rotation: 0.0, velocities: Some((0.0, 0.0)), ..LIGHTHOUSE };
    for rate in [90, 250, 1000] {
        for hz in [8.0, 10.0, 12.0] {
            let shaking = |t: f32| {
                let shake = (std::f32::consts::TAU * hz * t).sin();
                (Vec3::new(0.001 * shake, 1.0, 0.0), Vec3::new(0.0, 0.005 * shake, 0.0))
            };
            let poses = track(Tracking { rate, ..quiet }, 5.0, &shaking);
            let still = |poses: Vec<(Pose, Pose)>| poses.into_iter().map(|(truth, pose)| (Pose { position: Vec3::Y, orientation: Quat::IDENTITY, ..truth }, pose)).collect::<Vec<_>>();
            let raw = errors(still(poses.clone()).into_iter(), 0.02);
            let left = errors(still(filtered(only, &poses).0).into_iter(), 0.02);
            println!("{rate} Hz, tremor of {hz} Hz: {left:?} of {raw:?}");
            assert!(left.0 < raw.0 * 0.5 && left.1 < raw.1 * 0.5, "{rate} Hz, tremor of {hz} Hz: {left:?} of {raw:?}");
        }
        // A gesture and a turn aren't late.
        let (_, effect) = filtered(only, &track(Tracking { rate, ..quiet }, 5.0, &swing));
        let (position, rotation) = (effect.position_delay_ms.unwrap(), effect.rotation_delay_ms.unwrap());
        assert!(position < 1.0 && rotation < 2.0, "{rate} Hz: {position} and {rotation} ms");
    }
}

#[test]
fn a_device_held_still_does_not_move_and_does_not_jump_when_it_does() {
    let only = FilterNumbers { hold_still: true, hold_mm: 3.0, hold_degrees: 0.5, ..FilterNumbers::nothing() };
    // At rest, then off at 30 cm/s, then at rest again.
    let hand = |t: f32| (Vec3::new(0.3 * (t - 3.0).clamp(0.0, 1.0), 1.0, 0.0), Vec3::new(0.0, 0.5 * (t - 3.0).clamp(0.0, 1.0), 0.0));
    let poses = track(LIGHTHOUSE, 6.0, &hand);
    let (out, effect) = filtered(only, &poses);
    let within = |from: f32, to: f32| out.iter().filter(move |(truth, _)| (from..to).contains(&(truth.timestamp.as_ns() as f32 / 1e9)));
    for (from, to) in [(1.0, 2.9), (5.0, 6.0)] {
        let first = within(from, to).next().unwrap().1;
        assert!(within(from, to).all(|(_, pose)| (pose.position, pose.orientation) == (first.position, first.orientation)), "it moved");
        assert!(within(from, to).all(|(_, pose)| pose.linear_velocity.length() < 1e-6), "games would predict it away");
    }
    assert!(effect.holding);
    // In motion it is where it is, 150 ms after it began.
    assert!(within(3.15, 4.0).all(|(truth, pose)| pose.position.distance(truth.position) < 0.002), "it trails behind");
    for pair in out.windows(2) {
        let step = pair[1].1.position.distance(pair[0].1.position);
        // 1.2 mm of movement, the noise, and the end of the string.
        assert!(step < 0.005, "a jump of {} mm at {}", step * 1000.0, pair[1].0.timestamp.as_ns());
    }
}

#[test]
fn a_slow_aim_is_followed_while_holding_still_is_on() {
    let only = FilterNumbers { hold_still: true, ..FilterNumbers::nothing() };
    // 1 degree and 2 cm a second.
    let aim = |t: f32| (Vec3::new(0.02 * t, 1.0, 0.0), Vec3::new(0.0, 0.0175 * t, 0.0));
    let poses = track(LIGHTHOUSE, 6.0, &aim);
    let (out, _) = filtered(only, &poses);
    for (truth, pose) in &out {
        assert!(pose.position.distance(truth.position) < 0.0035, "{} m off", pose.position.distance(truth.position));
        assert!(turn(truth.orientation, pose.orientation).length() < 0.0055);
    }
}

/// The same poses, but the driver says between two moments that it lost it.
fn lose(poses: &[(Pose, Pose)], from: f32, to: f32) -> Vec<(Pose, Pose)> {
    let lost = |pose: &Pose| (from..to).contains(&(pose.timestamp.as_ns() as f32 / 1e9));
    poses.iter().map(|(truth, seen)| (*truth, if lost(truth) { seen.with_result(TrackingResult::OutOfRange) } else { *seen })).collect()
}

#[test]
fn a_short_loss_is_bridged_without_a_jump() {
    let only = FilterNumbers { bridge_ms: 200.0, ..FilterNumbers::nothing() };
    let hand = |t: f32| (Vec3::new(0.8 * t, 1.0, 0.0), Vec3::ZERO);
    let poses = lose(&track(LIGHTHOUSE, 4.0, &hand), 2.0, 2.15);
    let (out, effect) = filtered(only, &poses);
    assert!(out.iter().all(|(_, pose)| pose.result.is_valid()), "a game saw the loss");
    assert_eq!((effect.bridged, effect.bridging), (1, false));
    for pair in out.windows(2) {
        let step = pair[1].1.position.distance(pair[0].1.position);
        assert!(step < 0.8 / 250.0 + 0.004, "a jump of {} mm at {}", step * 1000.0, pair[1].0.timestamp.as_ns());
    }
    let (truth, last) = out.last().unwrap();
    assert!(last.position.distance(truth.position) < 0.002, "it has to get back to where it is");
    // Unlike without it.
    let mut filter = ReportedPoseFilter::new(numbers(FilterPreset::Light).params());
    assert!(poses.iter().any(|(_, seen)| !filter.filter(*seen, seen.timestamp).unwrap().result.is_valid()));
}

#[test]
fn a_long_loss_is_shown_as_what_it_is() {
    let only = FilterNumbers { bridge_ms: 100.0, ..FilterNumbers::nothing() };
    let poses = lose(&track(LIGHTHOUSE, 4.0, &swing), 2.0, 3.0);
    let (out, _) = filtered(only, &poses);
    let result = |secs: f32| out.iter().find(|(truth, _)| truth.timestamp.as_ns() as f32 / 1e9 >= secs).unwrap().1.result;
    assert_eq!((result(1.9), result(2.05), result(2.2)), (TrackingResult::Valid, TrackingResult::Limited, TrackingResult::OutOfRange));
    for ((_, seen), (_, shown)) in poses.iter().zip(&out).filter(|((truth, _), _)| truth.timestamp.as_ns() > 2_150_000_000) {
        assert_eq!(seen, shown, "afterwards the driver has the word again");
    }
}

#[test]
fn a_reflection_is_left_out_for_as_long_as_it_lasts() {
    let only = FilterNumbers { ignore_jumps: true, jump_metres: 0.3, ..FilterNumbers::nothing() };
    let mut poses = track(LIGHTHOUSE, 3.0, &at_rest);
    // 80 ms half a metre away.
    for (_, seen) in &mut poses[500..520] {
        seen.position.x += 0.5;
    }
    let mut filter = ReportedPoseFilter::new(only.params());
    let mut dropped = 0;
    for (truth, seen) in &poses {
        match filter.filter(*seen, seen.timestamp) {
            Some(pose) => assert!(pose.position.distance(truth.position) < 0.01),
            None => dropped += 1,
        }
    }
    assert_eq!((dropped, filter.effect().jumps), (20, 20));
    // A larger size lets it through.
    let mut filter = ReportedPoseFilter::new(FilterNumbers { jump_metres: 0.8, ..only }.params());
    assert!(poses.iter().all(|(_, seen)| filter.filter(*seen, seen.timestamp).is_some()));
}

#[test]
fn weak_tracking_is_smoothed_more_only_when_asked() {
    let mut poses = track(CAMERAS, 6.0, &at_rest);
    for (_, seen) in &mut poses {
        seen.result = TrackingResult::Limited;
    }
    let left = |steady_when_weak| {
        let (_, effect) = filtered(FilterNumbers { steady_when_weak, ..numbers(FilterPreset::Light) }, &poses);
        effect.jitter.unwrap().position_after_mm
    };
    let (with, without) = (left(true), left(false));
    assert!(with < without * 0.8, "{with} and {without} mm");
}

#[test]
fn changing_the_settings_moves_nothing() {
    // Through every preset and back to off, on a device in slow motion.
    let hand = |t: f32| (Vec3::new(0.05 * t, 1.0, 0.0), Vec3::new(0.0, 0.05 * t, 0.0));
    let poses = track(LIGHTHOUSE, 8.0, &hand);
    let mut filter = ReportedPoseFilter::new(numbers(FilterPreset::Strong).params());
    let mut last: Option<Pose> = None;
    for (n, (truth, seen)) in poses.iter().enumerate() {
        match n {
            500 => filter.set_params(numbers(FilterPreset::Light).params()),
            // While the last change still fades.
            520 => filter.set_params(FilterNumbers { lookahead_ms: 20.0, ..numbers(FilterPreset::Balanced) }.params()),
            1000 => filter.set_params(numbers(FilterPreset::Strong).params()),
            1500 => filter.leave(),
            _ => {}
        }
        let out = filter.filter(*seen, seen.timestamp).unwrap();
        if let Some(last) = last {
            // It moves 0.2 mm per pose; the rest is noise.
            assert!(out.position.distance(last.position) < 0.0025, "{} mm at pose {n}", out.position.distance(last.position) * 1000.0);
        }
        assert!(out.position.distance(truth.position) < 0.008);
        last = Some(out);
        if filter.is_done() {
            assert!((1530..1570).contains(&n), "gone at pose {n}");
            assert_eq!(out, *seen, "off is off");
            return;
        }
    }
    panic!("the filter never went");
}

#[test]
fn the_extra_prediction_moves_poses_ahead_of_their_moment() {
    let numbers = FilterNumbers { lookahead_ms: 20.0, ..FilterNumbers::nothing() };
    let hand = |t: f32| (Vec3::new(2.0 * t, 1.0, 0.0), Vec3::ZERO);
    let exact = Tracking { position: 0.0, rotation: 0.0, velocities: Some((0.0, 0.0)), ..LIGHTHOUSE };
    let (out, effect) = filtered(numbers, &track(exact, 2.0, &hand));
    let (truth, last) = out.last().unwrap();
    assert!((last.position.x - truth.position.x - 0.04).abs() < 1e-3, "2 m/s for 20 ms: {:?}", last.position);
    assert_eq!(last.timestamp, truth.timestamp);
    assert!((effect.ahead_ms - 20.0).abs() < 1e-3 && effect.position_delay_ms.unwrap().abs() < 0.1, "{effect:?}");
}
