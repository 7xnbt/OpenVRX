//! How late the pictures of a window appear on a display.

use crate::timing::Recent;

/// Pictures that show how long the way to the display usually is.
const JUDGED: usize = 90;

/// How long pictures take to the display.
///
/// A display that gets them directly shows them at the refresh they are meant
/// for.  When Windows puts the desktop together first, every one of them
/// appears a refresh or two later.  That is the way they go, and only what
/// takes longer than the others is late.  One that is quicker once in a while
/// doesn't make the others late: a quarter of them has to be.
pub struct Way {
    /// Refreshes by which the last ones appeared later than planned.
    delays: Recent,
}

impl Way {
    pub fn new() -> Self {
        Self { delays: Recent::new(JUDGED) }
    }

    /// A picture meant for `planned_ns` appeared at `shown_ns`.  Says whether
    /// that was later than usual.
    pub fn took(&mut self, planned_ns: u64, shown_ns: u64, period_ns: u64) -> bool {
        let delay = (shown_ns.saturating_sub(planned_ns) + period_ns / 2) / period_ns.max(1);
        self.delays.push(delay);
        delay > u64::from(self.usual())
    }

    /// Refreshes by which every picture appears later than planned.
    pub fn usual(&self) -> u32 {
        self.delays.lower_quarter().unwrap_or(0).min(u64::from(u32::MAX)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: u64 = 10_000_000;

    /// Judge pictures that appear so many refreshes later than planned.
    fn judge(way: &mut Way, delays: &[u64]) -> Vec<bool> {
        // The times that are reported are never quite the planned ones.
        delays.iter().zip([0, 300_000, 900_000].iter().cycle()).map(|(d, off)| way.took(7 * PERIOD, (7 + d) * PERIOD + off, PERIOD)).collect()
    }

    #[test]
    fn a_long_way_to_the_display_is_no_delay() {
        let mut way = Way::new();
        assert_eq!(way.usual(), 0);
        assert_eq!(judge(&mut way, &[1, 1, 1, 2, 1]), [false, false, false, true, false]);
        assert_eq!(way.usual(), 1);
        // A direct way is noticed as soon as a quarter of them took it.
        assert_eq!(judge(&mut way, &[0, 0, 0, 1]), [false, false, false, true]);
        assert_eq!(way.usual(), 0);
        // So are pictures that appear a little early.
        assert!(!way.took(7 * PERIOD, 7 * PERIOD - 100_000, PERIOD));
    }

    #[test]
    fn a_picture_that_is_quicker_than_the_others_does_not_make_them_late() {
        for seldom in [200, 80, 40, 10] {
            let mut way = Way::new();
            let delays: Vec<u64> = (1..=2000).map(|n| u64::from(n % seldom != 0)).collect();
            assert!(!judge(&mut way, &delays).contains(&true), "one in {seldom}");
            assert_eq!((way.usual(), judge(&mut way, &[2])), (1, vec![true]), "one in {seldom}");
        }
    }

    #[test]
    fn a_way_that_stays_longer_becomes_the_usual_one() {
        let mut way = Way::new();
        judge(&mut way, &[0; JUDGED]);
        let late = judge(&mut way, &[2; JUDGED]);
        let noticed = late.iter().position(|late| !late).expect("it becomes the usual one");
        assert!((JUDGED / 2..JUDGED).contains(&noticed) && !late[noticed..].contains(&true), "{noticed}");
        assert_eq!(way.usual(), 2);
    }
}
