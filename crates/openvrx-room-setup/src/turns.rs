//! Whose turn it is: the room can be set up on the PC and in the headset,
//! but only in one of them at a time.
//!
//! The app that has a setup under way says so again and again
//! ([`Claim`]); the runtime keeps who it is ([`Turns`]) and forgets them when
//! they fall silent.  Meanwhile the other app doesn't ask for a play area,
//! and shows where the setup goes on, with a way to take it over.

use std::time::{Duration, Instant};

pub use openvrx_core::events::SetupPlace;

use crate::{RoomSetup, Stage, Wizard};

/// Whoever sets the room up is forgotten when they say nothing for this
/// long.
const FORGOTTEN: Duration = Duration::from_secs(10);
/// So they say it this often, in seconds.
const REMIND: f64 = 3.0;
/// The runtime's answer to somebody who takes over is here by then, in
/// seconds.
const ANSWERED: f64 = 3.0;
/// A setup that the user has left is kept for this long, so that they can go
/// on where they were.
pub const SETUP_KEPT: Duration = Duration::from_secs(600);

/// What the other app says while the room is set up there: a heading and a
/// text.
pub fn set_up_there(place: SetupPlace) -> (&'static str, &'static str) {
    let title = match place {
        SetupPlace::Pc => "It is being set up on the PC",
        SetupPlace::Headset => "It is being set up in the headset",
    };
    (title, "Go on there. This page follows when it is done.")
}

/// Who sets the room up, as the runtime keeps it.
#[derive(Debug, Default)]
pub struct Turns {
    holder: Option<(SetupPlace, Instant)>,
    /// When a setup was left that the user can still go on with.
    left: Option<Instant>,
}

impl Turns {
    /// Who it is.
    pub fn holder(&self) -> Option<SetupPlace> {
        self.holder.map(|(place, _)| place)
    }

    /// Whether the user has left a setup and can still go on with it.  It is
    /// nobody's turn because of that.
    pub fn is_left(&self) -> bool {
        self.left.is_some()
    }

    /// A setup was left at this time, or there is none any more that could be
    /// gone on with.
    pub fn leave(&mut self, at: Option<Instant>) {
        self.left = at;
    }

    /// Whether somebody may draw: nobody else sets the room up.  Tools that
    /// don't say who they are may.
    pub fn may_draw(&self, by: Option<SetupPlace>) -> bool {
        self.holder().is_none_or(|holder| by.is_none_or(|by| by == holder))
    }

    /// Somebody has a setup under way, or doesn't any more.  Only with
    /// `take_over` it is taken from somebody else.  True when it is another
    /// one's turn now.
    pub fn tell(&mut self, by: SetupPlace, under_way: bool, take_over: bool, now: Instant) -> bool {
        let before = self.holder();
        match (under_way, before) {
            (true, Some(holder)) if holder != by && !take_over => {}
            (true, _) => self.holder = Some((by, now)),
            (false, Some(holder)) if holder == by => self.holder = None,
            (false, _) => {}
        }
        self.holder() != before
    }

    /// Forget somebody who fell silent, and a setup that nobody came back to.
    /// True when either happened.
    pub fn forget(&mut self, now: Instant) -> bool {
        let silent = self.holder.is_some_and(|(_, last)| now.saturating_duration_since(last) >= FORGOTTEN);
        if silent {
            self.holder = None;
        }
        let given_up = self.left.take_if(|left| now.saturating_duration_since(*left) >= SETUP_KEPT).is_some();
        silent || given_up
    }
}

/// Something to say to the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Told {
    /// The setup is under way here, or not any more.
    pub under_way: bool,
    /// Take it from whoever has it.
    pub take_over: bool,
}

/// What an app says about its own setup.
#[derive(Debug)]
pub struct Claim {
    me: SetupPlace,
    /// The user wanted to go on here: counts from the first page on.
    wanted: bool,
    /// When they said so, until the runtime was told.
    taking: Option<f64>,
    /// Until then it counts as taken over, whatever the runtime has said.
    trust: f64,
    /// When the runtime was told last.
    said: Option<f64>,
}

impl Claim {
    /// For the app that runs here.
    pub fn new(me: SetupPlace) -> Self {
        Self { me, wanted: false, taking: None, trust: f64::NEG_INFINITY, said: None }
    }

    /// Where the room is set up, if that isn't here.  `holder` is what the
    /// runtime said last; `now` is in seconds.
    pub fn elsewhere(&self, holder: Option<SetupPlace>, now: f64) -> Option<SetupPlace> {
        holder.filter(|holder| *holder != self.me && now >= self.trust)
    }

    /// The user wants to go on here.
    pub fn take_over(&mut self, now: f64) {
        (self.wanted, self.taking, self.trust) = (true, Some(now), now + ANSWERED);
    }

    /// Whether this app's setup still fits the `saved` room of a tracking
    /// `space` ([`Wizard::fits`]), with regard to whose turn it is.  `holder`
    /// has to be as new as the room is: whoever had a turn has saved theirs
    /// before they let go of it.
    pub fn fits(&self, wizard: &mut Wizard, saved: &RoomSetup, space: Option<&str>, holder: Option<SetupPlace>, now: f64) -> bool {
        if self.elsewhere(holder, now).is_some() {
            wizard.give_way();
        }
        let fits = wizard.fits(saved, space);
        // Only what the runtime says counts, not that nobody has it.
        if fits && holder == Some(self.me) {
            wizard.go_on();
        }
        fits
    }

    /// Look at this app's setup, while its page is shown, and return what
    /// the runtime has to hear.
    pub fn step(&mut self, wizard: Option<&Wizard>, holder: Option<SetupPlace>, now: f64) -> Option<Told> {
        let goes_on = wizard.is_some_and(|wizard| wizard.is_under_way() || (self.wanted && wizard.stage() != Stage::Done));
        if !goes_on {
            (self.wanted, self.taking) = (false, None);
            return self.said.take().map(|_| Told { under_way: false, take_over: false });
        }
        if self.elsewhere(holder, now).is_some() {
            // The other one has it now; nothing is said until it ends there.
            (self.wanted, self.said) = (false, None);
            return None;
        }
        let take_over = self.taking.take().is_some();
        if !take_over && self.said.is_some_and(|said| now - said < REMIND) {
            return None;
        }
        self.said = Some(now);
        Some(Told { under_way: true, take_over })
    }
}

#[cfg(test)]
mod tests {
    use super::SetupPlace::{Headset, Pc};
    use super::*;
    use crate::{CalibrationQuality, Method, Seen, SpaceKind};
    use glam::{Vec2, Vec3};

    fn begun() -> Wizard {
        let mut wizard = Wizard::new(&RoomSetup::default());
        assert!(wizard.next(&Seen { headset: true, head: Some((Vec3::Y, 0.0)), ..Seen::default() }));
        wizard
    }

    #[test]
    fn it_is_the_turn_of_whoever_began_until_they_end_or_fall_silent() {
        let (mut turns, start) = (Turns::default(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(turns.may_draw(Some(Pc)) && turns.tell(Pc, true, false, at(0)));
        assert!(!turns.tell(Headset, true, false, at(1)), "it is taken");
        assert!(!turns.tell(Headset, false, false, at(1)), "and nobody else ends it");
        assert_eq!(turns.holder(), Some(Pc));
        assert!(turns.may_draw(Some(Pc)) && turns.may_draw(None) && !turns.may_draw(Some(Headset)));
        assert!(!turns.tell(Pc, true, false, at(8)) && !turns.forget(at(12)), "said again");
        assert!(turns.forget(at(18)) && !turns.forget(at(30)));
        assert!(turns.tell(Pc, true, false, at(31)));
        assert!(turns.tell(Headset, true, true, at(32)), "taken over on purpose");
        assert!(turns.tell(Headset, false, false, at(33)) && turns.holder().is_none());
    }

    #[test]
    fn a_setup_that_was_left_is_nobodys_turn_and_kept_for_ten_minutes() {
        let (mut turns, start) = (Turns::default(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        turns.tell(Headset, true, false, at(0));
        turns.tell(Headset, false, false, at(5));
        assert!(!turns.is_left(), "it was given up");
        turns.leave(Some(at(5)));
        assert!(turns.is_left() && turns.holder().is_none() && turns.may_draw(Some(Pc)));
        assert!(!turns.forget(at(604)) && turns.is_left());
        assert!(turns.forget(at(605)) && !turns.is_left() && !turns.forget(at(606)));
    }

    #[test]
    fn an_app_says_again_and_again_that_its_setup_is_under_way() {
        let (mut claim, wizard) = (Claim::new(Headset), begun());
        let first = Wizard::new(&RoomSetup::default());
        assert_eq!(claim.step(Some(&first), None, 0.0), None, "nothing was begun yet");
        let on = Told { under_way: true, take_over: false };
        assert_eq!(claim.step(Some(&wizard), None, 1.0), Some(on));
        assert_eq!(claim.step(Some(&wizard), Some(Headset), 2.0), None);
        assert_eq!(claim.step(Some(&wizard), Some(Headset), 4.5), Some(on));
        assert_eq!(claim.step(None, Some(Headset), 5.0), Some(Told { under_way: false, take_over: false }));
        assert_eq!(claim.step(None, None, 60.0), None, "once");
    }

    /// One of the two apps with its setup.
    struct App {
        claim: Claim,
        wizard: Option<Wizard>,
    }

    impl App {
        fn new(me: SetupPlace, room: &RoomSetup) -> Self {
            Self { claim: Claim::new(me), wizard: Some(Wizard::new(room)) }
        }

        /// What an app does again and again.
        fn look(&mut self, room: &RoomSetup, turns: &mut Turns, start: Instant, now: f64) {
            if let Some(wizard) = self.wizard.as_mut().filter(|wizard| wizard.stage() != Stage::Done) {
                if !self.claim.fits(wizard, room, None, turns.holder(), now) {
                    self.wizard = None;
                }
            }
            if let Some(told) = self.claim.step(self.wizard.as_ref(), turns.holder(), now) {
                turns.tell(self.claim.me, told.under_way, told.take_over, start + Duration::from_secs_f64(now));
            }
        }

        /// Go through the steps with the floor that is there, up to `stage`.
        fn go_to(&mut self, stage: Stage) {
            let seen = Seen { headset: true, head: Some((Vec3::new(0.2, 1.6, 0.1), 0.3)), ..Seen::default() };
            let wizard = self.wizard.as_mut().unwrap();
            wizard.choose(SpaceKind::RoomScale);
            assert!(wizard.keep_floor(&seen));
            while wizard.stage() < stage {
                if wizard.stage() == Stage::Area {
                    wizard.use_method(Method::Size);
                    wizard.set_size(Vec2::new(3.0, 2.2));
                    wizard.follow(&seen);
                }
                assert!(wizard.next(&seen));
            }
        }
    }

    #[test]
    fn after_a_takeover_the_old_setup_only_goes_on_when_nothing_was_saved() {
        for (first, second) in [(Pc, Headset), (Headset, Pc)] {
            for saves in [true, false] {
                let (mut turns, start) = (Turns::default(), Instant::now());
                let mut room = RoomSetup::default();
                room.make_stationary(Vec3::ZERO, 0.0, 1.0, 0.1, CalibrationQuality::Good);
                let mut old = App::new(first, &room);
                old.go_to(Stage::Area);
                old.look(&room, &mut turns, start, 0.0);
                assert_eq!(turns.holder(), Some(first));
                let mut new = App::new(second, &room);
                new.claim.take_over(5.0);
                for now in [5.0, 5.1, 9.0] {
                    new.look(&room, &mut turns, start, now);
                    old.look(&room, &mut turns, start, now);
                    assert_eq!(turns.holder(), Some(second));
                }
                if saves {
                    // On the floor that was there.
                    new.go_to(Stage::Check);
                    let done = new.wizard.as_mut().unwrap().finish(&room).unwrap();
                    assert_eq!(done.floor_height, room.floor_height);
                    room = done;
                } else {
                    new.wizard = None;
                }
                for now in [10.0, 10.1, 14.0, 20.0] {
                    new.look(&room, &mut turns, start, now);
                    old.look(&room, &mut turns, start, now);
                }
                assert_eq!(old.wizard.is_some(), !saves, "{first:?}");
                assert_eq!(turns.holder(), (!saves).then_some(first), "{first:?}");
                assert_eq!(new.claim.elsewhere(turns.holder(), 20.0), (!saves).then_some(first), "the last page stays");
                // Once it goes on, a tool that drags the room ends it as
                // little as before.
                room.play_area_center.x += 0.5;
                old.look(&room, &mut turns, start, 21.0);
                assert_eq!(old.wizard.is_some(), !saves, "{first:?}");
            }
        }
    }

    #[test]
    fn only_the_user_takes_it_over() {
        let (mut claim, wizard) = (Claim::new(Headset), begun());
        assert_eq!((claim.elsewhere(Some(Pc), 0.0), claim.elsewhere(Some(Headset), 0.0)), (Some(Pc), None));
        assert_eq!(claim.step(Some(&wizard), Some(Pc), 0.0), None);
        // Also from the first page, where nothing was begun yet.
        let first = Wizard::new(&RoomSetup::default());
        claim.take_over(1.0);
        assert_eq!(claim.elsewhere(Some(Pc), 1.1), None, "the page doesn't wait for the runtime");
        assert_eq!(claim.step(Some(&first), Some(Pc), 1.1), Some(Told { under_way: true, take_over: true }));
        assert_eq!(claim.step(Some(&first), Some(Headset), 4.2), Some(Told { under_way: true, take_over: false }));
        // The other app takes it back.
        assert_eq!(claim.elsewhere(Some(Pc), 6.0), Some(Pc));
        assert_eq!(claim.step(Some(&first), Some(Pc), 6.0), None);
        assert_eq!(claim.step(Some(&first), None, 7.0), None, "nothing was begun here");
    }
}
