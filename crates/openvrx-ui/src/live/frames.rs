//! What a stretch of display refreshes says about performance.

use openvrx_ipc::status::RefreshTiming;

/// What the headset showed at a refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A new frame of the application.
    Fresh,
    /// The application's last frame again, turned to the new head pose.
    Repeated,
    /// Something else than an application.
    NoApplication,
    /// The compositor itself was late before this one.
    Missed,
}

impl Verdict {
    /// Of one refresh.
    pub fn of(refresh: &RefreshTiming) -> Verdict {
        if refresh.missed > 0 {
            Verdict::Missed
        } else if refresh.session == 0 {
            Verdict::NoApplication
        } else if refresh.fresh {
            Verdict::Fresh
        } else {
            Verdict::Repeated
        }
    }
}

/// The middle and the slow end of a list of times.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spread {
    /// Half of them are shorter.
    pub median: f32,
    /// Only one in a hundred is longer.
    pub p99: f32,
}

impl Spread {
    /// Of these times; `None` without any.
    pub fn of(times: impl Iterator<Item = f32>) -> Option<Spread> {
        let mut times: Vec<f32> = times.filter(|t| t.is_finite()).collect();
        times.sort_by(f32::total_cmp);
        let at = |part: f32| times.get(((times.len().max(1) - 1) as f32 * part).round() as usize).copied();
        Some(Spread { median: at(0.5)?, p99: at(0.99)? })
    }
}

/// Numbers about a stretch of refreshes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameSummary {
    /// Refreshes the headset had, with those the compositor missed.
    pub refreshes: u32,
    /// New frames of the application.
    pub fresh: u32,
    /// Refreshes at which its last frame was shown again.
    pub repeated: u32,
    /// Refreshes the compositor missed.
    pub missed: u32,
    /// Pictures the display showed at another refresh than theirs.
    pub mistimed: u32,
    /// New frames per second.
    pub fps: f32,
    /// The application's times per new frame.
    pub app_cpu: Option<Spread>,
    pub app_gpu: Option<Spread>,
    /// The compositor's times per refresh.
    pub compositor_cpu: Option<Spread>,
    pub compositor_gpu: Option<Spread>,
    /// How old the head pose is when the light of the frame leaves the panel.
    pub pose_age: Option<Spread>,
}

impl FrameSummary {
    /// Of these refreshes, oldest first.
    pub fn of(refreshes: &[RefreshTiming]) -> FrameSummary {
        let app = || refreshes.iter().filter(|r| r.session != 0);
        let fresh = || app().filter(|r| r.fresh);
        let missed: u32 = refreshes.iter().map(|r| r.missed).sum();
        let seconds = match refreshes {
            [first, .., last] => ((last.at_ms - first.at_ms) / 1000.0) as f32,
            _ => 0.0,
        };
        // The first refresh begins the stretch; what it shows came before.
        let shown = refreshes.iter().skip(1).filter(|r| r.session != 0 && r.fresh).count();
        // Zero stands for a refresh at which nothing was drawn.
        let measured = |time: fn(&RefreshTiming) -> f32| Spread::of(refreshes.iter().map(time).filter(|t| *t > 0.0));
        FrameSummary {
            refreshes: refreshes.len() as u32 + missed,
            fresh: fresh().count() as u32,
            repeated: app().filter(|r| !r.fresh).count() as u32,
            missed,
            mistimed: refreshes.iter().map(|r| r.mistimed).sum(),
            fps: if seconds > 0.0 { shown as f32 / seconds } else { 0.0 },
            app_cpu: Spread::of(fresh().map(|r| r.app_cpu_ms)),
            app_gpu: Spread::of(fresh().map(|r| r.app_gpu_ms)),
            compositor_cpu: measured(|r| r.compositor_cpu_ms),
            compositor_gpu: measured(|r| r.compositor_gpu_ms),
            pose_age: measured(|r| r.pose_age_ms),
        }
    }

    /// The share of refreshes, from 0 to 1, with a new frame, of those that
    /// showed the application at all.
    pub fn fresh_share(&self) -> Option<f32> {
        let shown = self.fresh + self.repeated;
        (shown > 0).then(|| self.fresh as f32 / shown as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game at 90 Hz that is late every third time.
    fn game() -> Vec<RefreshTiming> {
        (0..91)
            .map(|i| RefreshTiming {
                seq: i,
                at_ms: i as f64 * 1000.0 / 90.0,
                session: 7,
                fresh: i % 3 != 0,
                missed: u32::from(i == 50) * 2,
                mistimed: u32::from(i > 80),
                app_cpu_ms: 4.0,
                app_gpu_ms: if i == 20 { 30.0 } else { 9.0 },
                compositor_cpu_ms: 0.4,
                compositor_gpu_ms: 0.8,
                pose_age_ms: 12.0,
            })
            .collect()
    }

    #[test]
    fn a_summary_counts_new_repeated_and_missed_frames() {
        let summary = FrameSummary::of(&game());
        assert_eq!((summary.fresh, summary.repeated, summary.missed, summary.refreshes), (60, 31, 2, 93));
        assert_eq!(summary.mistimed, 10);
        assert!((summary.fps - 60.0).abs() < 0.01, "{}", summary.fps);
        assert_eq!(summary.app_gpu, Some(Spread { median: 9.0, p99: 9.0 }));
        assert!((summary.fresh_share().unwrap() - 60.0 / 91.0).abs() < 1e-6);
    }

    #[test]
    fn without_refreshes_there_are_no_numbers() {
        let summary = FrameSummary::of(&[]);
        assert_eq!(summary, FrameSummary::default());
        assert_eq!(summary.fresh_share(), None);
        // One refresh alone has no length in time.
        assert_eq!(FrameSummary::of(&game()[1..2]).fps, 0.0);
    }

    #[test]
    fn each_refresh_has_one_verdict() {
        let mut refresh = game()[1];
        assert_eq!(Verdict::of(&refresh), Verdict::Fresh);
        refresh.fresh = false;
        assert_eq!(Verdict::of(&refresh), Verdict::Repeated);
        refresh.session = 0;
        assert_eq!(Verdict::of(&refresh), Verdict::NoApplication);
        refresh.missed = 1;
        assert_eq!(Verdict::of(&refresh), Verdict::Missed);
    }
}
