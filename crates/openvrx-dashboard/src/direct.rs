//! The desktop in the room used directly, while the dashboard is closed.
//!
//! The hands belong to a game then, and nothing may happen by accident.  A
//! hand whose ray rests on the desktop for a moment is ready, and its next
//! pull of the trigger selects the desktop and does nothing else.  From then
//! on everything works as with the open dashboard for the hands that point at
//! it, while another one plays on.  It ends when a trigger is pulled
//! elsewhere, or when nobody has pointed at it for a while.
//!
//! This only decides who may do what.  What the game doesn't get meanwhile
//! is up to [`crate::taking`].

use glam::Vec3;

use crate::pointer::Part;
use crate::taking::Wanted;

/// A ray rests on the desktop when it has been there for this many seconds,
/// or for this many once the desktop is selected ...
const REST: f32 = 0.2;
const REST_AGAIN: f32 = 0.05;
/// ... and turned more slowly than this meanwhile, in radians per second: an
/// arm that swings past isn't pointing.
const CALM: f32 = 1.2;
/// A hand may leave it for this long, so that nothing flutters at an edge.
const EDGE: f32 = 0.1;
/// Seconds without a hand on it until it isn't selected any more.
const PATIENCE: f32 = 4.0;
/// Seconds its buttons take to appear, and to go.
const APPEAR: f32 = 0.12;
const GO: f32 = 0.2;

/// What a hand does in a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aim {
    /// The controller's device index.
    pub device: u32,
    /// Where its ray goes.
    pub direction: Vec3,
    /// What it points at, if that belongs to the desktop.
    pub on: Option<Part>,
    /// Its trigger is pulled far enough to be a click.
    pub pulled: bool,
    /// Its trigger isn't pulled at all.
    pub loose: bool,
    /// It holds something down that the game doesn't get.
    pub held: bool,
}

/// What came of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    /// Hands that are ready since now.
    pub ready: Vec<u32>,
    /// The hand that has just selected the desktop.
    pub selected: Option<u32>,
    /// It was selected until now.
    pub ended: bool,
}

struct Hand {
    device: u32,
    direction: Vec3,
    pulled: bool,
    /// Seconds it has rested on the desktop.
    rested: f32,
    /// It takes part, and for how many seconds it has pointed elsewhere.
    takes_part: bool,
    off: f32,
    /// Its trigger is still pulled from selecting, which is no click.
    selecting: bool,
}

/// Who uses the desktop.
#[derive(Default)]
pub struct Direct {
    hands: Vec<Hand>,
    selected: bool,
    /// Seconds since a hand was on it.
    alone: f32,
    /// How much of its buttons is there, from 0 to 1.
    shown: f32,
}

impl Direct {
    /// See what the hands do.  With `still` nothing fades.
    pub fn update(&mut self, aims: &[Aim], seconds: f32, still: bool) -> Outcome {
        let mut outcome = Outcome::default();
        self.hands.retain(|hand| aims.iter().any(|aim| aim.device == hand.device));
        let (mut pointed, mut used, mut elsewhere) = (false, false, false);
        for aim in aims {
            let at = self.hands.iter().position(|hand| hand.device == aim.device).unwrap_or_else(|| {
                let Aim { device, direction, pulled, .. } = *aim;
                // A trigger that is down already was pulled for the game.
                self.hands.push(Hand { device, direction, pulled, rested: 0.0, takes_part: false, off: 0.0, selecting: false });
                self.hands.len() - 1
            });
            let hand = &mut self.hands[at];
            let calm = std::mem::replace(&mut hand.direction, aim.direction).angle_between(aim.direction) < CALM * seconds;
            let pull = !std::mem::replace(&mut hand.pulled, aim.pulled) && aim.pulled;
            hand.selecting &= aim.pulled;
            if hand.takes_part {
                hand.off = if aim.on.is_some() || aim.held { 0.0 } else { hand.off + seconds };
                hand.takes_part = hand.off <= EDGE;
                hand.rested = 0.0;
            } else {
                let there = if self.selected { aim.on.is_some() } else { aim.on == Some(Part::Desktop) };
                hand.rested = if there && calm && aim.loose { hand.rested + seconds } else { 0.0 };
                if hand.rested >= if self.selected { REST_AGAIN } else { REST } {
                    (hand.takes_part, hand.off) = (true, 0.0);
                    if !self.selected {
                        outcome.ready.push(hand.device);
                    }
                }
            }
            pointed |= aim.on.is_some() || hand.takes_part && aim.held;
            // Beside it only for a moment it still uses it, unless it pulls there.
            used |= hand.takes_part && (aim.on.is_some() || aim.held || !pull);
            elsewhere |= pull && aim.on.is_none() && !aim.held;
            if pull && !self.selected && hand.takes_part && aim.on.is_some() {
                (hand.selecting, outcome.selected) = (true, Some(hand.device));
            }
        }
        if outcome.selected.is_some() {
            (self.selected, self.alone) = (true, 0.0);
        } else if self.selected {
            self.alone = if pointed { 0.0 } else { self.alone + seconds };
            if elsewhere && !used || self.alone >= PATIENCE {
                outcome.ended = self.stop();
            }
        }
        let step = if still { 1.0 } else { seconds / if self.selected { APPEAR } else { GO } };
        self.shown = if self.selected { self.shown + step } else { self.shown - step }.clamp(0.0, 1.0);
        outcome
    }

    /// The desktop can't be used any more.  Returns whether it was selected.
    pub fn stop(&mut self) -> bool {
        for hand in &mut self.hands {
            (hand.takes_part, hand.rested, hand.selecting) = (false, 0.0, false);
        }
        std::mem::take(&mut self.selected)
    }

    /// Somebody has selected it.
    pub fn is_selected(&self) -> bool {
        self.selected
    }

    /// A hand is ready, or uses it.
    pub fn is_near(&self) -> bool {
        self.hands.iter().any(|hand| hand.takes_part)
    }

    /// This hand is ready, or uses it.
    pub fn takes_part(&self, device: u32) -> bool {
        self.hands.iter().any(|hand| hand.device == device && hand.takes_part)
    }

    /// What this hand does with its buttons is meant for the desktop.
    pub fn uses(&self, device: u32) -> bool {
        self.selected && self.hands.iter().any(|hand| hand.device == device && hand.takes_part && !hand.selecting)
    }

    /// What the game isn't to get of this hand.
    pub fn wants(&self, device: u32) -> Wanted {
        match (self.takes_part(device), self.selected) {
            (false, _) => Wanted::Nothing,
            (true, false) => Wanted::Trigger,
            (true, true) => Wanted::Everything,
        }
    }

    /// Opacity of the buttons below it.
    pub fn buttons(&self) -> f32 {
        self.shown * self.shown * (3.0 - 2.0 * self.shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 90.0;
    const LEFT: u32 = 1;
    const RIGHT: u32 = 2;

    fn aim(device: u32, on: Option<Part>) -> Aim {
        Aim { device, direction: Vec3::NEG_Z, on, pulled: false, loose: true, held: false }
    }

    fn pulled(aim: Aim) -> Aim {
        Aim { pulled: true, loose: false, ..aim }
    }

    /// Do the same for some seconds.  Returns what came of it.
    fn go_on(direct: &mut Direct, aims: &[Aim], seconds: f32) -> Outcome {
        let mut all = Outcome::default();
        for _ in 0..(seconds / FRAME).round() as usize {
            let Outcome { ready, selected, ended } = direct.update(aims, FRAME, false);
            all.ready.extend(ready);
            all.selected = all.selected.or(selected);
            all.ended |= ended;
        }
        all
    }

    /// The right hand has selected the desktop and let go of the trigger.
    fn selected() -> Direct {
        let mut direct = Direct::default();
        let on = aim(RIGHT, Some(Part::Desktop));
        go_on(&mut direct, &[on], 0.3);
        assert_eq!(direct.update(&[pulled(on)], FRAME, false).selected, Some(RIGHT));
        direct.update(&[on], FRAME, false);
        direct
    }

    #[test]
    fn a_hand_is_ready_only_after_it_has_rested_on_the_desktop() {
        let mut direct = Direct::default();
        let on = aim(RIGHT, Some(Part::Desktop));
        assert_eq!(go_on(&mut direct, &[aim(RIGHT, None)], 1.0), Outcome::default());
        assert_eq!(go_on(&mut direct, &[on], 0.15), Outcome::default());
        assert_eq!((direct.wants(RIGHT), direct.is_near()), (Wanted::Nothing, false));
        assert_eq!(go_on(&mut direct, &[on], 0.1).ready, [RIGHT], "once");
        assert_eq!((direct.wants(RIGHT), direct.is_near(), direct.is_selected()), (Wanted::Trigger, true, false));
        assert!(direct.takes_part(RIGHT) && !direct.uses(RIGHT) && direct.buttons() == 0.0);
        // At the edge nothing flutters, and then it is over.
        go_on(&mut direct, &[aim(RIGHT, None)], 0.05);
        assert_eq!(direct.wants(RIGHT), Wanted::Trigger);
        go_on(&mut direct, &[aim(RIGHT, None)], 0.1);
        assert_eq!(direct.wants(RIGHT), Wanted::Nothing);
    }

    #[test]
    fn an_arm_that_swings_past_is_not_ready() {
        let mut direct = Direct::default();
        for step in 0..90 {
            let direction = glam::Quat::from_rotation_y(step as f32 * FRAME * 2.0) * Vec3::NEG_Z;
            assert_eq!(direct.update(&[Aim { direction, ..aim(RIGHT, Some(Part::Desktop)) }], FRAME, false), Outcome::default());
        }
        // Somebody who reads along a line is.
        let ready = (0..90).any(|step| {
            let direction = glam::Quat::from_rotation_y(step as f32 * FRAME * 0.5) * Vec3::NEG_Z;
            !direct.update(&[Aim { direction, ..aim(RIGHT, Some(Part::Desktop)) }], FRAME, false).ready.is_empty()
        });
        assert!(ready);
    }

    #[test]
    fn the_first_pull_selects_and_is_no_click() {
        let mut direct = Direct::default();
        let on = aim(RIGHT, Some(Part::Desktop));
        go_on(&mut direct, &[on], 0.3);
        assert_eq!(direct.update(&[pulled(on)], FRAME, false), Outcome { selected: Some(RIGHT), ..Outcome::default() });
        assert!(direct.is_selected() && !direct.uses(RIGHT), "the pull that selects isn't one for the desktop");
        assert_eq!(direct.wants(RIGHT), Wanted::Everything);
        assert_eq!(go_on(&mut direct, &[pulled(on)], 0.5), Outcome::default());
        assert!(!direct.uses(RIGHT) && direct.buttons() == 1.0, "the buttons are there soon");
        direct.update(&[on], FRAME, false);
        assert!(direct.uses(RIGHT), "the next one is");
        assert_eq!(direct.update(&[pulled(on)], FRAME, false), Outcome::default());
        assert!(direct.uses(RIGHT));
    }

    #[test]
    fn a_trigger_that_is_down_already_is_the_games() {
        for start in [None, Some(Part::Desktop)] {
            let mut direct = Direct::default();
            let on = aim(RIGHT, Some(Part::Desktop));
            // Pulled before the ray came, or before it had rested there.
            direct.update(&[aim(RIGHT, start)], FRAME, false);
            assert_eq!(go_on(&mut direct, &[pulled(on)], 1.0), Outcome::default());
            assert_eq!(direct.wants(RIGHT), Wanted::Nothing);
            // Half let go isn't let go.
            assert_eq!(go_on(&mut direct, &[Aim { loose: false, ..on }], 1.0), Outcome::default());
            assert_eq!(go_on(&mut direct, &[on], 0.3).ready, [RIGHT]);
        }
        // Neither is one that was down when the hand came into view.
        let mut direct = selected();
        let left = aim(LEFT, Some(Part::Desktop));
        assert_eq!(go_on(&mut direct, &[aim(RIGHT, Some(Part::Desktop)), pulled(left)], 0.5), Outcome::default());
        assert!(!direct.uses(LEFT) && direct.wants(LEFT) == Wanted::Nothing);
    }

    #[test]
    fn a_pull_elsewhere_ends_it_unless_the_other_hand_uses_it() {
        let mut direct = selected();
        let on = |hand: u32, part: Part| aim(hand, Some(part));
        // The left hand shoots while the right one uses the desktop.
        for part in [Part::Desktop, Part::Strip, Part::Corner, Part::Keyboard] {
            go_on(&mut direct, &[aim(LEFT, None), on(RIGHT, part)], 0.2);
            assert_eq!(go_on(&mut direct, &[pulled(aim(LEFT, None)), on(RIGHT, part)], 0.2), Outcome::default());
            assert_eq!((direct.wants(LEFT), direct.wants(RIGHT)), (Wanted::Nothing, Wanted::Everything));
        }
        // Also when that one trembles over the edge, or goes from one part to
        // the next, but not when it pulls there itself.
        go_on(&mut direct, &[aim(LEFT, None), on(RIGHT, Part::Desktop)], 0.2);
        direct.update(&[aim(LEFT, None), aim(RIGHT, None)], FRAME, false);
        assert_eq!(direct.update(&[pulled(aim(LEFT, None)), aim(RIGHT, None)], FRAME, false), Outcome::default());
        assert!(direct.is_selected() && direct.uses(RIGHT));
        go_on(&mut direct, &[aim(LEFT, None), on(RIGHT, Part::Desktop)], 0.2);
        assert!(direct.update(&[aim(LEFT, None), pulled(aim(RIGHT, None))], FRAME, false).ended);
        // Nobody does any more: the pull is the game's.
        let mut direct = selected();
        go_on(&mut direct, &[aim(LEFT, None), aim(RIGHT, None)], 0.5);
        assert!(direct.is_selected());
        let outcome = direct.update(&[aim(LEFT, None), pulled(aim(RIGHT, None))], FRAME, false);
        assert!(outcome.ended && !direct.is_selected() && direct.wants(RIGHT) == Wanted::Nothing);
        let after: Vec<f32> = (0..30).map(|_| {
            direct.update(&[aim(LEFT, None), aim(RIGHT, None)], FRAME, false);
            direct.buttons()
        }).collect();
        assert!(after[0] < 1.0 && after[5] > 0.0 && after[29] == 0.0, "the buttons fade out: {after:?}");
    }

    #[test]
    fn it_ends_after_four_seconds_without_a_hand_on_it() {
        let mut direct = selected();
        let away = [aim(LEFT, None), aim(RIGHT, None)];
        assert!(!go_on(&mut direct, &away, 3.8).ended);
        // Who looks in again has as long as before, and counts at once.
        go_on(&mut direct, &[aim(LEFT, Some(Part::Strip)), aim(RIGHT, None)], 0.1);
        assert!(direct.uses(LEFT));
        assert!(!go_on(&mut direct, &away, 3.8).ended);
        assert!(go_on(&mut direct, &away, 0.4).ended);
        // Also when no controller is tracked.
        let mut direct = selected();
        assert!(!go_on(&mut direct, &[], 3.8).ended && go_on(&mut direct, &[], 0.4).ended);
    }

    #[test]
    fn a_hand_that_holds_something_stays_beyond_the_edge() {
        let mut direct = selected();
        let on = aim(RIGHT, Some(Part::Desktop));
        direct.update(&[pulled(on)], FRAME, false);
        let beyond = Aim { held: true, ..pulled(aim(RIGHT, None)) };
        assert_eq!(go_on(&mut direct, &[beyond], 6.0), Outcome::default());
        assert!(direct.uses(RIGHT));
        // Let go there it is over for this hand.
        go_on(&mut direct, &[aim(RIGHT, None)], 0.3);
        assert!(!direct.uses(RIGHT) && direct.is_selected());
    }

    #[test]
    fn a_hand_that_was_lost_starts_anew() {
        let mut direct = selected();
        direct.update(&[aim(LEFT, None)], FRAME, false);
        assert!(direct.is_selected() && !direct.uses(RIGHT));
        // It comes back with its trigger pulled, which is no click.
        let on = aim(RIGHT, Some(Part::Desktop));
        assert_eq!(go_on(&mut direct, &[pulled(on)], 0.5), Outcome::default());
        assert!(!direct.uses(RIGHT));
        go_on(&mut direct, &[on], 0.1);
        assert!(direct.uses(RIGHT));
    }

    #[test]
    fn stopping_ends_it_at_once() {
        let mut direct = selected();
        assert!(direct.stop());
        assert!(!direct.is_selected() && !direct.is_near() && !direct.stop());
        direct.update(&[], FRAME, true);
        assert_eq!(direct.buttons(), 0.0, "without motion they are gone at once");
    }
}
