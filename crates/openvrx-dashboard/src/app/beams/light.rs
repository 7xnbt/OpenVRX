//! The light of one hand as time goes by.
//!
//! It comes and goes softly, and it glides from one way to shine to another:
//! brighter on something than on nothing, brighter for the hand that is the
//! mouse, and as far as it is to what the hand points at.  Only its end on
//! something never glides.  That is where the hand points at every moment, as
//! a late end would be in the wrong place.

use crate::pointer::Part;
use crate::stage::laser::{reach_to, smooth};

/// Seconds it takes to come, to go, and to shine in another way.
const FADE: f32 = 0.15;
/// Seconds it takes to answer to a button.
const PRESS: f32 = 0.06;
/// How strong the beam of the mouse is while no button is held.
const REST: f32 = 0.85;
/// How much of that the beam of the other hand has, and one that points at
/// nothing.
const ASIDE: f32 = 0.35;
const FREE: f32 = 0.6;

/// Goes from 0 to 1 and back, each within a certain time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Ramp(f32);

impl Ramp {
    /// At its upper end or at its lower one.
    fn at(up: bool) -> Self {
        Self(if up { 1.0 } else { 0.0 })
    }

    /// Go this part of the whole way.
    fn go(&mut self, up: bool, part: f32) {
        self.0 = (self.0 + if up { part } else { -part }).clamp(0.0, 1.0);
    }

    fn between(self, low: f32, high: f32) -> f32 {
        low + (high - low) * smooth(self.0)
    }
}

/// What a hand does in a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Now {
    /// Its beam and its cursor are to be seen.
    pub shown: bool,
    pub cursor: bool,
    /// It is the mouse.
    pub leads: bool,
    /// It holds a button down.
    pub pressed: bool,
    /// What it points at, and how many metres away that is.
    pub meets: Option<(Part, f32)>,
    /// How many metres its light goes where there is nothing.
    pub free: f32,
}

/// The light of a hand.
#[derive(Debug, Clone, Default)]
pub struct Light {
    shown: Ramp,
    cursor: Ramp,
    leads: Ramp,
    pressed: Ramp,
    meets: Ramp,
    /// What it points at, how much of the way it has gone since that changed,
    /// and the reach and the end it had then.
    part: Option<Part>,
    turn: Ramp,
    before: [f32; 2],
    reach: f32,
    end: f32,
}

impl Light {
    /// Go on for this many seconds.  With `still` everything is there at
    /// once: the user wants no motion.
    pub fn go(&mut self, now: &Now, seconds: f32, still: bool) {
        let way = |time: f32| if still { 1.0 } else { seconds / time };
        let part = now.meets.map(|(part, _)| part);
        if self.shown == Ramp::default() {
            // What was dark comes as what it is now.
            (self.leads, self.pressed, self.meets) = (Ramp::at(now.leads), Ramp::at(now.pressed), Ramp::at(part.is_some()));
            (self.part, self.turn) = (part, Ramp::at(true));
        } else if part != self.part {
            (self.part, self.turn, self.before) = (part, Ramp::default(), [self.reach, self.end]);
        }
        self.shown.go(now.shown, way(FADE));
        self.cursor.go(now.cursor, way(FADE));
        self.leads.go(now.leads, way(FADE));
        self.pressed.go(now.pressed, way(PRESS));
        self.meets.go(part.is_some(), way(FADE));
        self.turn.go(true, way(FADE));
        let turn = self.turn;
        // By factors, as from 1 m to 2 m is as far for the eye as from 2 m to 4 m.
        let glide = |from: f32, to: f32| if turn == Ramp::at(true) { to } else { turn.between(from.max(0.01).ln(), to.max(0.01).ln()).exp() };
        self.reach = glide(self.before[0], now.meets.map_or(now.free, |(_, distance)| reach_to(distance)));
        self.end = now.meets.map_or_else(|| glide(self.before[1], now.free), |(_, distance)| distance);
    }

    /// The hand is gone: go out as it is, for this many seconds.
    pub fn go_out(&mut self, seconds: f32, still: bool) {
        let way = if still { 1.0 } else { seconds / FADE };
        self.shown.go(false, way);
        self.cursor.go(false, way);
    }

    /// Nothing of it can be seen.
    pub fn is_out(&self) -> bool {
        self.shown == Ramp::default() && self.cursor == Ramp::default()
    }

    /// How strong the beam is, up to 1.
    pub fn beam(&self) -> f32 {
        let mouse = self.pressed.between(REST, 1.0);
        self.shown.between(0.0, 1.0) * self.leads.between(REST * ASIDE, mouse) * self.meets.between(FREE, 1.0)
    }

    /// How strong the cursor is, up to 1.
    pub fn cursor(&self) -> f32 {
        self.cursor.between(0.0, 1.0) * self.pressed.between(0.9, 1.0)
    }

    /// How large the cursor is: a bit smaller with a button held.
    pub fn cursor_size(&self) -> f32 {
        self.pressed.between(1.0, 0.86)
    }

    /// Metres after which the light has gone out.
    pub fn reach(&self) -> f32 {
        self.reach
    }

    /// Metres after which it is cut off.
    pub fn end(&self) -> f32 {
        self.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 90.0;
    const AWAY: Now = Now { shown: true, cursor: false, leads: true, pressed: false, meets: None, free: 2.5 };

    fn on(distance: f32) -> Now {
        Now { cursor: true, meets: Some((Part::Panel, distance)), ..AWAY }
    }

    fn after(light: &Light, now: &Now, seconds: f32) -> Light {
        let mut light = light.clone();
        for _ in 0..(seconds / FRAME).round() as u32 {
            light.go(now, FRAME, false);
        }
        light
    }

    #[test]
    fn it_fades_in_the_same_time_at_every_refresh_rate() {
        let gone = Now { shown: false, cursor: false, ..on(1.5) };
        for (from, to) in [(Light::default(), on(1.5)), (after(&Light::default(), &on(1.5), 1.0), gone)] {
            // A third of the way: 5 frames at 90 Hz, 8 at 144 Hz.
            let part = |frames: u32, hertz: f32| {
                let mut light = from.clone();
                (0..frames).for_each(|_| light.go(&to, 1.0 / hertz, false));
                [light.beam(), light.cursor()]
            };
            for (a, b) in part(5, 90.0).into_iter().zip(part(8, 144.0)) {
                assert!((a - b).abs() < 1e-4 && a > 0.05 && a < 0.85, "{a} {b}");
            }
            let took = |hertz: f32| {
                let (mut light, mut frames) = (from.clone(), 0);
                let done = after(&from, &to, 1.0).beam();
                while light.beam() != done {
                    light.go(&to, 1.0 / hertz, false);
                    frames += 1;
                }
                frames as f32 / hertz
            };
            for hertz in [72.0, 90.0, 120.0, 144.0] {
                assert!((FADE..FADE + 1.01 / hertz).contains(&(took(hertz) + 1e-4)), "{} s at {hertz} Hz", took(hertz));
            }
        }
    }

    #[test]
    fn its_end_is_always_where_the_hand_points_while_the_rest_glides() {
        let mut light = after(&Light::default(), &AWAY, 1.0);
        assert_eq!((light.reach(), light.end()), (2.5, 2.5));
        let (mut beam, mut reach) = (light.beam(), light.reach());
        // The hand sweeps over a panel, and on to another one farther away.
        for step in 0..60 {
            let part = if step < 30 { Part::Panel } else { Part::Desktop };
            let distance = if step < 30 { 1.2 + step as f32 * 0.01 } else { 3.0 - step as f32 * 0.01 };
            light.go(&Now { meets: Some((part, distance)), ..on(distance) }, FRAME, false);
            assert_eq!(light.end(), distance, "never late");
            assert!((light.beam() - beam).abs() < 0.06 && (light.reach() / reach).ln().abs() < 0.12, "step {step}: {light:?}");
            (beam, reach) = (light.beam(), light.reach());
        }
        assert_eq!(light.reach(), reach_to(light.end()), "and then it follows at once");
        assert!((light.beam() - REST).abs() < 1e-5);
    }

    #[test]
    fn off_the_edge_it_stretches_out_and_gets_dimmer_without_a_jump() {
        let mut light = after(&Light::default(), &on(1.0), 1.0);
        let (mut end, mut beam) = (light.end(), light.beam());
        for _ in 0..20 {
            light.go(&AWAY, FRAME, false);
            assert!(light.end() >= end && light.end() < end * 1.15 && light.beam() <= beam && light.beam() > beam - 0.06, "{light:?}");
            (end, beam) = (light.end(), light.beam());
        }
        assert_eq!((light.end(), light.cursor()), (2.5, 0.0));
        assert!((light.beam() - REST * FREE).abs() < 1e-5);
    }

    #[test]
    fn a_button_makes_it_brighter_sooner_than_it_fades() {
        let rest = after(&Light::default(), &on(1.0), 1.0);
        let held = Now { pressed: true, ..on(1.0) };
        let pressed = after(&rest, &held, PRESS + FRAME);
        assert!((pressed.beam(), pressed.cursor()) == (1.0, 1.0) && pressed.cursor_size() < 0.9);
        assert!(after(&rest, &held, PRESS / 2.0).beam() < 1.0, "but not at once");
        let released = after(&pressed, &on(1.0), PRESS + FRAME);
        assert_eq!((released.beam(), released.cursor_size()), (rest.beam(), 1.0));
    }

    #[test]
    fn the_hand_that_is_not_the_mouse_has_less_light_and_no_cursor() {
        let mouse = after(&Light::default(), &on(1.0), 1.0);
        let aside = Now { leads: false, cursor: false, ..on(1.0) };
        let half = after(&mouse, &aside, FADE / 2.0);
        let other = after(&mouse, &aside, 1.0);
        assert!(other.beam() < mouse.beam() * 0.4 && other.cursor() == 0.0);
        assert!(half.beam() < mouse.beam() && half.beam() > other.beam() && half.cursor() > 0.0, "it glides there: {half:?}");
    }

    #[test]
    fn a_hand_that_is_gone_leaves_its_light_as_it_was_until_it_is_out() {
        let mut light = after(&Light::default(), &on(1.0), 1.0);
        let shape = (light.reach(), light.end());
        let mut frames = 0;
        while !light.is_out() {
            light.go_out(FRAME, false);
            assert_eq!((light.reach(), light.end()), shape);
            frames += 1;
        }
        assert!((13..=14).contains(&frames), "{frames} frames");
        // It comes back from where it is, not from the dark.
        light = after(&light, &on(1.0), 1.0);
        light.go_out(FADE / 3.0, false);
        let left = light.beam();
        light.go(&on(1.0), FRAME, false);
        assert!(light.beam() > left && left > 0.3);
    }

    #[test]
    fn without_motion_everything_happens_at_once() {
        let mut light = Light::default();
        light.go(&on(1.0), FRAME, true);
        assert!((light.beam() - REST).abs() < 1e-5 && light.cursor() > 0.89);
        light.go(&Now { pressed: true, ..on(2.0) }, FRAME, true);
        assert_eq!((light.beam(), light.end(), light.reach()), (1.0, 2.0, reach_to(2.0)));
        light.go(&AWAY, FRAME, true);
        assert_eq!((light.cursor(), light.end(), light.reach()), (0.0, 2.5, 2.5));
        light.go_out(FRAME, true);
        assert!(light.is_out());
    }
}
