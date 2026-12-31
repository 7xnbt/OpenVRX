use super::*;
use crate::kalman::test_rng;
use glam::Quat;
use openvrx_core::pose::TrackingResult;

const MS: u64 = 1_000_000;

/// The filter that the one switch turned on before there were presets.
fn on() -> FilterParams {
    let config: crate::TrackingConfig = serde_json::from_str(r#"{"driver_devices":true}"#).unwrap();
    config.filters.all.numbers().unwrap().params()
}

/// The same with 1€ smoothing, with this cutoff at rest.
fn smoothed(cutoff: f32) -> FilterParams {
    let smoothing = Some(LowPass { cutoff, speed: 0.007 });
    FilterParams { kalman: false, position: smoothing, rotation: smoothing, ..on() }
}

/// A pose as a driver reports it at `ms` milliseconds.
pub(super) fn reported(ms: u64, position: Vec3, velocity: Vec3) -> Pose {
    Pose {
        position,
        orientation: Quat::from_rotation_y(0.3),
        linear_velocity: velocity,
        angular_velocity: Vec3::new(0.0, 2.0, 0.5),
        timestamp: Timestamp::from_ns(ms * MS),
        result: TrackingResult::Valid,
        confidence: 1.0,
    }
}

#[test]
fn the_first_pose_goes_through_untouched() {
    let mut filter = ReportedPoseFilter::new(on());
    let pose = reported(5, Vec3::new(1.0, 1.5, -0.5), Vec3::new(0.2, 0.0, 0.0));
    assert_eq!(filter.filter(pose, pose.timestamp), Some(pose));
}

#[test]
fn velocities_rotation_and_moment_are_the_drivers() {
    let mut filter = ReportedPoseFilter::new(on());
    let velocity = Vec3::new(1.5, -0.5, 0.25);
    for ms in 0..300 {
        let pose = reported(ms, velocity * (ms as f32 / 1000.0), velocity);
        let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
        assert_eq!(out.linear_velocity, pose.linear_velocity);
        assert_eq!(out.angular_velocity, pose.angular_velocity);
        assert_eq!(out.orientation, pose.orientation);
        assert_eq!((out.timestamp, out.result, out.confidence), (pose.timestamp, pose.result, pose.confidence));
        // No lag: the velocity carries the estimate along exactly.
        assert!(out.position.distance(pose.position) < 1e-5, "{ms} ms: {} m behind", out.position.distance(pose.position));
    }
}

#[test]
fn a_fast_swing_is_followed_without_lag() {
    // Half a metre back and forth twice a second, 1000 poses a second:
    // up to 6 m/s and 80 m/s².
    let mut filter = ReportedPoseFilter::new(on());
    let w = 2.0 * std::f32::consts::PI * 2.0;
    let mut worst = 0.0f32;
    for ms in 0..2000 {
        let t = ms as f32 / 1000.0;
        let truth = Vec3::new(0.5 * (w * t).sin(), 1.0, 0.0);
        let pose = reported(ms, truth, Vec3::new(0.5 * w * (w * t).cos(), 0.0, 0.0));
        let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
        worst = worst.max(out.position.distance(truth));
    }
    assert!(worst < 2e-4, "{} mm behind at worst", worst * 1000.0);
}

#[test]
fn jitter_at_rest_is_reduced() {
    let mut filter = ReportedPoseFilter::new(on());
    let mut rng = test_rng(9);
    let (mut raw, mut filtered) = (0.0f32, 0.0f32);
    for ms in 0..2000 {
        let noise = Vec3::new(rng.next_f32() - 0.5, rng.next_f32() - 0.5, rng.next_f32() - 0.5) * 1e-3;
        // At rest, a driver's velocity is small but not zero.
        let pose = reported(ms, Vec3::new(0.0, 1.0, 0.0) + noise, Vec3::splat(1e-4));
        let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
        if ms > 200 {
            raw += noise.length_squared();
            filtered += (out.position - Vec3::new(0.0, 1.0, 0.0)).length_squared();
        }
    }
    assert!(filtered < raw * 0.25, "jitter only went from {raw} to {filtered}");
}

#[test]
fn a_driver_without_velocity_is_not_held_back() {
    // It reports none: the filter must not make the device trail behind.
    let mut filter = ReportedPoseFilter::new(on());
    for ms in 0..500 {
        let pose = reported(ms, Vec3::new(2.0 * ms as f32 / 1000.0, 1.0, 0.0), Vec3::ZERO);
        let out = filter.filter(pose, pose.timestamp).expect("nothing to drop");
        assert_eq!(out.linear_velocity, Vec3::ZERO, "the driver said none");
        assert!(out.position.distance(pose.position) < 2e-4, "{} mm behind", out.position.distance(pose.position) * 1000.0);
    }
}

#[test]
fn a_velocity_that_does_not_match_cannot_pull_far() {
    // It says 1.5 m/s, but the device doesn't move.
    let mut filter = ReportedPoseFilter::new(on());
    let still = Vec3::new(0.0, 1.0, 0.0);
    let mut worst = 0.0f32;
    for ms in 0..1000 {
        let pose = reported(ms, still, Vec3::new(1.5, 0.0, 0.0));
        if let Some(out) = filter.filter(pose, pose.timestamp) {
            worst = worst.max(out.position.distance(still));
            assert_eq!(out.linear_velocity, pose.linear_velocity, "the driver's velocity is still passed on");
        }
    }
    assert!(worst < 0.02, "{} mm away", worst * 1000.0);
    assert!(!filter.velocity_trusted(), "it never fits");
    // From then on the device stays where its driver says.
    let pose = reported(1000, still, Vec3::new(1.5, 0.0, 0.0));
    assert!(filter.filter(pose, pose.timestamp).unwrap().position.distance(still) < 1e-6);
}

#[test]
fn a_velocity_that_fits_stays_trusted() {
    let mut filter = ReportedPoseFilter::new(on());
    let w = 2.0 * std::f32::consts::PI * 3.0;
    for ms in 0..3000 {
        let t = ms as f32 / 1000.0;
        let pose = reported(ms, Vec3::new(0.3 * (w * t).sin(), 1.0, 0.0), Vec3::new(0.3 * w * (w * t).cos(), 0.0, 0.0));
        filter.filter(pose, pose.timestamp).expect("nothing to drop");
    }
    assert!(filter.velocity_trusted());
    assert_eq!(filter.stats().rejected, 0);
}

#[test]
fn a_glitch_is_dropped_and_a_real_move_is_taken() {
    let mut filter = ReportedPoseFilter::new(on());
    let still = Vec3::new(0.0, 1.0, 0.0);
    let rest = Vec3::splat(1e-4);
    for ms in 0..50 {
        filter.filter(reported(ms, still, rest), Timestamp::from_ns(ms * MS)).unwrap();
    }
    // One pose 6 m off: a reflection, say.
    assert_eq!(filter.filter(reported(50, still + Vec3::X * 6.0, rest), Timestamp::from_ns(50 * MS)), None);
    let back = filter.filter(reported(51, still, rest), Timestamp::from_ns(51 * MS)).unwrap();
    assert!(back.position.distance(still) < 1e-3);
    assert_eq!(filter.stats().rejected, 1);

    // Far away for good: taken after a tenth of a second.
    let moved = still + Vec3::new(0.0, 0.0, 5.0);
    let answers: Vec<_> = (52..160).map(|ms| filter.filter(reported(ms, moved, rest), Timestamp::from_ns(ms * MS))).collect();
    assert_eq!(answers.iter().take_while(|answer| answer.is_none()).count(), 100);
    assert_eq!(answers[100].unwrap().position, moved);
    assert!(answers[101].unwrap().position.distance(moved) < 1e-4);
}

#[test]
fn the_outlier_threshold_counts() {
    let mut config = on();
    config.gate.max_mahalanobis = 3.0;
    let mut filter = ReportedPoseFilter::new(config);
    let rest = Vec3::splat(1e-4);
    for ms in 0..100 {
        filter.filter(reported(ms, Vec3::Y, rest), Timestamp::from_ns(ms * MS)).unwrap();
    }
    // 2 cm in a millisecond is far beyond three standard deviations of a
    // millimetre of noise, but no jump of the gate's sizes.
    assert_eq!(filter.filter(reported(100, Vec3::Y + Vec3::X * 0.02, rest), Timestamp::from_ns(100 * MS)), None);
    // With the threshold far away it is taken.
    let mut config = on();
    config.gate.max_mahalanobis = 1000.0;
    filter.set_params(config);
    assert!(filter.filter(reported(101, Vec3::Y + Vec3::X * 0.02, rest), Timestamp::from_ns(101 * MS)).is_some());
}

#[test]
fn poses_the_driver_calls_invalid_pass_as_they_are() {
    let mut filter = ReportedPoseFilter::new(on());
    filter.filter(reported(0, Vec3::Y, Vec3::X), Timestamp::ZERO).unwrap();
    let lost = reported(1, Vec3::Y * 40.0, Vec3::ZERO).with_result(TrackingResult::Lost);
    assert_eq!(filter.filter(lost, Timestamp::from_ns(MS)), Some(lost));
}

#[test]
fn after_a_long_gap_it_starts_over() {
    let mut filter = ReportedPoseFilter::new(on());
    filter.filter(reported(0, Vec3::Y, Vec3::splat(1e-4)), Timestamp::ZERO).unwrap();
    // A second later and 3 m away: put down and picked up elsewhere.
    let later = reported(1000, Vec3::new(3.0, 0.0, 0.0), Vec3::splat(1e-4));
    assert_eq!(filter.filter(later, later.timestamp), Some(later));
}

#[test]
fn smoothing_smooths_rotation_too_when_on() {
    let mut filter = ReportedPoseFilter::new(smoothed(1.0));
    let mut rng = test_rng(4);
    let mut moved = false;
    for ms in 0..200 {
        let mut pose = reported(ms, Vec3::Y, Vec3::splat(1e-4));
        pose.orientation = Quat::from_rotation_y((rng.next_f32() - 0.5) * 0.02);
        let out = filter.filter(pose, pose.timestamp).unwrap();
        moved |= out.orientation != pose.orientation;
    }
    assert!(moved);
}

#[test]
fn smoothing_does_not_make_the_view_swing_when_a_turn_stops() {
    let mut filter = ReportedPoseFilter::new(smoothed(1.0));
    // Half a turn a second for half a second, then rest.
    for ms in 0..1500 {
        let seconds = (ms as f32 / 1000.0).min(0.5);
        let mut pose = reported(ms, Vec3::Y, Vec3::splat(1e-4));
        pose.orientation = Quat::from_rotation_y(seconds * std::f32::consts::PI);
        pose.angular_velocity = Vec3::Y * if ms <= 500 { std::f32::consts::PI } else { 1e-3 };
        let out = filter.filter(pose, pose.timestamp).unwrap();
        let off = out.orientation.angle_between(pose.orientation).to_degrees();
        assert!(off < 0.2, "{ms} ms: {off} degrees off");
    }
}

#[test]
fn smoothing_does_not_make_a_moving_hand_trail() {
    // Half a metre back and forth once a second, up to 3 m/s, with and
    // without a driver that measures the velocity.
    let worst = |rate: u64, measured: bool| {
        let mut filter = ReportedPoseFilter::new(smoothed(1.0));
        let w = std::f32::consts::TAU;
        (0..rate * 3)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let velocity = if measured { Vec3::X * 0.5 * w * (w * t).cos() } else { Vec3::ZERO };
                let mut pose = reported(0, Vec3::new(0.5 * (w * t).sin(), 1.0, 0.0), velocity);
                pose.timestamp = Timestamp::from_ns(i * 1_000_000_000 / rate);
                filter.filter(pose, pose.timestamp).expect("nothing to drop").position.distance(pose.position)
            })
            .fold(0.0, f32::max)
    };
    for rate in [90, 250, 1000] {
        let (with, without) = (worst(rate, true), worst(rate, false));
        assert!(with < 5e-3, "{rate} Hz: {} mm behind", with * 1000.0);
        // Its speed has to be found out first: some 20 ms behind.
        assert!(without < 0.08, "{rate} Hz, no velocity: {} mm behind", without * 1000.0);
    }
}

#[test]
fn smoothing_steadies_a_hand_at_rest() {
    let moves = |enabled: bool| {
        let mut filter = ReportedPoseFilter::new(if enabled { smoothed(1.0) } else { on() });
        let mut rng = test_rng(9);
        let places: Vec<_> = (0..2000)
            .map(|ms| {
                let noise = Vec3::new(rng.next_f32() - 0.5, rng.next_f32() - 0.5, rng.next_f32() - 0.5) * 1e-3;
                let pose = reported(ms, Vec3::Y + noise, Vec3::splat(1e-4));
                filter.filter(pose, pose.timestamp).unwrap().position
            })
            .collect();
        places.windows(2).map(|pair| pair[1].distance(pair[0])).sum::<f32>()
    };
    let (smooth, plain) = (moves(true), moves(false));
    assert!(smooth < plain * 0.2, "{smooth} of {plain}");
}

#[test]
fn the_smoothing_settings_count_for_rotation() {
    // How much the rotation still moves for a jittering one.
    let left = |min_cutoff: f32| {
        let mut filter = ReportedPoseFilter::new(on());
        filter.set_params(smoothed(min_cutoff));
        let mut rng = test_rng(4);
        let turned: Vec<_> = (0..1000)
            .map(|ms| {
                let mut pose = reported(ms, Vec3::Y, Vec3::splat(1e-4));
                pose.angular_velocity = Vec3::splat(1e-6);
                pose.orientation = Quat::from_rotation_y((rng.next_f32() - 0.5) * 2e-3);
                filter.filter(pose, pose.timestamp).unwrap().orientation
            })
            .collect();
        turned.windows(2).map(|pair| (pair[1] * pair[0].inverse()).to_scaled_axis().length()).sum::<f32>()
    };
    let (smooth, usual, light) = (left(0.05), left(1.0), left(5.0));
    assert!(smooth < usual * 0.5 && usual < light * 0.5, "{smooth} {usual} {light}");
}

#[test]
fn it_measures_the_rate_and_quality() {
    let mut filter = ReportedPoseFilter::new(on());
    for ms in 0..=2000 {
        let mut pose = reported(ms * 2, Vec3::Y, Vec3::splat(1e-4));
        pose.timestamp = Timestamp::from_ns(ms * 2 * MS);
        // Reported for 4 ms before it arrived.
        filter.filter(pose, Timestamp::from_ns((ms * 2 + 4) * MS)).unwrap();
    }
    let info = filter.quality_info();
    assert!((info.observation_rate_hz - 500.0).abs() < 5.0, "{info:?}");
    assert!((info.latency_ms - 4.0).abs() < 0.5, "{info:?}");
    assert_eq!(filter.stats().accepted, 2001);
}
