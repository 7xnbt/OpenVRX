//! Waiting until a plug-in is over.
//!
//! A headset is a dozen devices, and Windows reports each of them. Looking
//! after the first report would show half a headset, so wait until it has been
//! quiet for a moment. But not for long: a device with a loose contact never
//! gets quiet.

use std::time::{Duration, Instant};

/// How patient the watcher is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    /// Look when nothing has been reported for this long ...
    pub quiet: Duration,
    /// ... and at the latest this long after the first report.
    pub longest: Duration,
    /// Check this often for changes that nobody reported, and less often when
    /// nothing has happened for a while: see [`Pace::next_check`].
    pub poll: Duration,
    /// Wait this long for what is still missing of a headset that has just been
    /// plugged in. The cameras of a Dell Visor came 1.1 s after its main board,
    /// and the last part of a Vive 3 s after the first.
    pub arrival: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            quiet: Duration::from_millis(300),
            longest: Duration::from_secs(2),
            poll: Duration::from_secs(3),
            arrival: Duration::from_secs(3),
        }
    }
}

impl Pace {
    /// When to check again, if the last look and the last check were then.
    ///
    /// Somebody who has plugged in a headset and is now looking for the video
    /// cable should soon see that it's found. But a check can ask a graphics
    /// driver, and hours later somebody may be playing.
    pub fn next_check(&self, looked: Instant, checked: Instant) -> Instant {
        // A look is as good as a check.
        let quiet = checked.saturating_duration_since(looked);
        looked.max(checked) + (quiet / 5).clamp(self.poll, self.poll * 10)
    }
}

/// Reports that haven't been looked into yet.
#[derive(Debug)]
pub(crate) struct Pending {
    pace: Pace,
    /// The first and the last report.
    reports: Option<(Instant, Instant)>,
    /// One of them was about displays.
    displays: bool,
}

impl Pending {
    pub fn new(pace: Pace) -> Self {
        Self { pace, reports: None, displays: false }
    }

    /// Something was plugged in or out.
    pub fn report(&mut self, now: Instant, displays: bool) {
        let first = self.reports.map_or(now, |(first, _)| first);
        self.reports = Some((first, now));
        self.displays |= displays;
    }

    /// When to look. `None` while there is nothing to look into.
    pub fn due(&self) -> Option<Instant> {
        let (first, last) = self.reports?;
        Some((last + self.pace.quiet).min(first + self.pace.longest))
    }

    /// Start anew, and say whether displays were concerned.
    pub fn take(&mut self) -> bool {
        self.reports = None;
        std::mem::take(&mut self.displays)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    #[test]
    fn nothing_is_due_without_a_report() {
        assert_eq!(Pending::new(Pace::default()).due(), None);
    }

    #[test]
    fn a_burst_is_one_look_after_it_has_ended() {
        let start = Instant::now();
        let mut pending = Pending::new(Pace::default());
        for milliseconds in [0, 40, 90, 250, 400] {
            pending.report(at(start, milliseconds), false);
            assert!(pending.due() > Some(at(start, milliseconds)));
        }
        assert_eq!(pending.due(), Some(at(start, 700)));
        pending.take();
        assert_eq!(pending.due(), None);
    }

    #[test]
    fn a_device_that_never_gets_quiet_is_looked_at_all_the_same() {
        let start = Instant::now();
        let mut pending = Pending::new(Pace::default());
        for milliseconds in (0..5000).step_by(100) {
            pending.report(at(start, milliseconds), false);
        }
        assert_eq!(pending.due(), Some(at(start, 2000)));
    }

    #[test]
    fn checks_become_rare_while_nothing_happens() {
        let start = Instant::now();
        let next = |looked: u64, checked: u64| {
            let next = Pace::default().next_check(at(start, looked * 1000), at(start, checked * 1000));
            (next - start).as_secs()
        };
        assert_eq!([(0, 0), (0, 10), (0, 60), (0, 120), (0, 3600)].map(|(looked, checked)| next(looked, checked)), [3, 13, 72, 144, 3630]);
        assert_eq!(next(4000, 3990), 4003, "after a look they are frequent again");
    }

    #[test]
    fn a_report_about_displays_is_remembered_until_the_look() {
        let start = Instant::now();
        let mut pending = Pending::new(Pace::default());
        pending.report(start, true);
        pending.report(at(start, 10), false);
        assert!(pending.take());
        pending.report(at(start, 900), false);
        assert!(!pending.take());
    }
}
