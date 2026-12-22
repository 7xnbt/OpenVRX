//! What a part of a controller does in each mode.
//!
//! OpenVR documents the names of modes, inputs and parameters, but hardly
//! what happens when a parameter is missing.  The numbers for that case are
//! this crate's own choice, except where files of real programs give them;
//! they are all in the constants below.

use crate::binding::{Mode, Parameters};
use crate::parts::Sample;

/// A limit to press and a lower one to let go, so that a finger that rests
/// at the limit doesn't press many times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold {
    pub press: f32,
    pub release: f32,
}

impl Threshold {
    /// SteamVR's binding for old programs has these for the Index trigger.
    pub const PULL: Self = Self { press: 0.55, release: 0.5 };
    /// From the same file.
    pub const TOUCH: Self = Self { press: 0.1, release: 0.05 };
    /// From the same file: a stick that is pushed instead of pressed.
    pub const DEFLECT: Self = Self { press: 0.8, release: 0.7 };
    /// A fist around a grip that measures how far the fingers are closed.
    const CLOSED: Self = Self { press: 0.8, release: 0.6 };
    /// A squeeze of a grip that measures force.
    const SQUEEZE: Self = Self { press: 0.15, release: 0.08 };

    fn from(parameters: &Parameters, press: &str, release: &str, otherwise: Self) -> Self {
        match (parameters.number(press), parameters.number(release)) {
            (None, None) => otherwise,
            (None, Some(release)) => Self { press: otherwise.press.max(release), release },
            (Some(press), release) => {
                // The same distance as usual when only one is given.
                let gap = otherwise.press - otherwise.release;
                Self { press, release: release.unwrap_or(press - gap).min(press).max(0.0) }
            }
        }
    }

    pub fn is_pressed(self, value: f32, before: bool) -> bool {
        // A limit of 0 for letting go means all the way back.
        if before { value > self.release || (value >= self.release && self.release > 0.0) } else { value >= self.press }
    }
}

/// Longest time between two presses that count as one double press.
const DOUBLE_NS: u64 = 300_000_000;
/// How long a long press takes when the binding doesn't say.
const LONG_SECONDS: f32 = 0.5;
/// Share of a stick's way that counts as the middle of a directional pad.
const DPAD_MIDDLE: f32 = 0.25;
/// Lines per second when a stick that scrolls is pushed all the way.
const SCROLL_SPEED: f32 = 10.0;
/// How far a finger moves for one line, in halves of the pad.
const SCROLL_NOTCH: f32 = 0.28;
/// A stick that scrolls line by line does so this often.
const SCROLL_REPEAT_NS: u64 = 250_000_000;
/// A finger closer to the middle than this doesn't scroll a stick.
const SCROLL_MIDDLE: f32 = 0.3;

/// Numbers that a part gives for an action.
pub type Output = [f32; 3];

const fn yes(is: bool) -> Output {
    [if is { 1.0 } else { 0.0 }, 0.0, 0.0]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    North,
    East,
    South,
    West,
}

/// What a source was like when it was looked at last.
#[derive(Debug, Clone, Default)]
pub struct Memory {
    click: bool,
    touch: bool,
    grabbed: bool,
    toggled: bool,
    /// The click stays until the stick is back in the middle.
    stuck: bool,
    /// When the press began, or the last one.
    pressed_ns: u64,
    released_ns: u64,
    /// The press now, or the last one, is the second of two.
    second: bool,
    /// The last press has ended and may still become a double one.
    waiting: bool,
    /// A press that turned out to be the only one, for this one update.
    single: bool,
    direction: Option<Direction>,
    /// Where the finger was.
    finger: Option<[f32; 2]>,
    /// How far it moved without a line being scrolled.
    travelled: [f32; 2],
    scroll: Output,
    scrolled_ns: u64,
    updated_ns: u64,
}

/// A source, ready to be used.
#[derive(Debug, Clone)]
pub struct Evaluator {
    mode: Mode,
    parameters: Parameters,
    /// It has a finger on it rather than being a stick.
    is_pad: bool,
    pub memory: Memory,
}

impl Evaluator {
    pub fn new(mode: Mode, parameters: &Parameters, part: &str) -> Self {
        Self { mode, parameters: parameters.clone(), is_pad: part.ends_with("pad"), memory: Memory::default() }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Look at the part.  `active` is false while nothing it does counts.
    pub fn update(&mut self, sample: &Sample, now_ns: u64, active: bool) {
        let click = self.is_clicked(sample);
        let touch = self.is_touched(sample, click);
        let began = click && !self.memory.click;
        let memory = &mut self.memory;
        memory.single = false;
        if began {
            memory.second = memory.waiting && now_ns.saturating_sub(memory.released_ns) <= DOUBLE_NS && !memory.second;
            memory.waiting = false;
            memory.pressed_ns = now_ns;
            memory.toggled ^= active;
        } else if !click && memory.click {
            memory.released_ns = now_ns;
            memory.waiting = !memory.second;
        } else if !click && memory.waiting && now_ns.saturating_sub(memory.released_ns) > DOUBLE_NS {
            memory.waiting = false;
            memory.single = true;
        }
        memory.click = click;
        memory.touch = touch;
        match self.mode {
            Mode::Grab => self.memory.grabbed = self.is_grabbed(sample),
            Mode::Dpad => self.memory.direction = self.direction(sample),
            Mode::Scroll => self.scroll(sample, now_ns),
            _ => {}
        }
        self.memory.updated_ns = now_ns;
    }

    /// What it gives for one of the mode's inputs.  `None` when the mode has
    /// no such input.
    pub fn output(&self, input: &str, sample: &Sample) -> Option<Output> {
        let memory = &self.memory;
        let position = || self.position(sample);
        Some(match (self.mode, input) {
            (Mode::None, _) => return None,
            (Mode::ToggleButton, "click" | "toggle") => yes(memory.toggled),
            (Mode::Dpad, "center") => yes(self.is_used(sample) && memory.direction.is_none()),
            (Mode::Dpad, "north") => yes(self.points(sample, Direction::North)),
            (Mode::Dpad, "east") => yes(self.points(sample, Direction::East)),
            (Mode::Dpad, "south") => yes(self.points(sample, Direction::South)),
            (Mode::Dpad, "west") => yes(self.points(sample, Direction::West)),
            (Mode::Dpad, _) => return None,
            (Mode::Scroll, "scroll") => memory.scroll,
            (Mode::Grab, "grab") => yes(memory.grabbed),
            (Mode::ScalarConstant, "value") => {
                let number = |key: &str, otherwise: f32| self.parameters.number(key).unwrap_or(otherwise);
                if memory.click { [number("on/x", 1.0), number("on/y", 0.0), 0.0] } else { [number("off/x", 0.0), number("off/y", 0.0), 0.0] }
            }
            (_, "click" | "held") => yes(memory.click || memory.stuck),
            (_, "touch") => yes(memory.touch),
            (_, "single") => yes(memory.single),
            (_, "double") => yes(memory.click && memory.second),
            (_, "long") => yes(self.is_long()),
            (_, "pull" | "value") => [pulled(sample)?, 0.0, 0.0],
            (_, "force") => [sample.force.or_else(|| pulled(sample))?, 0.0, 0.0],
            (_, "position") => {
                let [x, y] = position()?;
                [x, y, 0.0]
            }
            (_, "position_x" | "x") => [position()?[0], 0.0, 0.0],
            (_, "position_y" | "y") => [position()?[1], 0.0, 0.0],
            _ => return None,
        })
    }

    fn is_long(&self) -> bool {
        let seconds = self.memory.updated_ns.saturating_sub(self.memory.pressed_ns) as f32 / 1e9;
        let expired = self.parameters.number("long_press_expiry").is_some_and(|expiry| seconds > expiry);
        self.memory.click && seconds >= self.parameters.number("long_press_delay").unwrap_or(LONG_SECONDS) && !expired
    }

    fn is_clicked(&mut self, sample: &Sample) -> bool {
        let before = self.memory.click;
        let past = |value: f32, usual: Threshold| {
            Threshold::from(&self.parameters, "click_activate_threshold", "click_deactivate_threshold", usual).is_pressed(value, before)
        };
        let is_set = self.parameters.word("click_activate_threshold").is_some();
        let deflection = sample.position.map(|[x, y]| x.hypot(y));
        let number = match self.parameters.word("force_input") {
            Some("position") => deflection.map(|way| (way, Threshold::DEFLECT)),
            Some("force") => sample.force.or(sample.value).map(|force| (force, Threshold::PULL)),
            Some("value") => sample.value.or(sample.force).map(|value| (value, Threshold::PULL)),
            Some("click") => None,
            _ if sample.click.is_some() && !is_set => None,
            _ => sample.value.or(sample.force).map(|value| (value, Threshold::PULL)),
        };
        let click = match number {
            Some((value, usual)) => past(value, usual),
            None => sample.click.unwrap_or_else(|| sample.value.or(sample.force).is_some_and(|value| past(value, Threshold::PULL))),
        };
        if self.parameters.flag("sticky_click") {
            let limit = |key: &str, usual: f32| self.parameters.number(key).unwrap_or(usual);
            let way = deflection.unwrap_or(0.0);
            self.memory.stuck = if click {
                self.memory.stuck || way > limit("sticky_activate_threshold", Threshold::TOUCH.press)
            } else {
                self.memory.stuck && way > limit("sticky_deactivate_threshold", Threshold::TOUCH.release)
            };
        }
        click
    }

    fn is_touched(&self, sample: &Sample, click: bool) -> bool {
        let is_set = self.parameters.word("touch_activate_threshold").is_some();
        if let Some(touch) = sample.touch.filter(|_| !is_set || sample.value.is_none()) {
            return touch;
        }
        let way = sample.value.or(sample.force).or_else(|| sample.position.map(|[x, y]| x.hypot(y)));
        let limit = Threshold::from(&self.parameters, "touch_activate_threshold", "touch_deactivate_threshold", Threshold::TOUCH);
        way.map_or(click, |way| limit.is_pressed(way, self.memory.touch))
    }

    fn is_grabbed(&self, sample: &Sample) -> bool {
        let before = self.memory.grabbed;
        let parameters = &self.parameters;
        // Without a sensor for force the grip is like a trigger.
        let usual = if sample.force.is_some() { Threshold::CLOSED } else { Threshold::PULL };
        let closed = Threshold::from(parameters, "value_hold_threshold", "value_release_threshold", usual);
        let squeeze = Threshold::from(parameters, "force_hold_threshold", "force_release_threshold", Threshold::SQUEEZE);
        let by = |value: Option<f32>, limit: Threshold| value.is_some_and(|value| limit.press <= 1.0 && limit.is_pressed(value, before));
        by(sample.force, squeeze)
            || by(sample.value, closed)
            || (sample.force.is_none() && sample.value.is_none() && sample.click.unwrap_or(false))
    }

    /// Where the stick or the finger is, with everything the binding wants
    /// done to it.
    fn position(&self, sample: &Sample) -> Option<[f32; 2]> {
        let [x, y] = sample.position?;
        let percent = |key: &str, otherwise: f32| (self.parameters.number(key).unwrap_or(otherwise) / 100.0).clamp(0.0, 1.0);
        let (dead, full) = (percent("deadzone_pct", 0.0), percent("maxzone_pct", 100.0));
        let way = x.hypot(y);
        let scale = if way <= dead {
            0.0
        } else if dead == 0.0 && full >= 1.0 {
            1.0
        } else {
            ((way - dead) / (full - dead).max(0.01)).min(1.0) / way
        };
        let invert = self.parameters.word("invert").unwrap_or_default();
        let sign = |axis: char| if invert.contains(axis) || invert == "both" || invert == "true" { -1.0 } else { 1.0 };
        Some([x * scale * sign('x'), y * scale * sign('y')])
    }

    /// Somebody uses the directional pad.
    fn is_used(&self, sample: &Sample) -> bool {
        match self.parameters.word("sub_mode") {
            Some("click") => self.memory.click,
            // A stick says where it is, whether it feels a finger or not.
            _ => self.memory.touch || !self.is_pad && sample.position.is_some_and(|[x, y]| x.hypot(y) > Threshold::TOUCH.press),
        }
    }

    fn middle(&self) -> f32 {
        self.parameters.number("deadzone_pct").map_or(DPAD_MIDDLE, |percent| (percent / 100.0).clamp(0.0, 0.99))
    }

    /// The direction that is closest, when it is far enough from the middle.
    fn direction(&self, sample: &Sample) -> Option<Direction> {
        if !self.is_used(sample) {
            return None;
        }
        let [x, y] = sample.position?;
        // Leaving takes a little more than arriving.
        let limit = if self.memory.direction.is_some() { self.middle() * 0.95 } else { self.middle() };
        if x.hypot(y) <= limit {
            return None;
        }
        if self.parameters.flag("sticky") && self.memory.direction.is_some() {
            return self.memory.direction;
        }
        Some(match (x.abs() > y.abs(), x > 0.0, y > 0.0) {
            (true, true, _) => Direction::East,
            (true, false, _) => Direction::West,
            (false, _, true) => Direction::North,
            (false, _, false) => Direction::South,
        })
    }

    /// Whether a direction counts.  Where two overlap, both do.
    fn points(&self, sample: &Sample, direction: Direction) -> bool {
        let Some(closest) = self.memory.direction else { return false };
        if closest == direction {
            return true;
        }
        let overlap = self.parameters.number("overlap_pct").unwrap_or(0.0).clamp(0.0, 100.0);
        if overlap == 0.0 || self.parameters.flag("sticky") {
            return false;
        }
        let [x, y] = sample.position.unwrap_or_default();
        let (along, across) = match direction {
            Direction::North => (y, x),
            Direction::South => (-y, x),
            Direction::East => (x, y),
            Direction::West => (-x, y),
        };
        across.abs().atan2(along).to_degrees() <= 45.0 * (1.0 + overlap / 100.0)
    }

    /// How many lines are scrolled now.
    fn scroll(&mut self, sample: &Sample, now_ns: u64) {
        let discrete = self.parameters.word("scroll_mode") == Some("discrete");
        let seconds = (now_ns.saturating_sub(self.memory.updated_ns) as f32 / 1e9).min(0.1);
        let number = |key: &str, usual: f32| self.parameters.number(key).unwrap_or(usual);
        let speed = number("smooth_scroll_multiplier", SCROLL_SPEED);
        let notch = number("discrete_scroll_trackpad_accumthreshold_onmove", SCROLL_NOTCH).max(0.01);
        let middle = number("smooth_scroll_joystick_min_input_magnitude", SCROLL_MIDDLE);
        let position = sample.position.unwrap_or_default();
        let memory = &mut self.memory;
        memory.scroll = [0.0; 3];
        if self.is_pad {
            let before = memory.finger.take();
            if !memory.touch {
                memory.travelled = [0.0; 2];
                return;
            }
            memory.finger = Some(position);
            let Some(before) = before else { return };
            for axis in 0..2 {
                let moved = position[axis] - before[axis];
                if discrete {
                    memory.travelled[axis] += moved;
                    let lines = (memory.travelled[axis] / notch).trunc();
                    memory.travelled[axis] -= lines * notch;
                    memory.scroll[axis] = lines;
                } else {
                    // A whole way across the pad is a second of a stick.
                    memory.scroll[axis] = moved * speed / 2.0;
                }
            }
            return;
        }
        let pushed = position.map(|way| if way.abs() >= middle { way } else { 0.0 });
        if pushed == [0.0; 2] {
            memory.scrolled_ns = 0;
        } else if !discrete {
            memory.scroll = [pushed[0] * speed * seconds, pushed[1] * speed * seconds, 0.0];
        } else if memory.scrolled_ns == 0 || now_ns.saturating_sub(memory.scrolled_ns) >= SCROLL_REPEAT_NS {
            memory.scrolled_ns = now_ns.max(1);
            let line = |way: f32| if way == 0.0 { 0.0 } else { way.signum() };
            memory.scroll = [line(pushed[0]), line(pushed[1]), 0.0];
        }
    }
}

/// How far something is pulled, whatever it measures.
fn pulled(sample: &Sample) -> Option<f32> {
    let click = || sample.click.map(|click| f32::from(u8::from(click)));
    sample.value.or(sample.force).or_else(click).or_else(|| sample.position.map(|[x, y]| x.hypot(y).min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn evaluator(mode: Mode, part: &str, parameters: &[(&str, &str)]) -> Evaluator {
        Evaluator::new(mode, &Parameters::from_pairs(parameters), part)
    }

    fn value(value: f32) -> Sample {
        Sample { value: Some(value), ..Sample::default() }
    }

    fn click(click: bool) -> Sample {
        Sample { click: Some(click), ..Sample::default() }
    }

    fn at(x: f32, y: f32) -> Sample {
        Sample { position: Some([x, y]), click: Some(false), touch: Some(x != 0.0 || y != 0.0), ..Sample::default() }
    }

    /// The answers for an input while one sample follows the other.
    fn run(mut it: Evaluator, input: &str, samples: &[(u64, Sample)]) -> Vec<Output> {
        let one = |(ms, sample): &(u64, Sample)| {
            it.update(sample, ms * MS, true);
            it.output(input, sample).expect("the mode has this input")
        };
        samples.iter().map(one).collect()
    }

    fn on(outputs: &[Output]) -> Vec<bool> {
        outputs.iter().map(|output| output[0] > 0.5).collect()
    }

    #[test]
    fn a_trigger_is_pressed_at_one_point_and_released_at_another() {
        let pulls = [0.0, 0.5, 0.56, 0.52, 0.49, 0.52].map(|v| (0, value(v)));
        assert_eq!(on(&run(evaluator(Mode::Button, "/input/trigger", &[]), "click", &pulls)), [false, false, true, true, false, false]);
        let own = evaluator(Mode::Button, "/input/trigger", &[("click_activate_threshold", "0.1"), ("click_deactivate_threshold", "0.05")]);
        assert_eq!(on(&run(own, "click", &[0.05, 0.1, 0.06, 0.04].map(|v| (0, value(v))))), [false, true, true, false]);
        // The controller's own switch counts unless the binding sets a limit.
        let both = |v: f32, click: bool| Sample { value: Some(v), click: Some(click), ..Sample::default() };
        let samples = [(0, both(0.9, false)), (0, both(1.0, true))];
        assert_eq!(on(&run(evaluator(Mode::Trigger, "/input/trigger", &[]), "click", &samples)), [false, true]);
        let limited = evaluator(Mode::Button, "/input/trigger", &[("click_activate_threshold", "0.75")]);
        assert_eq!(on(&run(limited, "click", &samples)), [true, true]);
        assert_eq!(run(evaluator(Mode::Trigger, "/input/trigger", &[]), "pull", &samples)[0][0], 0.9);
        let to_the_end = evaluator(Mode::Button, "/input/grip", &[("click_activate_threshold", "0.05"), ("click_deactivate_threshold", "0")]);
        assert_eq!(on(&run(to_the_end, "click", &[0.06, 0.01, 0.0].map(|v| (0, value(v))))), [true, true, false]);
    }

    #[test]
    fn a_stick_that_is_pushed_can_count_as_pressed() {
        let pushed = evaluator(Mode::Button, "/input/thumbstick", &[("force_input", "position"), ("click_activate_threshold", "0.7")]);
        assert_eq!(on(&run(pushed, "click", &[(0, at(0.5, 0.0)), (0, at(0.0, -0.75)), (0, at(0.1, 0.0))])), [false, true, false]);
    }

    #[test]
    fn presses_are_counted() {
        let double = [(0, true), (50, false), (150, true), (200, false), (900, false)].map(|(ms, is)| (ms, click(is)));
        let button = || evaluator(Mode::Button, "/input/a", &[]);
        assert_eq!(on(&run(button(), "double", &double)), [false, false, true, false, false]);
        assert_eq!(on(&run(button(), "single", &double)), [false; 5]);
        let single = [(0, true), (50, false), (200, false), (360, false), (370, false)].map(|(ms, is)| (ms, click(is)));
        assert_eq!(on(&run(button(), "single", &single)), [false, false, false, true, false]);
        let long = [(0, true), (400, true), (600, true), (700, false)].map(|(ms, is)| (ms, click(is)));
        assert_eq!(on(&run(button(), "long", &long)), [false, false, true, false]);
        let limits = [("long_press_delay", "0.3"), ("long_press_expiry", "0.5")];
        assert_eq!(on(&run(evaluator(Mode::Button, "/input/a", &limits), "long", &long)), [false, true, false, false]);
        assert_eq!(on(&run(evaluator(Mode::ToggleButton, "/input/a", &[]), "click", &double)), [true, true, false, false, false]);
    }

    #[test]
    fn a_stick_has_a_middle_and_an_end() {
        let stick = evaluator(Mode::Joystick, "/input/joystick", &[("deadzone_pct", "20"), ("maxzone_pct", "80"), ("invert", "y")]);
        let outputs = run(stick, "position", &[(0, at(0.1, 0.1)), (0, at(0.5, 0.0)), (0, at(0.0, 0.9))]);
        assert_eq!((outputs[0], outputs[2]), ([0.0, -0.0, 0.0], [0.0, -1.0, 0.0]));
        assert!((outputs[1][0] - 0.5).abs() < 1e-6, "{outputs:?}");
        assert_eq!(run(evaluator(Mode::Joystick, "/input/joystick", &[]), "position", &[(0, at(0.3, -0.4))]), [[0.3, -0.4, 0.0]]);
    }

    #[test]
    fn a_sticky_click_lasts_until_the_stick_is_back() {
        let pressed = |x: f32, is: bool| Sample { click: Some(is), ..at(x, 0.0) };
        let samples = [(0, pressed(0.5, true)), (0, pressed(0.5, false)), (0, pressed(0.01, false)), (0, pressed(0.5, false))];
        let stick = evaluator(Mode::Joystick, "/input/joystick", &[("sticky_click", "true")]);
        assert_eq!(on(&run(stick, "click", &samples)), [true, true, false, false]);
    }

    #[test]
    fn directions_are_told_apart() {
        let stick = || evaluator(Mode::Dpad, "/input/joystick", &[("sub_mode", "touch"), ("deadzone_pct", "85")]);
        let way = [(0, at(0.5, 0.0)), (0, at(0.9, 0.1)), (0, at(0.1, 0.9)), (0, at(0.0, 0.0))];
        assert_eq!(on(&run(stick(), "east", &way)), [false, true, false, false]);
        assert_eq!(on(&run(stick(), "north", &way)), [false, false, true, false]);
        assert_eq!(on(&run(stick(), "center", &way)), [true, false, false, false]);
        let sticky = evaluator(Mode::Dpad, "/input/joystick", &[("sticky", "true")]);
        assert_eq!(on(&run(sticky, "east", &way)), [true, true, true, false], "it keeps the first direction");
        let overlapping = evaluator(Mode::Dpad, "/input/joystick", &[("overlap_pct", "30")]);
        assert_eq!(on(&run(overlapping, "north", &[(0, at(0.6, 0.5)), (0, at(0.9, 0.1))])), [true, false]);
        // A pad has to be pressed in this mode, not only touched.
        let pad = |is: bool| Sample { click: Some(is), ..at(0.0, -0.8) };
        let pressed = evaluator(Mode::Dpad, "/input/trackpad", &[("sub_mode", "click")]);
        assert_eq!(on(&run(pressed, "south", &[(0, pad(false)), (0, pad(true))])), [false, true]);
    }

    #[test]
    fn a_hand_grabs_by_closing_or_by_squeezing() {
        let grip = |value: f32, force: f32| Sample { value: Some(value), force: Some(force), ..Sample::default() };
        let samples = [(0, grip(0.5, 0.0)), (0, grip(1.0, 0.0)), (0, grip(0.65, 0.0)), (0, grip(0.3, 0.0))];
        assert_eq!(on(&run(evaluator(Mode::Grab, "/input/grip", &[]), "grab", &samples)), [false, true, true, false]);
        let firm = evaluator(Mode::Grab, "/input/grip", &[("value_hold_threshold", "1.1"), ("force_hold_threshold", "0.15")]);
        assert_eq!(on(&run(firm, "grab", &[(0, grip(1.0, 0.0)), (0, grip(1.0, 0.2)), (0, grip(1.0, 0.01))])), [false, true, false]);
        assert_eq!(on(&run(evaluator(Mode::Grab, "/input/grip", &[]), "grab", &[(0, click(false)), (0, click(true))])), [false, true]);
    }

    #[test]
    fn numbers_while_pressed() {
        let constant = evaluator(Mode::ScalarConstant, "/input/dpad_up", &[("on/x", "0"), ("on/y", "-1")]);
        assert_eq!(run(constant, "value", &[(0, click(false)), (0, click(true))]), [[0.0; 3], [0.0, -1.0, 0.0]]);
        let plain = evaluator(Mode::ScalarConstant, "/input/grip", &[]);
        assert_eq!(run(plain, "value", &[(0, value(1.0))]), [[1.0, 0.0, 0.0]]);
        let sensor = evaluator(Mode::ForceSensor, "/input/grip", &[]);
        let squeezed = Sample { force: Some(0.25), value: Some(1.0), ..Sample::default() };
        assert_eq!(run(sensor, "force", &[(0, squeezed)]), [[0.25, 0.0, 0.0]]);
    }

    #[test]
    fn fingers_and_sticks_scroll() {
        let lines = |outputs: Vec<Output>| outputs.iter().map(|output| output[1]).collect::<Vec<f32>>();
        let pad = evaluator(Mode::Scroll, "/input/trackpad", &[("scroll_mode", "discrete")]);
        let finger = [(0, at(0.0, -0.5)), (10, at(0.0, -0.4)), (20, at(0.0, -0.2)), (30, at(0.0, 0.4)), (40, at(0.0, 0.0)), (50, at(0.0, 0.9))];
        assert_eq!(lines(run(pad, "scroll", &finger)), [0.0, 0.0, 1.0, 2.0, 0.0, 0.0]);
        let stick = evaluator(Mode::Scroll, "/input/joystick", &[("scroll_mode", "discrete")]);
        let held = [(0, at(0.0, 0.0)), (10, at(0.0, -1.0)), (20, at(0.0, -1.0)), (270, at(0.0, -1.0)), (280, at(0.0, 0.1))];
        assert_eq!(lines(run(stick, "scroll", &held)), [0.0, -1.0, 0.0, -1.0, 0.0]);
        let smooth = evaluator(Mode::Scroll, "/input/joystick", &[("scroll_mode", "smooth"), ("smooth_scroll_multiplier", "10")]);
        let scrolled = lines(run(smooth, "scroll", &[(0, at(0.0, 0.2)), (10, at(0.0, 0.2)), (20, at(0.0, 0.5))]));
        assert_eq!(scrolled[..2], [0.0, 0.0]);
        assert!((scrolled[2] - 0.05).abs() < 1e-6, "{scrolled:?}");
    }
}
