//! Types on the keyboard with both hands.
//!
//! Everywhere else one hand is the mouse.  On the keyboard each hand that
//! points at it is a finger of its own: it has its own key, and presses it
//! whatever the other one does meanwhile.
//!
//! Who types fast doesn't let go of the trigger all the way.  So a key goes up
//! as soon as the trigger clearly goes back, and down again as soon as it is
//! clearly pulled further, wherever that is on its way.

use egui::{Pos2, Rect};

use crate::hands::HandState;
use crate::snap::Snap;

/// A key goes down when its trigger has been pulled by this much since it was
/// let go, and at least this far.
const PULL: f32 = 0.2;
const AT_LEAST: f32 = 0.5;
/// It goes up when that went back by this much, or is hardly pulled any more.
const BACK: f32 = 0.2;
const LOOSE: f32 = 0.3;

/// A hand on the keyboard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Finger {
    /// The controller's device index.
    pub device: u32,
    /// Where it is, in points.
    pub at: Pos2,
    /// Where it was pressed down, for as long as it is: the hand may be on
    /// its way to the next key by then.
    pub down: Option<Pos2>,
    /// It was pressed down just now.
    pub tapped: bool,
}

/// A trigger that is a click by how it moves.
#[derive(Debug, Clone, Copy)]
struct Trigger {
    down: bool,
    /// The farthest it was pulled since it went down, or let go since it went
    /// up.
    turn: f32,
}

impl Trigger {
    /// One that is pulled already was pulled for something else.
    fn at(squeeze: f32) -> Self {
        Self { down: squeeze > LOOSE, turn: squeeze }
    }

    /// Follow it.  Returns whether it was pulled just now.
    fn follow(&mut self, squeeze: f32) -> bool {
        let before = self.down;
        self.turn = if self.down { self.turn.max(squeeze) } else { self.turn.min(squeeze) };
        self.down = if self.down { self.turn - squeeze < BACK && squeeze > LOOSE } else { squeeze - self.turn >= PULL && squeeze >= AT_LEAST };
        if self.down != before {
            self.turn = squeeze;
        }
        self.down && !before
    }
}

struct Hand {
    device: u32,
    trigger: Trigger,
    snap: Snap,
    /// The key it is on.
    key: Option<Rect>,
    down: Option<Pos2>,
}

/// What the fingers did.
#[derive(Debug, Default, PartialEq)]
pub struct Typed {
    /// Those on the keyboard.
    pub fingers: Vec<Finger>,
    /// The keyboard looks different now, or something is typed.
    pub changed: bool,
    /// Controllers whose finger has come to another key, and whether it has
    /// pressed one.
    pub felt: Vec<(u32, bool)>,
}

/// The fingers.
#[derive(Default)]
pub struct Fingers {
    hands: Vec<Hand>,
}

impl Fingers {
    /// Follow the hands.  `at` tells where a controller points on the keyboard,
    /// whose keys these are.
    pub fn update(&mut self, states: &[HandState], at: impl Fn(u32) -> Option<Pos2>, keys: &[Rect]) -> Typed {
        let mut typed = Typed::default();
        self.hands.retain(|hand| {
            let there = states.iter().any(|state| state.device == hand.device);
            typed.changed |= !there && hand.key.is_some();
            there
        });
        for state in states {
            let hand = match self.hands.iter().position(|hand| hand.device == state.device) {
                Some(at) => &mut self.hands[at],
                None => {
                    self.hands.push(Hand { device: state.device, trigger: Trigger::at(state.squeeze), snap: Snap::default(), key: None, down: None });
                    self.hands.last_mut().expect("it was just added")
                }
            };
            let pulled = hand.trigger.follow(state.squeeze);
            let before = (hand.key, hand.down);
            let Some(at) = at(state.device) else {
                hand.snap.leave();
                (hand.key, hand.down) = (None, None);
                typed.changed |= before != (None, None);
                continue;
            };
            let at = hand.snap.place(at, keys, false);
            hand.key = keys.iter().find(|key| key.contains(at)).copied();
            hand.down = if pulled { Some(at) } else { hand.down.filter(|_| hand.trigger.down) };
            let tapped = pulled && hand.key.is_some();
            typed.changed |= pulled || before != (hand.key, hand.down);
            if tapped || (hand.key.is_some() && hand.key != before.0) {
                typed.felt.push((state.device, tapped));
            }
            typed.fingers.push(Finger { device: state.device, at, down: hand.down, tapped: pulled });
        }
        typed
    }
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2};

    use super::*;

    const LEFT: u32 = 1;
    const RIGHT: u32 = 2;

    fn keys() -> Vec<Rect> {
        (0..10).map(|n| Rect::from_min_size(pos2(n as f32 * 50.0, 0.0), vec2(50.0, 50.0))).collect()
    }

    fn hand(device: u32, squeeze: f32) -> HandState {
        HandState { device, squeeze, ..HandState::default() }
    }

    /// The keys that are pressed when the triggers go this way, each hand on
    /// its own key.
    fn type_with(fingers: &mut Fingers, on: [Pos2; 2], squeezes: &[[f32; 2]]) -> Vec<u32> {
        let mut pressed = Vec::new();
        for [left, right] in squeezes {
            let typed = fingers.update(&[hand(LEFT, *left), hand(RIGHT, *right)], |device| Some(on[device as usize - 1]), &keys());
            pressed.extend(typed.fingers.iter().filter(|finger| finger.tapped).map(|finger| finger.device));
        }
        pressed
    }

    #[test]
    fn both_hands_type_whatever_the_other_one_does() {
        let mut fingers = Fingers::default();
        let on = [pos2(25.0, 25.0), pos2(425.0, 25.0)];
        // The second key goes down before the first one is up, as it does when
        // somebody types fast.
        let rolled = [[0.0, 0.0], [0.6, 0.0], [1.0, 0.3], [1.0, 0.8], [0.5, 1.0], [0.1, 1.0], [0.7, 1.0], [0.9, 0.4], [0.9, 0.9]];
        assert_eq!(type_with(&mut fingers, on, &rolled), [LEFT, RIGHT, LEFT, RIGHT]);
        // And at the same moment.
        assert_eq!(type_with(&mut fingers, on, &[[0.0, 0.0], [1.0, 1.0]]), [LEFT, RIGHT]);
    }

    #[test]
    fn a_trigger_types_again_before_it_was_let_go_of_entirely() {
        let mut fingers = Fingers::default();
        let on = [pos2(25.0, 25.0); 2];
        let quick = [0.0, 0.5, 0.9, 0.65, 0.9, 1.0, 0.75, 0.96, 0.6, 0.5, 0.72].map(|squeeze| [squeeze, 0.0]);
        assert_eq!(type_with(&mut fingers, on, &quick).len(), 4);
        // A finger that trembles, or pulls slowly, types once.
        let calm = [0.0, 0.2, 0.4, 0.48, 0.52, 0.47, 0.55, 0.5, 0.7, 0.8, 0.75, 0.85, 0.7, 0.8].map(|squeeze| [squeeze, 0.0]);
        assert_eq!(type_with(&mut fingers, on, &calm).len(), 1);
    }

    #[test]
    fn a_trigger_that_was_pulled_elsewhere_types_nothing() {
        let mut fingers = Fingers::default();
        let on = |there: bool| move |_: u32| there.then_some(pos2(25.0, 25.0));
        assert!(!fingers.update(&[hand(LEFT, 1.0)], on(true), &keys()).fingers[0].tapped, "it was down when the hand came");
        fingers.update(&[hand(LEFT, 0.0)], on(false), &keys());
        assert_eq!(fingers.update(&[hand(LEFT, 1.0)], on(false), &keys()), Typed::default());
        let typed = fingers.update(&[hand(LEFT, 1.0)], on(true), &keys());
        assert_eq!((typed.fingers[0].tapped, typed.fingers[0].down, typed.felt), (false, None, vec![(LEFT, false)]));
    }

    #[test]
    fn a_key_stays_the_one_that_was_pressed() {
        let mut fingers = Fingers::default();
        let press = |fingers: &mut Fingers, squeeze: f32, x: f32| fingers.update(&[hand(LEFT, squeeze)], |_| Some(pos2(x, 25.0)), &keys());
        press(&mut fingers, 0.0, 25.0);
        let down = press(&mut fingers, 1.0, 25.0);
        assert_eq!((down.felt.as_slice(), down.changed), ([(LEFT, true)].as_slice(), true));
        assert!(!press(&mut fingers, 1.0, 27.0).changed, "nothing to draw");
        // The hand goes on to the next key before the trigger is back.
        let moved = press(&mut fingers, 0.95, 80.0);
        assert_eq!((moved.fingers[0].at.x, moved.fingers[0].down.map(|at| at.x)), (80.0, Some(25.0)));
        assert_eq!(press(&mut fingers, 0.4, 80.0).fingers[0].down, None);
        // A controller that is gone holds nothing.
        press(&mut fingers, 0.9, 80.0);
        let gone = fingers.update(&[], |_| None, &keys());
        assert!(gone.changed && gone.fingers.is_empty());
    }
}
