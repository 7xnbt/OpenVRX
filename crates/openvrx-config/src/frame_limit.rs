//! What a frame-rate limit means on a display with a refresh rate.
//!
//! A frame is shown for whole refreshes, so a program can have a new one at
//! every refresh, every second one, every third, and nothing in between.
//! The settings hold frames per second.  A number between two of these steps
//! counts as the nearer one, and whoever shows it says so.

/// Steps the settings offer, in refreshes per frame.
pub const STEPS: [u32; 4] = [1, 2, 3, 4];

/// Refreshes from one frame to the next under `limit` frames per second (0:
/// no limit) on a display that refreshes `hz` times per second.
pub fn refreshes_per_frame(limit: f32, hz: f32) -> u32 {
    if !limit.is_finite() || limit <= 0.0 || !hz.is_finite() || limit >= hz {
        return 1;
    }
    let fewer = (hz / limit).floor().clamp(1.0, 999.0);
    let nearer_to_fewer = hz / fewer - limit <= limit - hz / (fewer + 1.0);
    fewer as u32 + u32::from(!nearer_to_fewer)
}

/// The limit that stands for a step, 0 for none.
pub fn limit_for(refreshes: u32, hz: f32) -> f32 {
    if refreshes <= 1 {
        return 0.0;
    }
    (hz.round() / refreshes as f32).clamp(*super::FRAME_RATE_CAP_RANGE.start(), *super::FRAME_RATE_CAP_RANGE.end())
}

/// Frames per second of a step, without what comes after the point.
pub fn rate(refreshes: u32, hz: f32) -> u32 {
    (hz.round() / refreshes.max(1) as f32) as u32
}

/// What a step is called, with its frames per second: "Every 2nd (45)".
pub fn name(refreshes: u32, hz: f32) -> String {
    let rate = rate(refreshes, hz);
    match refreshes {
        0 | 1 => format!("Every refresh ({rate})"),
        2 => format!("Every 2nd ({rate})"),
        3 => format!("Every 3rd ({rate})"),
        _ => format!("Every {refreshes}th ({rate})"),
    }
}

/// What a limit does, short enough for a row of the dashboard.  It names the
/// step when the number is another one.
pub fn explain(limit: f32, hz: f32) -> String {
    let refreshes = refreshes_per_frame(limit, hz);
    let rate = rate(refreshes, hz);
    // More than the display shows is no limit at all.
    let between = limit > 0.0 && limit < hz.round() - 0.5 && (limit - limit_for(refreshes, hz)).abs() >= 1.0;
    let counts_as = if between { format!("{limit:.0} counts as ") } else { String::new() };
    match refreshes {
        1 if between => format!("{counts_as}{rate}, one at every refresh"),
        1 => "A new frame at every refresh".to_owned(),
        2 => format!("{counts_as}{rate} a second, each shown twice"),
        _ => format!("{counts_as}{rate} a second, each shown {refreshes} times"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_between_two_steps_is_the_nearer_one() {
        for (limit, refreshes) in [(0.0, 1), (90.0, 1), (120.0, 1), (89.0, 1), (72.0, 1), (68.0, 1), (67.0, 2), (53.0, 2), (45.0, 2), (30.0, 3), (22.5, 4), (10.0, 9)] {
            assert_eq!(refreshes_per_frame(limit, 90.0), refreshes, "{limit}");
        }
        // A first Vive says 90 and runs at 89.53.
        for (limit, refreshes) in [(90.0, 1), (72.0, 1), (53.0, 2), (45.0, 2), (30.0, 3), (22.5, 4)] {
            assert_eq!(refreshes_per_frame(limit, 89.53), refreshes, "{limit}");
        }
        for nonsense in [f32::NAN, f32::INFINITY, -5.0] {
            assert_eq!(refreshes_per_frame(nonsense, 90.0), 1);
        }
        assert_eq!(refreshes_per_frame(1e-20, 90.0), 1000);
        assert_eq!(refreshes_per_frame(45.0, f32::NAN), 1);
    }

    #[test]
    fn what_is_offered_is_what_comes_out() {
        for hz in [60.0, 72.0, 80.0, 89.53, 90.0, 120.0, 144.0] {
            for refreshes in STEPS {
                let limit = limit_for(refreshes, hz);
                assert_eq!(refreshes_per_frame(limit, hz), refreshes, "{refreshes} at {hz} Hz");
                assert!(!explain(limit, hz).contains("counts as"), "{refreshes} at {hz} Hz");
                let mut config = crate::RuntimeConfig::default();
                config.compositor.frame_rate_cap = limit;
                assert!(config.validate().is_ok(), "{limit}");
            }
        }
    }

    #[test]
    fn steps_have_names() {
        assert_eq!(STEPS.map(|step| name(step, 89.53)), ["Every refresh (90)", "Every 2nd (45)", "Every 3rd (30)", "Every 4th (22)"]);
        assert_eq!(name(9, 90.0), "Every 9th (10)");
        assert_eq!(explain(0.0, 90.0), "A new frame at every refresh");
        assert_eq!(explain(45.0, 89.53), "45 a second, each shown twice");
        assert_eq!(explain(53.0, 89.53), "53 counts as 45 a second, each shown twice");
        assert_eq!(explain(72.0, 89.53), "72 counts as 90, one at every refresh");
        assert_eq!(explain(30.0, 90.0), "30 a second, each shown 3 times");
        assert_eq!(explain(144.0, 90.0), "A new frame at every refresh");
    }
}
