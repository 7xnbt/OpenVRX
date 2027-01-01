//! Turns controllers into a pointer.
//!
//! One hand leads: its ray is the mouse.  Pulling the trigger of the other
//! hand makes that one lead, without clicking.  Hands tremble, and pulling a
//! trigger tilts the controller, so the ray is steadied, and it stays put
//! while the trigger is pulled unless the hand clearly moves
//! ([`crate::aim`]).

use glam::Vec2;
use openvrx_config::Steadiness;

use crate::aim::Aiming;
use crate::geometry::{Hit, Ray};
use crate::hands::HandState;

/// The lead changes when the leading hand points past the dashboard for this
/// long while the other one points at it.
const IDLE: f32 = 0.3;
/// Stick positions below this mean nothing.
const DEAD_ZONE: f32 = 0.18;
/// Points per second with the stick all the way.
const STICK_SPEED: f32 = 1100.0;
/// Points per half of the trackpad.
const PAD_SPEED: f32 = 320.0;
/// How fast scrolling with the trackpad fades out, per second.
const PAD_FRICTION: f32 = 4.5;
/// A finger on the trackpad of a hand that holds something rests while it
/// stays this close to where it lies.
const RESTS: f32 = 0.1;

/// The parts of the dashboard a pointer can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// A menu above the bar.
    Popover,
    /// The keyboard.
    Keyboard,
    /// The bar and the handle below it.
    Bar,
    /// A page in front of the main panel: the desktop, or another program's.
    Page,
    /// The desktop away from the main panel: theater, detached or on a hand.
    Desktop,
    /// The handle and the buttons below it.
    Strip,
    /// The corner it is pulled larger and smaller by.
    Corner,
    /// The main panel.
    Panel,
    /// The rail to the left of the main panel.
    Rail,
    /// The buttons right below the main panel.
    Controls,
    /// A message.
    Notice,
    /// Another program's overlay in the world.
    World(u32),
}

/// What a ray points at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    /// The part.
    pub part: Part,
    /// Where on it and how far away.
    pub hit: Hit,
}

/// Something a button did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It went down.
    Pressed,
    /// It went up.
    Released,
}

/// What a hand that points somewhere looks like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beam {
    /// The controller's device index.
    pub device: u32,
    /// The controller's own pose.
    pub pose: openvrx_ipc::shared::Placement,
    /// Where it points.
    pub ray: Ray,
    /// The hand hardly moves, so its beam can be kept where it is.
    pub calm: bool,
    /// What it points at.
    pub touch: Option<Touch>,
    /// This hand is the mouse.
    pub leads: bool,
}

impl Beam {
    /// It is on the keyboard, where every hand types for itself (see
    /// [`crate::fingers`]).
    pub fn types(&self) -> bool {
        self.touch.is_some_and(|touch| touch.part == Part::Keyboard)
    }
}

/// What the pointer did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pointing {
    /// The leading controller's device index.
    pub device: Option<u32>,
    /// The leading hand's ray.
    pub ray: Option<Ray>,
    /// What it points at.  While a button is held this stays the part it went
    /// down on, and places beyond the part's edges are possible.
    pub touch: Option<Touch>,
    /// The trigger.
    pub primary: Option<Change>,
    /// The button that acts as the right mouse button.
    pub secondary: Option<Change>,
    /// A button is held down on something.
    pub held: bool,
    /// The trigger of some hand was pulled just now, wherever it points except
    /// at the keyboard.
    pub pulled: bool,
    /// How far to scroll, in points; y up.
    pub scroll: Vec2,
    /// The stick of the leading hand.  Where there is none, a finger that
    /// moves over the trackpad does the same while something is held.
    pub stick: Vec2,
    /// Every hand that can be seen pointing.
    pub beams: Vec<Beam>,
}

/// Looks for what the ray of a controller points at: at any part, or only at
/// the given one, also beyond its edges.
pub type Find<'a> = &'a dyn Fn(u32, &Ray, Option<Part>) -> Option<Touch>;

struct Hand {
    device: u32,
    aiming: Aiming,
    /// The state before this one.
    before: HandState,
    /// Buttons that went down while this hand led, so that letting them go
    /// means something.
    primary: bool,
    secondary: bool,
    /// Seconds since it pointed at the dashboard.
    idle: f32,
}

/// The pointer.
#[derive(Default)]
pub struct Pointer {
    hands: Vec<Hand>,
    leader: Option<u32>,
    /// Who led until it pointed at nothing for a while.  It leads again as
    /// soon as it points at something, unless the other hand has clicked.
    lent: Option<u32>,
    /// The part a button went down on.
    held: Option<Part>,
    last: Option<Touch>,
    /// The finger on the trackpad a moment ago, and how fast it scrolls.
    finger: Option<Vec2>,
    momentum: Vec2,
    /// Where it rests on that while something is held.
    rest: Option<Vec2>,
}

fn change(before: bool, now: bool) -> Option<Change> {
    match (before, now) {
        (false, true) => Some(Change::Pressed),
        (true, false) => Some(Change::Released),
        _ => None,
    }
}

fn beyond_dead_zone(stick: Vec2) -> Vec2 {
    let push = |v: f32| ((v.abs() - DEAD_ZONE) / (1.0 - DEAD_ZONE)).clamp(0.0, 1.0).powf(1.6) * v.signum();
    Vec2::new(push(stick.x), push(stick.y))
}

impl Pointer {
    /// Forget what was pressed and where the hands were, when the dashboard
    /// opens or closes.  Whoever led still does.
    pub fn reset(&mut self) {
        *self = Self { leader: self.leader, ..Self::default() };
    }

    /// This hand leads from now on, as if it had pulled its trigger.
    pub fn lead_with(&mut self, device: u32) {
        if self.leader != Some(device) {
            self.lead(device);
        }
    }

    /// Follow the hands for `seconds`.
    pub fn update(&mut self, states: &[HandState], seconds: f32, steadiness: Steadiness, find: Find<'_>) -> Pointing {
        self.hands.retain(|h| states.iter().any(|s| s.device == h.device && s.ray.is_some()));
        let mut pointing = Pointing::default();
        let mut triggers = Vec::new();
        for state in states {
            let Some(ray) = state.ray else { continue };
            let hand = match self.hands.iter().position(|h| h.device == state.device) {
                Some(at) => &mut self.hands[at],
                None => {
                    self.hands.push(Hand {
                        device: state.device,
                        aiming: Aiming::at(&ray),
                        // A button that is down already was meant for
                        // something else.
                        before: *state,
                        primary: false,
                        secondary: false,
                        idle: 0.0,
                    });
                    self.hands.last_mut().expect("it was just added")
                }
            };
            let aim = hand.aiming.next(&ray, state.squeeze, seconds, steadiness);
            let ray = aim.ray;
            let touch = find(state.device, &ray, None);
            hand.idle = if touch.is_some() { 0.0 } else { hand.idle + seconds };
            pointing.beams.push(Beam { device: state.device, pose: state.pose, ray, calm: aim.calm, touch, leads: false });
            triggers.push((state.device, change(hand.before.trigger, state.trigger) == Some(Change::Pressed)));
        }
        let types = |device: u32| pointing.beams.iter().any(|b| b.device == device && b.types());
        pointing.pulled = triggers.iter().any(|(device, pulled)| *pulled && !types(*device));
        // A controller that got lost with a button down lets go of it before
        // another hand leads.
        let lost = self.held.is_some() && !pointing.beams.iter().any(|b| Some(b.device) == self.leader);
        let lead_changed = !lost && self.choose_leader(&pointing.beams, &triggers);
        let leader = self.leader;
        let beam = pointing.beams.iter_mut().find(|b| Some(b.device) == leader);
        let hand = self.hands.iter_mut().find(|h| Some(h.device) == leader);
        let state = states.iter().find(|s| Some(s.device) == leader);
        if let (Some(beam), Some(hand), Some(state)) = (beam, hand, state) {
            beam.leads = true;
            pointing.device = Some(beam.device);
            pointing.ray = Some(beam.ray);
            let stick = beyond_dead_zone(state.stick);
            // What is held stays held, even past its edge.
            if let Some(part) = self.held {
                beam.touch = find(beam.device, &beam.ray, Some(part)).or(self.last.filter(|t| t.part == part));
            }
            pointing.touch = beam.touch;

            let on_something = beam.touch.is_some() && !lead_changed;
            let pressed = |before: bool, now: bool| change(before, now).filter(|c| *c == Change::Pressed && on_something);
            if pressed(hand.before.trigger, state.trigger).is_some() {
                self.lent = None;
                (hand.primary, pointing.primary) = (true, Some(Change::Pressed));
            } else if hand.primary && !state.trigger {
                (hand.primary, pointing.primary) = (false, Some(Change::Released));
            }
            if pressed(hand.before.secondary, state.secondary).is_some() {
                (hand.secondary, pointing.secondary) = (true, Some(Change::Pressed));
            } else if hand.secondary && !state.secondary {
                (hand.secondary, pointing.secondary) = (false, Some(Change::Released));
            }
            pointing.held = hand.primary || hand.secondary;
            self.held = if pointing.held { self.held.or(beam.touch.map(|t| t.part)) } else { None };
            pointing.scroll = Self::scroll(&mut self.finger, &mut self.momentum, state, stick, seconds);
            let swipe = Self::swipe(&mut self.rest, state.pad.filter(|_| pointing.held), seconds);
            pointing.stick = if state.has_stick { stick } else { swipe };
        } else if self.held.take().is_some() {
            // The controller got lost with a button down.
            pointing.touch = self.last;
            pointing.primary = Some(Change::Released);
            pointing.secondary = Some(Change::Released);
        }
        for hand in &mut self.hands {
            if let Some(state) = states.iter().find(|s| s.device == hand.device) {
                hand.before = *state;
            }
        }
        self.last = pointing.touch;
        pointing
    }

    /// Decide who leads.  Returns true when that changed because of a trigger.
    fn choose_leader(&mut self, beams: &[Beam], triggers: &[(u32, bool)]) -> bool {
        let there = |device: u32| beams.iter().any(|b| b.device == device);
        if self.held.is_some() && self.leader.is_some_and(there) {
            return false;
        }
        // On its way from the dashboard to a detached desktop a hand points at
        // nothing.  Its first click there has to count.
        if let Some(beam) = self.lent.and_then(|lent| beams.iter().find(|b| b.device == lent && b.touch.is_some())) {
            self.lead(beam.device);
        }
        // Who types needs no mouse, and doesn't take it from the other hand.
        let taken = beams.iter().find(|b| Some(b.device) != self.leader && b.touch.is_some() && !b.types() && triggers.contains(&(b.device, true)));
        if let Some(beam) = taken {
            // Nobody is surprised by a first click that counts when there
            // was no beam of another hand to be seen.
            let surprising = self.leader.is_some_and(there);
            self.lead(beam.device);
            return surprising;
        }
        let idle = self.hands.iter().find(|h| Some(h.device) == self.leader).is_none_or(|h| h.idle > IDLE);
        // When both do, the right one, which usually comes last.
        let pointing = beams.iter().rev().find(|b| b.touch.is_some());
        if let Some(beam) = pointing.filter(|b| idle && Some(b.device) != self.leader) {
            let before = self.leader.filter(|leader| there(*leader));
            self.lead(beam.device);
            self.lent = before;
        } else if !self.leader.is_some_and(there) {
            // Any hand is better than none.
            match beams.last() {
                Some(beam) => self.lead(beam.device),
                None => self.leader = None,
            }
        }
        false
    }

    fn lead(&mut self, device: u32) {
        (self.leader, self.lent, self.held) = (Some(device), None, None);
        (self.finger, self.momentum, self.rest) = (None, Vec2::ZERO, None);
        for hand in &mut self.hands {
            (hand.primary, hand.secondary) = (false, false);
        }
    }

    fn scroll(finger: &mut Option<Vec2>, momentum: &mut Vec2, state: &HandState, stick: Vec2, seconds: f32) -> Vec2 {
        let seconds = seconds.max(1e-4);
        // The finger only scrolls once it has moved, not where it lands.
        match (state.pad, *finger) {
            (Some(now), Some(before)) => {
                let speed = (now - before) * PAD_SPEED / seconds;
                *momentum = momentum.lerp(speed, (seconds * 25.0).min(1.0));
            }
            (Some(_), None) => *momentum = Vec2::ZERO,
            (None, _) => *momentum *= (-PAD_FRICTION * seconds).exp(),
        }
        *finger = state.pad;
        if momentum.length() < 12.0 {
            *momentum = if finger.is_some() { *momentum } else { Vec2::ZERO };
            return stick * STICK_SPEED * seconds;
        }
        (stick * STICK_SPEED + *momentum) * seconds
    }

    /// What the stick would do for a finger that moves over the trackpad: once
    /// across it is as much as a second with the stick all the way.
    fn swipe(rest: &mut Option<Vec2>, finger: Option<Vec2>, seconds: f32) -> Vec2 {
        let (Some(now), Some(before)) = (finger, *rest) else {
            *rest = finger;
            return Vec2::ZERO;
        };
        // It takes the place where it rests along.
        let off = now - before;
        let step = off * (1.0 - RESTS / off.length().max(RESTS));
        *rest = Some(before + step);
        // Nobody moves a finger quite straight.
        let straight = if step.x.abs() > step.y.abs() { Vec2::new(step.x, 0.0) } else { Vec2::new(0.0, step.y) };
        straight / 2.0 / seconds.max(1e-4)
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;

    const LEFT: u32 = 1;
    const RIGHT: u32 = 2;
    const FRAME: f32 = 1.0 / 90.0;

    /// A wall two metres wide and high, one metre away.
    fn wall(_device: u32, ray: &Ray, only: Option<Part>) -> Option<Touch> {
        if ray.direction.z >= 0.0 {
            return None;
        }
        let distance = (-1.0 - ray.origin.z) / ray.direction.z;
        let point = ray.at(distance);
        let uv = Vec2::new(point.x / 2.0 + 0.5, 0.5 - point.y / 2.0);
        let inside = uv.cmpge(Vec2::ZERO).all() && uv.cmple(Vec2::ONE).all();
        (inside || only.is_some()).then_some(Touch { part: only.unwrap_or(Part::Panel), hit: Hit { uv, distance } })
    }

    /// A hand at the origin that points at a place on the wall.
    fn hand(device: u32, x: f32, y: f32, squeeze: f32) -> HandState {
        let ray = Ray { origin: Vec3::ZERO, direction: Vec3::new(x, y, -1.0).normalize() };
        HandState { device, ray: Some(ray), squeeze, trigger: squeeze > 0.75, ..Default::default() }
    }

    fn settle(pointer: &mut Pointer, states: &[HandState]) -> Pointing {
        (0..120).map(|_| pointer.update(states, FRAME, Steadiness::Normal, &wall)).last().unwrap()
    }

    #[test]
    fn pulling_the_trigger_clicks_where_the_hand_pointed_before() {
        let mut pointer = Pointer::default();
        let before = settle(&mut pointer, &[hand(RIGHT, 0.2, 0.1, 0.0)]);
        let aimed = before.touch.unwrap().hit.uv;
        assert!(aimed.abs_diff_eq(Vec2::new(0.6, 0.45), 1e-3), "{aimed}");
        // The pull tilts the controller by half a degree.
        let mut clicks = Vec::new();
        for step in 1..=10 {
            let pull = step as f32 / 10.0;
            let now = pointer.update(&[hand(RIGHT, 0.2, 0.1 - 0.009 * pull, pull)], FRAME, Steadiness::Normal, &wall);
            assert!(now.touch.unwrap().hit.uv.abs_diff_eq(aimed, 2e-3), "it stays put");
            clicks.extend(now.primary);
        }
        let released = settle(&mut pointer, &[hand(RIGHT, 0.2, 0.1, 0.0)]);
        assert_eq!(clicks, [Change::Pressed]);
        assert!(!released.held);
    }

    #[test]
    fn a_hand_that_moves_on_with_the_trigger_pulled_drags() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 0.0)]);
        let pressed = settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 1.0)]);
        assert!(pressed.held);
        let mut last = pressed.touch.unwrap().hit.uv;
        for step in 1..=30 {
            let now = pointer.update(&[hand(RIGHT, 0.01 * step as f32, 0.0, 1.0)], FRAME, Steadiness::Normal, &wall).touch.unwrap().hit.uv;
            assert!(now.x >= last.x - 1e-5 && now.x - last.x < 0.02, "without a jump: {} then {}", last.x, now.x);
            last = now;
        }
        let dragged = settle(&mut pointer, &[hand(RIGHT, 0.3, 0.0, 1.0)]);
        assert!(dragged.touch.unwrap().hit.uv.abs_diff_eq(Vec2::new(0.65, 0.5), 1e-3));
        // Past the edge of the wall it goes on.
        let beyond = settle(&mut pointer, &[hand(RIGHT, 1.4, 0.0, 1.0)]);
        assert!(beyond.held && beyond.touch.unwrap().hit.uv.x > 1.1);
        let released = pointer.update(&[hand(RIGHT, 1.4, 0.0, 0.0)], FRAME, Steadiness::Normal, &wall);
        assert_eq!((released.primary, released.held), (Some(Change::Released), false));
    }

    #[test]
    fn the_other_hand_takes_the_lead_with_its_trigger_but_does_not_click() {
        let mut pointer = Pointer::default();
        let both = |left: f32, right: f32| [hand(LEFT, -0.2, 0.0, left), hand(RIGHT, 0.2, 0.0, right)];
        settle(&mut pointer, &[hand(RIGHT, 0.2, 0.0, 0.0)]);
        let state = settle(&mut pointer, &both(0.0, 0.0));
        assert_eq!(state.device, Some(RIGHT));
        assert_eq!(state.beams.iter().filter(|b| b.leads).count(), 1);
        let taken = pointer.update(&both(1.0, 0.0), FRAME, Steadiness::Normal, &wall);
        assert_eq!((taken.device, taken.primary, taken.held), (Some(LEFT), None, false));
        let let_go = pointer.update(&both(0.0, 0.0), FRAME, Steadiness::Normal, &wall);
        assert_eq!((let_go.device, let_go.primary), (Some(LEFT), None));
        let clicked = pointer.update(&both(1.0, 0.0), FRAME, Steadiness::Normal, &wall);
        assert_eq!((clicked.device, clicked.primary), (Some(LEFT), Some(Change::Pressed)));
        // Nobody takes it away from a hand that holds something.
        let held = pointer.update(&both(1.0, 1.0), FRAME, Steadiness::Normal, &wall);
        assert_eq!((held.device, held.held), (Some(LEFT), true));
    }

    #[test]
    fn a_hand_that_points_away_hands_over() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.2, 0.0, 0.0)]);
        let states = [hand(LEFT, -0.2, 0.0, 0.0), hand(RIGHT, 5.0, 0.0, 0.0)];
        assert_eq!(pointer.update(&states, FRAME, Steadiness::Normal, &wall).device, Some(RIGHT), "not at once");
        assert_eq!(settle(&mut pointer, &states).device, Some(LEFT));
        // And when both do, somebody still leads.
        let away = [hand(LEFT, -5.0, 0.0, 0.0), hand(RIGHT, 5.0, 0.0, 0.0)];
        let state = settle(&mut pointer, &away);
        assert_eq!((state.device, state.touch), (Some(LEFT), None));
    }

    #[test]
    fn a_hand_that_is_told_to_lead_clicks_with_its_next_pull() {
        let mut pointer = Pointer::default();
        let both = |left: f32| [hand(LEFT, -0.2, 0.0, left), hand(RIGHT, 0.2, 0.0, 0.0)];
        settle(&mut pointer, &both(0.0));
        pointer.lead_with(LEFT);
        assert_eq!(pointer.update(&both(0.0), FRAME, Steadiness::Normal, &wall).device, Some(LEFT));
        assert_eq!(pointer.update(&both(1.0), FRAME, Steadiness::Normal, &wall).primary, Some(Change::Pressed));
        // It holds on to that when it is told again.
        pointer.lead_with(LEFT);
        assert!(pointer.update(&both(1.0), FRAME, Steadiness::Normal, &wall).held);
    }

    #[test]
    fn a_hand_that_only_crossed_a_gap_leads_again_and_its_first_click_counts() {
        let mut pointer = Pointer::default();
        let states = |right: f32, left: f32, squeeze: f32| [hand(LEFT, -0.2, 0.0, left), hand(RIGHT, right, 0.0, squeeze)];
        settle(&mut pointer, &[hand(RIGHT, 0.2, 0.0, 0.0)]);
        assert_eq!(settle(&mut pointer, &states(5.0, 0.0, 0.0)).device, Some(LEFT));
        assert_eq!(settle(&mut pointer, &states(0.5, 0.0, 0.0)).device, Some(RIGHT));
        assert_eq!(pointer.update(&states(0.5, 0.0, 1.0), FRAME, Steadiness::Normal, &wall).primary, Some(Change::Pressed));
        settle(&mut pointer, &states(5.0, 0.0, 0.0));
        // But not when the other hand has been used meanwhile.
        assert_eq!(settle(&mut pointer, &states(5.0, 1.0, 0.0)).device, Some(LEFT));
        assert_eq!(settle(&mut pointer, &states(0.5, 0.0, 0.0)).device, Some(LEFT));
    }

    #[test]
    fn a_trigger_that_was_down_already_does_not_click() {
        let mut pointer = Pointer::default();
        let state = settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 1.0)]);
        assert!(!state.held && state.primary.is_none());
        assert_eq!(pointer.update(&[hand(RIGHT, 0.0, 0.0, 0.0)], FRAME, Steadiness::Normal, &wall).primary, None);
        assert_eq!(pointer.update(&[hand(RIGHT, 0.0, 0.0, 1.0)], FRAME, Steadiness::Normal, &wall).primary, Some(Change::Pressed));
    }

    #[test]
    fn a_controller_that_gets_lost_lets_go() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 0.0)]);
        let pressed = pointer.update(&[hand(RIGHT, 0.0, 0.0, 1.0)], FRAME, Steadiness::Normal, &wall);
        assert!(pressed.held);
        let lost = HandState { ray: None, ..hand(RIGHT, 0.0, 0.0, 1.0) };
        let state = pointer.update(&[lost], FRAME, Steadiness::Normal, &wall);
        assert_eq!((state.primary, state.held, state.touch), (Some(Change::Released), false, pressed.touch));
        assert_eq!(pointer.update(&[lost], FRAME, Steadiness::Normal, &wall), Pointing::default());
    }

    #[test]
    fn a_controller_that_gets_lost_lets_go_also_while_the_other_hand_is_there() {
        // The other hand points at the wall too, or past it, and its trigger
        // may be pulled just then.
        for (x, squeeze) in [(-0.2, 0.0), (-5.0, 0.0), (-0.2, 1.0)] {
            let mut pointer = Pointer::default();
            let both = |squeeze: f32| [hand(LEFT, x, 0.0, 0.0), hand(RIGHT, 0.2, 0.0, squeeze)];
            settle(&mut pointer, &[hand(RIGHT, 0.2, 0.0, 0.0)]);
            settle(&mut pointer, &both(0.0));
            let pressed = pointer.update(&both(1.0), FRAME, Steadiness::Normal, &wall);
            assert_eq!((pressed.device, pressed.primary, pressed.held), (Some(RIGHT), Some(Change::Pressed), true));
            let lost = [hand(LEFT, x, 0.0, squeeze), HandState { ray: None, ..hand(RIGHT, 0.2, 0.0, 1.0) }];
            let state = pointer.update(&lost, FRAME, Steadiness::Normal, &wall);
            assert_eq!((state.primary, state.held, state.touch), (Some(Change::Released), false, pressed.touch), "it lets go where it was");
            // Then the other hand leads, and holds nothing.
            let next = pointer.update(&lost, FRAME, Steadiness::Normal, &wall);
            assert_eq!((next.device, next.primary, next.secondary, next.held), (Some(LEFT), None, None, false));
        }
    }

    #[test]
    fn sticks_and_trackpads_scroll() {
        let mut pointer = Pointer::default();
        let still = hand(RIGHT, 0.0, 0.0, 0.0);
        let stick = HandState { stick: Vec2::new(0.1, 1.0), ..still };
        let scroll = settle(&mut pointer, &[stick]).scroll;
        assert_eq!(scroll.x, 0.0, "a stick is never quite straight");
        assert!((scroll.y - STICK_SPEED * FRAME).abs() < 1e-3);

        let finger = |y: f32| HandState { pad: Some(Vec2::new(0.0, y)), ..still };
        settle(&mut pointer, &[still]);
        assert_eq!(pointer.update(&[finger(0.8)], FRAME, Steadiness::Normal, &wall).scroll, Vec2::ZERO, "touching isn't scrolling");
        let total: f32 = (0..30).map(|i| pointer.update(&[finger(0.8 - i as f32 * 0.04)], FRAME, Steadiness::Normal, &wall).scroll.y).sum();
        assert!(total < -200.0, "{total}");
        let after: f32 = (0..200).map(|_| pointer.update(&[still], FRAME, Steadiness::Normal, &wall).scroll.y).sum();
        assert!(after < -50.0, "it runs on: {after}");
        assert_eq!(pointer.update(&[still], FRAME, Steadiness::Normal, &wall).scroll, Vec2::ZERO, "and stops");
    }

    /// How long the stick would have been all the way while a finger is on
    /// the trackpad for half a second, there at each part of that.
    fn swiped(pointer: &mut Pointer, hand: HandState, finger: impl Fn(f32) -> Option<Vec2>) -> Vec2 {
        let states = (0..=45).map(|step| HandState { pad: finger(step as f32 / 45.0), ..hand });
        states.map(|state| pointer.update(&[state], FRAME, Steadiness::Normal, &wall).stick * FRAME).sum()
    }

    #[test]
    fn a_finger_on_the_trackpad_does_what_a_stick_does_for_what_is_held() {
        let mut pointer = Pointer::default();
        let up = |part: f32| Some(Vec2::new(0.1 * (part * 5.0).sin(), part * 2.0 - 1.0));
        let open = hand(RIGHT, 0.0, 0.0, 0.0);
        settle(&mut pointer, &[open]);
        assert_eq!(swiped(&mut pointer, open, up), Vec2::ZERO, "nothing is held");
        settle(&mut pointer, &[open]);
        // All the way across is about a second, and back again.
        let held = hand(RIGHT, 0.0, 0.0, 1.0);
        let total = swiped(&mut pointer, held, up);
        assert!(total.x.abs() < 0.02 && (0.9..=1.0).contains(&total.y), "{total}");
        let total = swiped(&mut pointer, held, |part| up(1.0 - part));
        assert!(total.x.abs() < 0.02 && (-1.0..=-0.85).contains(&total.y), "{total}");
        swiped(&mut pointer, held, |_| None);
        let total = swiped(&mut pointer, held, |part| Some(Vec2::new(0.5 - part, 0.3)));
        assert!(total.y == 0.0 && (-0.5..=-0.4).contains(&total.x), "{total}");
    }

    #[test]
    fn a_finger_that_only_rests_on_the_trackpad_moves_nothing() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 0.0)]);
        let held = hand(RIGHT, 0.0, 0.0, 1.0);
        for rests in [Vec2::ZERO, Vec2::new(0.7, -0.5), Vec2::new(-0.1, 0.9)] {
            // It lands anywhere, and it trembles.
            let total = swiped(&mut pointer, held, |part| Some(rests + 0.03 * Vec2::new((part * 60.0).sin(), (part * 37.0).cos())));
            assert_eq!(total, Vec2::ZERO, "at {rests}");
            swiped(&mut pointer, held, |_| None);
        }
    }

    #[test]
    fn a_controller_with_a_stick_uses_that_and_not_its_trackpad() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 0.0)]);
        for squeeze in [0.0, 1.0] {
            let still = HandState { has_stick: true, ..hand(RIGHT, 0.0, 0.0, squeeze) };
            assert_eq!(swiped(&mut pointer, still, |part| Some(Vec2::splat(part))), Vec2::ZERO);
            let pushed = swiped(&mut pointer, HandState { stick: Vec2::X, ..still }, |part| Some(Vec2::splat(part)));
            assert!(pushed.abs_diff_eq(Vec2::new(46.0 * FRAME, 0.0), 1e-3), "{pushed}");
        }
    }
}
