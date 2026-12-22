//! What a click of the system button does: one opens or closes the
//! dashboard, two quick ones turn the headset's camera on or off.
//!
//! While double clicks count, a single click waits until no second one can
//! come, like SteamVR's.  Without a camera to turn on nothing waits.

/// Longest time between the two clicks of a double click.
pub(super) const DOUBLE_CLICK_NS: u64 = 350_000_000;

/// What the clicks ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Click {
    /// Open or close the dashboard.
    Dashboard,
    /// Turn the camera on or off.
    Camera,
}

/// Clicks that may still become a double click.
#[derive(Debug, Default)]
pub(super) struct Clicks {
    /// When the click came that waits for a second one.
    waiting: Option<u64>,
}

impl Clicks {
    /// A click at `now_ns`.  `double` says whether double clicks count.
    pub(super) fn click(&mut self, now_ns: u64, double: bool) -> Option<Click> {
        if !double {
            return Some(Click::Dashboard);
        }
        match self.waiting.take() {
            Some(first) if now_ns.saturating_sub(first) <= DOUBLE_CLICK_NS => Some(Click::Camera),
            Some(_) => {
                // Too late for the first; this one waits in its place.
                self.waiting = Some(now_ns);
                Some(Click::Dashboard)
            }
            None => {
                self.waiting = Some(now_ns);
                None
            }
        }
    }

    /// No click at `now_ns`: a waiting one becomes a single click once no
    /// second one can come.
    pub(super) fn wait(&mut self, now_ns: u64) -> Option<Click> {
        let first = self.waiting?;
        (now_ns.saturating_sub(first) > DOUBLE_CLICK_NS).then(|| {
            self.waiting = None;
            Click::Dashboard
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn one_click_opens_the_dashboard_at_once_without_double_clicks() {
        let mut clicks = Clicks::default();
        assert_eq!(clicks.click(0, false), Some(Click::Dashboard));
        assert_eq!(clicks.click(100 * MS, false), Some(Click::Dashboard));
        assert_eq!(clicks.wait(10_000 * MS), None);
    }

    #[test]
    fn two_quick_clicks_turn_the_camera_and_leave_the_dashboard() {
        let mut clicks = Clicks::default();
        assert_eq!(clicks.click(0, true), None);
        assert_eq!(clicks.wait(200 * MS), None);
        assert_eq!(clicks.click(300 * MS, true), Some(Click::Camera));
        assert_eq!(clicks.wait(2_000 * MS), None, "nothing is left over");
    }

    #[test]
    fn a_lone_click_opens_the_dashboard_once_no_second_can_come() {
        let mut clicks = Clicks::default();
        assert_eq!(clicks.click(0, true), None);
        assert_eq!(clicks.wait(DOUBLE_CLICK_NS + MS), Some(Click::Dashboard));
        assert_eq!(clicks.wait(DOUBLE_CLICK_NS + 2 * MS), None);
        // A late second click is a click of its own.
        assert_eq!(clicks.click(5_000 * MS, true), None);
        assert_eq!(clicks.click(5_000 * MS + DOUBLE_CLICK_NS + MS, true), Some(Click::Dashboard));
        assert_eq!(clicks.wait(9_000 * MS), Some(Click::Dashboard));
    }
}
