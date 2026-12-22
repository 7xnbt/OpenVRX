//! Turns controllers into a pointer.
//!
//! One hand leads: its ray is the mouse.  Pulling the trigger of the other
//! hand makes that one lead, without clicking.  Hands tremble, and pulling a
//! trigger tilts the controller, so the ray is smoothed, and it stays put
//! while the trigger is pulled unless the hand clearly moves.

use glam::{Quat, Vec2, Vec3};

use crate::geometry::{Hit, Ray};
use crate::hands::HandState;

/// The trigger is being pulled from here on.
const SQUEEZING: f32 = 0.15;
/// The hand clearly moves when it turns more than this (radians).
const STEADY: f32 = 1.0_f32 * std::f32::consts::PI / 180.0;
/// How fast the pointer catches up with the hand afterwards, in seconds.
const CATCH_UP: f32 = 0.06;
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
    /// What it points at.
    pub touch: Option<Touch>,
    /// This hand is the mouse.
    pub leads: bool,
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
    /// The trigger of some hand was pulled just now, wherever it points.
    pub pulled: bool,
    /// How far to scroll, in points; y up.
    pub scroll: Vec2,
    /// The stick of the leading hand.
    pub stick: Vec2,
    /// Every hand that can be seen pointing.
    pub beams: Vec<Beam>,
}

/// Looks for what a ray points at: at any part, or only at the given one,
/// also beyond its edges.
pub type Find<'a> = &'a dyn Fn(&Ray, Option<Part>) -> Option<Touch>;

/// A filter that smooths a lot when the hand is calm and little when it
/// moves (the "1 euro" filter).
#[derive(Debug, Clone, Copy)]
struct Smooth {
    value: Vec3,
    speed: f32,
    /// Cut-off frequency at rest in hertz, and by how much it rises with
    /// speed.
    calm: f32,
    lively: f32,
}

impl Smooth {
    fn next(&mut self, value: Vec3, seconds: f32) -> Vec3 {
        let part = |cutoff: f32| 1.0 - (-std::f32::consts::TAU * cutoff * seconds).exp();
        let speed = value.distance(self.value) / seconds.max(1e-4);
        self.speed += (speed - self.speed) * part(2.0);
        self.value = self.value.lerp(value, part(self.calm + self.lively * self.speed));
        self.value
    }
}

/// Holds the ray still while the trigger is pulled.
#[derive(Debug, Clone, Copy, Default)]
struct Steady {
    anchor: Option<Vec3>,
    /// From where the hand points to where the pointer is.
    offset: Quat,
    /// The hand has moved on since the trigger was pulled.
    moved: bool,
}

impl Steady {
    fn next(&mut self, direction: Vec3, squeeze: f32, seconds: f32) -> Vec3 {
        let squeezing = squeeze > SQUEEZING;
        match self.anchor {
            Some(anchor) if !squeezing || anchor.angle_between(direction) > STEADY => {
                self.offset = Quat::from_rotation_arc(direction, anchor);
                (self.anchor, self.moved) = (None, squeezing);
            }
            Some(anchor) => return anchor,
            None if !squeezing => self.moved = false,
            None if !self.moved => {
                let anchor = (self.offset * direction).normalize();
                self.anchor = Some(anchor);
                return anchor;
            }
            None => {}
        }
        self.offset = self.offset.slerp(Quat::IDENTITY, 1.0 - (-seconds / CATCH_UP).exp());
        (self.offset * direction).normalize()
    }
}

struct Hand {
    device: u32,
    origin: Smooth,
    direction: Smooth,
    steady: Steady,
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
    /// The part a button went down on.
    held: Option<Part>,
    last: Option<Touch>,
    /// The finger on the trackpad a moment ago, and how fast it scrolls.
    finger: Option<Vec2>,
    momentum: Vec2,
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

    /// Follow the hands for `seconds`.
    pub fn update(&mut self, states: &[HandState], seconds: f32, find: Find<'_>) -> Pointing {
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
                        origin: Smooth { value: ray.origin, speed: 0.0, calm: 3.0, lively: 30.0 },
                        direction: Smooth { value: ray.direction, speed: 0.0, calm: 2.0, lively: 12.0 },
                        steady: Steady::default(),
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
            let direction = hand.direction.next(ray.direction, seconds).normalize_or(ray.direction);
            let ray = Ray { origin: hand.origin.next(ray.origin, seconds), direction: hand.steady.next(direction, state.squeeze, seconds) };
            let touch = find(&ray, None);
            hand.idle = if touch.is_some() { 0.0 } else { hand.idle + seconds };
            pointing.beams.push(Beam { device: state.device, pose: state.pose, ray, touch, leads: false });
            triggers.push((state.device, change(hand.before.trigger, state.trigger) == Some(Change::Pressed)));
        }
        pointing.pulled = triggers.iter().any(|(_, pulled)| *pulled);
        let lead_changed = self.choose_leader(&pointing.beams, &triggers);
        let leader = self.leader;
        let beam = pointing.beams.iter_mut().find(|b| Some(b.device) == leader);
        let hand = self.hands.iter_mut().find(|h| Some(h.device) == leader);
        let state = states.iter().find(|s| Some(s.device) == leader);
        if let (Some(beam), Some(hand), Some(state)) = (beam, hand, state) {
            beam.leads = true;
            pointing.device = Some(beam.device);
            pointing.ray = Some(beam.ray);
            pointing.stick = beyond_dead_zone(state.stick);
            // What is held stays held, even past its edge.
            if let Some(part) = self.held {
                beam.touch = find(&beam.ray, Some(part)).or(self.last.filter(|t| t.part == part));
            }
            pointing.touch = beam.touch;

            let on_something = beam.touch.is_some() && !lead_changed;
            let pressed = |before: bool, now: bool| change(before, now).filter(|c| *c == Change::Pressed && on_something);
            if pressed(hand.before.trigger, state.trigger).is_some() {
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
            pointing.scroll = Self::scroll(&mut self.finger, &mut self.momentum, state, pointing.stick, seconds);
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
        let taken = beams.iter().find(|b| Some(b.device) != self.leader && b.touch.is_some() && triggers.contains(&(b.device, true)));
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
            self.lead(beam.device);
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
        (self.leader, self.held, self.finger, self.momentum) = (Some(device), None, None, Vec2::ZERO);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: u32 = 1;
    const RIGHT: u32 = 2;
    const FRAME: f32 = 1.0 / 90.0;

    /// A wall two metres wide and high, one metre away.
    fn wall(ray: &Ray, only: Option<Part>) -> Option<Touch> {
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
        (0..120).map(|_| pointer.update(states, FRAME, &wall)).last().unwrap()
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
            let now = pointer.update(&[hand(RIGHT, 0.2, 0.1 - 0.009 * pull, pull)], FRAME, &wall);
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
            let now = pointer.update(&[hand(RIGHT, 0.01 * step as f32, 0.0, 1.0)], FRAME, &wall).touch.unwrap().hit.uv;
            assert!(now.x >= last.x - 1e-5 && now.x - last.x < 0.02, "without a jump: {} then {}", last.x, now.x);
            last = now;
        }
        let dragged = settle(&mut pointer, &[hand(RIGHT, 0.3, 0.0, 1.0)]);
        assert!(dragged.touch.unwrap().hit.uv.abs_diff_eq(Vec2::new(0.65, 0.5), 1e-3));
        // Past the edge of the wall it goes on.
        let beyond = settle(&mut pointer, &[hand(RIGHT, 1.4, 0.0, 1.0)]);
        assert!(beyond.held && beyond.touch.unwrap().hit.uv.x > 1.1);
        let released = pointer.update(&[hand(RIGHT, 1.4, 0.0, 0.0)], FRAME, &wall);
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
        let taken = pointer.update(&both(1.0, 0.0), FRAME, &wall);
        assert_eq!((taken.device, taken.primary, taken.held), (Some(LEFT), None, false));
        let let_go = pointer.update(&both(0.0, 0.0), FRAME, &wall);
        assert_eq!((let_go.device, let_go.primary), (Some(LEFT), None));
        let clicked = pointer.update(&both(1.0, 0.0), FRAME, &wall);
        assert_eq!((clicked.device, clicked.primary), (Some(LEFT), Some(Change::Pressed)));
        // Nobody takes it away from a hand that holds something.
        let held = pointer.update(&both(1.0, 1.0), FRAME, &wall);
        assert_eq!((held.device, held.held), (Some(LEFT), true));
    }

    #[test]
    fn a_hand_that_points_away_hands_over() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.2, 0.0, 0.0)]);
        let states = [hand(LEFT, -0.2, 0.0, 0.0), hand(RIGHT, 5.0, 0.0, 0.0)];
        assert_eq!(pointer.update(&states, FRAME, &wall).device, Some(RIGHT), "not at once");
        assert_eq!(settle(&mut pointer, &states).device, Some(LEFT));
        // And when both do, somebody still leads.
        let away = [hand(LEFT, -5.0, 0.0, 0.0), hand(RIGHT, 5.0, 0.0, 0.0)];
        let state = settle(&mut pointer, &away);
        assert_eq!((state.device, state.touch), (Some(LEFT), None));
    }

    #[test]
    fn a_trigger_that_was_down_already_does_not_click() {
        let mut pointer = Pointer::default();
        let state = settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 1.0)]);
        assert!(!state.held && state.primary.is_none());
        assert_eq!(pointer.update(&[hand(RIGHT, 0.0, 0.0, 0.0)], FRAME, &wall).primary, None);
        assert_eq!(pointer.update(&[hand(RIGHT, 0.0, 0.0, 1.0)], FRAME, &wall).primary, Some(Change::Pressed));
    }

    #[test]
    fn a_controller_that_gets_lost_lets_go() {
        let mut pointer = Pointer::default();
        settle(&mut pointer, &[hand(RIGHT, 0.0, 0.0, 0.0)]);
        let pressed = pointer.update(&[hand(RIGHT, 0.0, 0.0, 1.0)], FRAME, &wall);
        assert!(pressed.held);
        let lost = HandState { ray: None, ..hand(RIGHT, 0.0, 0.0, 1.0) };
        let state = pointer.update(&[lost], FRAME, &wall);
        assert_eq!((state.primary, state.held, state.touch), (Some(Change::Released), false, pressed.touch));
        assert_eq!(pointer.update(&[lost], FRAME, &wall), Pointing::default());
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
        assert_eq!(pointer.update(&[finger(0.8)], FRAME, &wall).scroll, Vec2::ZERO, "touching isn't scrolling");
        let total: f32 = (0..30).map(|i| pointer.update(&[finger(0.8 - i as f32 * 0.04)], FRAME, &wall).scroll.y).sum();
        assert!(total < -200.0, "{total}");
        let after: f32 = (0..200).map(|_| pointer.update(&[still], FRAME, &wall).scroll.y).sum();
        assert!(after < -50.0, "it runs on: {after}");
        assert_eq!(pointer.update(&[still], FRAME, &wall).scroll, Vec2::ZERO, "and stops");
    }
}
