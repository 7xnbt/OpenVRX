//! Whether a scene application draws steadily enough to be seen.
//!
//! While a program loads, it draws a frame now and then, seconds apart.  Each
//! would hang in front of the eyes until the next one, and turn into a frozen
//! window as soon as the head moves.  So a program that is still starting
//! gives way to the surroundings quickly, and whoever gave way comes back when
//! it draws steadily again, not with its next single frame.

/// A program that hasn't delivered a frame for this long is stuck or busy with
/// something else; its last picture, hanging in front of the eyes, would only
/// make the user sick.
pub const FROZEN_NS: u64 = 1_000_000_000;
/// The same for one that is still starting: nobody is in the middle of
/// something yet.
const LOADING_NS: u64 = 400_000_000;
/// Without a pause as long as [`FROZEN_NS`] for this time, a program has
/// started.
const STARTED_NS: u64 = 6_000_000_000;
/// Frames that are no further apart than this are steady ...
const STEADY_GAP_NS: u64 = 150_000_000;
/// ... once they come for this long ...
const STEADY_NS: u64 = 300_000_000;
/// ... or without a pause as long as [`FROZEN_NS`] for this long, as those of
/// a program that is always slow.
const LIVELY_NS: u64 = 2_000_000_000;
/// Nobody needs to be told of a shorter wait than this.
const WORTH_TELLING_NS: u64 = 1_000_000_000;
/// A program that has drawn nothing for this long isn't loading.  Some never
/// draw at all.
const GIVEN_UP_NS: u64 = 300_000_000_000;

/// How steadily a program draws.
#[derive(Debug, Default)]
pub struct Presence {
    last_ns: u64,
    /// Since when frames come without a pause that would freeze the picture,
    /// and since when they are steady.
    alive_since_ns: u64,
    steady_since_ns: u64,
    started: bool,
    /// It paused, and hasn't been steady since.
    away: bool,
}

impl Presence {
    /// There is a new frame.
    pub fn frame(&mut self, now_ns: u64) {
        let gap_ns = now_ns.saturating_sub(self.last_ns);
        if gap_ns >= FROZEN_NS {
            self.alive_since_ns = now_ns;
        }
        if gap_ns >= STEADY_GAP_NS {
            self.steady_since_ns = now_ns;
        }
        self.last_ns = now_ns;
        self.started |= self.drew_for_ns() >= STARTED_NS;
        if now_ns.saturating_sub(self.steady_since_ns) >= STEADY_NS || self.drew_for_ns() >= LIVELY_NS {
            self.away = false;
        }
    }

    /// How long its last frames came without a pause.
    fn drew_for_ns(&self) -> u64 {
        self.last_ns.saturating_sub(self.alive_since_ns)
    }

    /// Whether it can be seen at `now_ns`.  Once it has started, only with
    /// `fade_on_hang` does it give way while it draws nothing.
    pub fn is_here(&mut self, now_ns: u64, fade_on_hang: bool) -> bool {
        if self.last_ns == 0 {
            return false;
        }
        let most_ns = match (self.started, fade_on_hang) {
            (false, _) if self.drew_for_ns() < LIVELY_NS => LOADING_NS,
            (false, _) => FROZEN_NS,
            (true, true) => FROZEN_NS,
            (true, false) => u64::MAX,
        };
        self.away |= now_ns.saturating_sub(self.last_ns) >= most_ns;
        !self.away
    }

    /// Whether it has started, or draws so steadily that it seems to have.
    pub fn is_settled(&self) -> bool {
        self.started || self.last_ns.saturating_sub(self.steady_since_ns) >= STEADY_NS
    }

    /// Whether it is still starting, and can't be seen meanwhile.
    pub fn is_loading(&self) -> bool {
        !self.started && (self.away || self.last_ns == 0)
    }
}

/// Which program the user waits for.
#[derive(Debug, Default)]
pub struct Loading {
    session: Option<u32>,
    since_ns: u64,
    told: Option<u32>,
}

impl Loading {
    /// `loading` is the program that is loading now.  Returns what the user
    /// should be told from now on, if that is something else than before:
    /// the program, or that there is none any more.
    pub fn follow(&mut self, loading: Option<u32>, now_ns: u64) -> Option<Option<u32>> {
        if loading != self.session {
            (self.session, self.since_ns) = (loading, now_ns);
        }
        let waited_ns = now_ns.saturating_sub(self.since_ns);
        let tell = loading.filter(|_| (WORTH_TELLING_NS..GIVEN_UP_NS).contains(&waited_ns));
        (tell != self.told).then(|| {
            self.told = tell;
            tell
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    struct Program {
        presence: Presence,
        now_ns: u64,
        fade_on_hang: bool,
    }

    impl Program {
        fn new(fade_on_hang: bool) -> Self {
            Self { presence: Presence::default(), now_ns: 5_000 * MS, fade_on_hang }
        }

        /// Draw a frame every `every_ms` for a while.  Returns how long the
        /// program was seen, in milliseconds.
        fn draw(&mut self, every_ms: u64, for_ms: u64) -> u64 {
            (0..for_ms).filter(|ms| {
                if ms % every_ms == 0 {
                    self.presence.frame(self.now_ns);
                }
                self.now_ns += MS;
                self.presence.is_here(self.now_ns, self.fade_on_hang)
            }).count() as u64
        }

        fn pause(&mut self, for_ms: u64) -> u64 {
            (0..for_ms).filter(|_| {
                self.now_ns += MS;
                self.presence.is_here(self.now_ns, self.fade_on_hang)
            }).count() as u64
        }
    }

    #[test]
    fn a_program_is_seen_from_its_first_frame() {
        let mut program = Program::new(true);
        assert!(!program.presence.is_here(program.now_ns, true));
        assert!(!program.presence.is_settled());
        assert_eq!(program.draw(11, 3_000), 3_000);
        assert!(!program.presence.is_loading() && program.presence.is_settled());
    }

    #[test]
    fn single_frames_of_a_loading_program_dont_hang_in_front_of_the_eyes() {
        for fade_on_hang in [true, false] {
            let mut program = Program::new(fade_on_hang);
            // As in a log: a frame every 4 to 7 seconds, for a minute.
            let seen: u64 = [4_300, 5_000, 6_800, 4_400, 7_000, 5_100].map(|pause| program.draw(pause, pause)).iter().sum();
            assert!(seen <= 400, "seen for {seen} ms of a minute");
            assert!(program.presence.is_loading());
            // Then it runs, and is seen soon and for good.
            let seen = program.draw(11, 10_000);
            assert!((9_650..=9_750).contains(&seen), "{seen}");
            assert!(!program.presence.is_loading());
        }
    }

    #[test]
    fn after_the_start_the_users_choice_counts() {
        let mut program = Program::new(false);
        program.draw(11, 7_000);
        assert_eq!(program.pause(5_000), 5_000, "its last picture stays");
        let mut program = Program::new(true);
        program.draw(11, 7_000);
        let seen = program.pause(5_000);
        assert!((950..=1_000).contains(&seen), "a hitch is no reason to take its world away: {seen}");
        assert!(!program.presence.is_loading(), "it hangs, but it doesn't start any more");
        let seen = program.draw(11, 1_000);
        assert!((600..=750).contains(&seen), "it comes back when it is steady: {seen}");
    }

    #[test]
    fn the_user_is_told_of_a_long_wait_and_of_its_end() {
        let mut loading = Loading::default();
        let second = 1_000 * MS;
        assert_eq!(loading.follow(Some(4), second), None);
        assert_eq!(loading.follow(None, second + 500 * MS), None, "that was quick");
        assert_eq!(loading.follow(Some(4), 2 * second), None);
        assert_eq!(loading.follow(Some(4), 3 * second), Some(Some(4)));
        assert_eq!(loading.follow(Some(4), 4 * second), None, "once is enough");
        assert_eq!(loading.follow(None, 5 * second), Some(None));
        loading.follow(Some(5), 6 * second);
        assert_eq!(loading.follow(Some(5), 8 * second), Some(Some(5)));
        assert_eq!(loading.follow(Some(5), 400 * second), Some(None), "it never draws");
    }

    #[test]
    fn a_program_that_is_always_slow_is_seen_all_the_same() {
        let mut program = Program::new(true);
        program.draw(500, 5_000);
        assert_eq!(program.draw(500, 10_000), 10_000);
    }
}
