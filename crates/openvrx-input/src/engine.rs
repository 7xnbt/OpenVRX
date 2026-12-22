//! From what controllers report to what actions are like.

use std::cmp::Ordering;
use std::collections::HashMap;

use openvrx_core::components::{ComponentInfo, ComponentKind};

use crate::binding::{Binding, Mode, Parameters};
use crate::manifest::{ActionKind, ActionManifest};
use crate::modes::{Evaluator, Output};
use crate::parts::{resolve, Part, Reading};

/// A place an action's value comes from, such as
/// `/user/hand/left/input/trigger`.  It stays the same for as long as the
/// engine exists, whatever happens to the controller.
pub type OriginId = usize;

/// A device, and what its parts do.
#[derive(Debug, Clone, Copy)]
pub struct Controller<'a> {
    /// Number of the device.
    pub device: u32,
    /// Where it is: `/user/hand/left`, `/user/foot/right`, `/user/head` …
    pub place: &'a str,
    /// What kind it is, such as `knuckles`.
    pub controller_type: &'a str,
    /// What it has, in the order of the [`Reading`]s in [`Values`].
    pub components: &'a [ComponentInfo],
    /// The binding to use.  It may be one for another kind of controller.
    pub binding: &'a Binding,
}

/// What a device reports.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Values {
    /// Number of the device.
    pub device: u32,
    /// One for each of its components.
    pub readings: Vec<Reading>,
}

/// A set of actions that the program uses now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveSet {
    /// Its place in the manifest.
    pub set: usize,
    /// Only for the device at this place.
    pub restrict: Option<String>,
    /// For all other devices then.
    pub secondary: Option<usize>,
    /// A set with a higher number takes an input away from the others.
    pub priority: i32,
}

/// An action that is a yes or a no.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Digital {
    /// Something that is there could do it.
    pub active: bool,
    /// What did it last.
    pub origin: Option<OriginId>,
    /// Yes or no.
    pub state: bool,
    /// It was the other way round before the last update.
    pub changed: bool,
    /// When it changed.
    pub changed_ns: u64,
}

/// An action that has numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Analog {
    /// Something that is there could do it.
    pub active: bool,
    /// Where the numbers come from.
    pub origin: Option<OriginId>,
    /// The numbers; those an action of this kind doesn't have are 0.
    pub value: [f32; 3],
    /// How much they changed with the last update.
    pub delta: [f32; 3],
    /// When they changed.
    pub changed_ns: u64,
}

/// Where a pose comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoseSource {
    /// The device.
    pub device: u32,
    /// The origin.
    pub origin: OriginId,
    /// Which of the device's poses, such as `/pose/tip`.
    pub path: String,
}

/// Where the bones of a hand come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkeletonSource {
    /// The device.
    pub device: u32,
    /// The origin.
    pub origin: OriginId,
    /// Place in the device's components.
    pub component: usize,
}

/// Something that vibrates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotorSource {
    /// The device.
    pub device: u32,
    /// Place in the device's components.
    pub component: usize,
}

/// What there is to know about an origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginInfo {
    /// The device that is there.
    pub device: u32,
    /// Where it is, such as `/user/hand/left`.
    pub place: String,
    /// What kind it is.
    pub controller_type: String,
    /// The part of it, such as `/input/trigger`; empty for all of it.
    pub part: String,
}

/// How an action is bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingInfo {
    /// Where the device is, such as `/user/hand/left`.
    pub place: String,
    /// The part of it, such as `/input/trigger`.
    pub part: String,
    /// How it is used, such as `trigger`.
    pub mode: &'static str,
    /// What has to be done, such as `pull`.
    pub slot: String,
    /// What the part is: `button`, `trigger`, `joystick`, `trackpad` …
    pub source_type: &'static str,
}

/// A source of a binding, on a device that has it.
#[derive(Debug)]
struct Bound {
    set: usize,
    origin: OriginId,
    part: Part,
    /// The name of the device's part, and the same as a small number.
    name: String,
    input: usize,
    evaluator: Evaluator,
    /// What can be done with it, and the action for it.
    actions: Vec<(String, usize)>,
}

/// A pose, a motor or a hand.
#[derive(Debug)]
struct BoundLink {
    origin: OriginId,
    action: usize,
    component: Option<usize>,
    /// Without the place.
    path: String,
}

/// One part of a chord.  It can be on another device than the others.
#[derive(Debug)]
struct ChordPart {
    place: String,
    part: String,
    /// What has to be done with it.
    what: String,
    evaluator: Evaluator,
}

/// Several parts at once, maybe in both hands.
#[derive(Debug)]
struct BoundChord {
    origin: OriginId,
    action: usize,
    foreign: bool,
    parts: Vec<ChordPart>,
}

#[derive(Debug)]
struct Device {
    device: u32,
    place: usize,
    controller_type: String,
    components: Vec<ComponentInfo>,
    sources: Vec<Bound>,
    chords: Vec<BoundChord>,
    poses: Vec<BoundLink>,
    motors: Vec<BoundLink>,
    skeletons: Vec<BoundLink>,
    /// How many different parts the sources have.
    inputs: usize,
    /// Priority of every set, if it is active here; nothing while the device
    /// isn't connected.
    active: Vec<Option<i32>>,
}

impl Device {
    fn priority(&self, set: usize) -> Option<i32> {
        self.active.get(set).copied().flatten()
    }
}

/// What an action is like, at one place or anywhere.
#[derive(Debug, Clone, Copy, Default)]
struct State {
    active: bool,
    origin: Option<OriginId>,
    value: Output,
    before: Output,
    changed_ns: u64,
}

/// Something an action could get its value from.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    action: usize,
    place: usize,
    origin: OriginId,
    value: Output,
    changed_ns: u64,
}

/// The actions of a program and what they are like at the moment.
///
/// Say which devices there are with [`set_controller`](Self::set_controller),
/// then call [`update`](Self::update) whenever the program wants new values.
/// Until then every question gets the same answer.
#[derive(Debug, Default)]
pub struct InputEngine {
    manifest: ActionManifest,
    devices: Vec<Device>,
    places: Vec<String>,
    origins: Vec<String>,
    /// By action and place; without a place for all of them together.
    states: HashMap<(usize, Option<usize>), State>,
    updated_ns: u64,
}

/// The place of `text` in a list, adding it if it isn't there.
fn number_of(list: &mut Vec<String>, text: &str) -> usize {
    list.iter().position(|known| known == text).unwrap_or_else(|| {
        list.push(text.to_owned());
        list.len() - 1
    })
}

/// What comes after the place.  `None` when the path is somewhere else.
fn part_at<'a>(path: &'a str, place: &str) -> Option<&'a str> {
    path.strip_prefix(place).filter(|part| part.is_empty() || part.starts_with('/'))
}

impl InputEngine {
    /// With the actions of a program and no devices.
    pub fn new(manifest: ActionManifest) -> Self {
        Self { manifest, ..Self::default() }
    }

    /// The actions.
    pub fn manifest(&self) -> &ActionManifest {
        &self.manifest
    }

    /// A device appeared, moved to another place or gets another binding.
    pub fn set_controller(&mut self, controller: &Controller<'_>) {
        self.remove_controller(controller.device);
        let place = number_of(&mut self.places, controller.place);
        let made_for = &controller.binding.controller_type;
        let foreign = !made_for.is_empty() && made_for != controller.controller_type;
        let mut device = Device {
            device: controller.device,
            place,
            controller_type: controller.controller_type.to_owned(),
            components: controller.components.to_vec(),
            sources: Vec::new(),
            chords: Vec::new(),
            poses: Vec::new(),
            motors: Vec::new(),
            skeletons: Vec::new(),
            inputs: 0,
            active: Vec::new(),
        };
        let all = controller.binding.sets.iter().flat_map(|set| &set.sources);
        let named: Vec<&str> = all.filter_map(|source| part_at(&source.path, controller.place)).collect();
        let mut inputs: Vec<String> = Vec::new();
        for set in &controller.binding.sets {
            let Some(index) = self.manifest.set(&set.name) else {
                tracing::debug!(set = set.name, "the binding has a set that the program doesn't have");
                continue;
            };
            for source in &set.sources {
                let Some(wanted) = part_at(&source.path, controller.place) else { continue };
                let fits = |kind: ActionKind| kind == ActionKind::Boolean || kind.is_analog();
                let action = |(input, action): &(String, String)| Some((input.clone(), self.action_of(action, fits)?));
                let actions: Vec<(String, usize)> = source.inputs.iter().filter_map(action).collect();
                if actions.is_empty() || source.mode == Mode::None {
                    continue;
                }
                let Some((name, part)) = resolve(controller.components, wanted, foreign, &named) else {
                    tracing::debug!(path = source.path, controller.controller_type, "the controller has nothing for this part of the binding");
                    continue;
                };
                let evaluator = Evaluator::new(source.mode, &source.parameters, &name);
                let input = number_of(&mut inputs, &name);
                let origin = number_of(&mut self.origins, &format!("{}{name}", controller.place));
                device.sources.push(Bound { set: index, origin, part, name: name.into_owned(), input, evaluator, actions });
            }
            let exact = |path: &str| controller.components.iter().position(|component| component.path == path);
            let any = |kind: ComponentKind| controller.components.iter().position(|component| component.kind == kind);
            let links = [
                (&set.poses, ActionKind::Pose, None, &mut device.poses),
                (&set.haptics, ActionKind::Vibration, any(ComponentKind::Haptic), &mut device.motors),
                (&set.skeletons, ActionKind::Skeleton, any(ComponentKind::Skeleton), &mut device.skeletons),
            ];
            for (wanted, kind, otherwise, bound) in links {
                for link in wanted {
                    let Some(path) = part_at(&link.path, controller.place) else { continue };
                    let Some(action) = self.action_of(&link.output, |k| k == kind) else { continue };
                    let origin = number_of(&mut self.origins, &link.path);
                    bound.push(BoundLink { origin, action, component: exact(path).or(otherwise), path: path.to_owned() });
                }
            }
            for chord in &set.chords {
                // It belongs to the device of its first part.
                let first = chord.inputs.first().map(|(path, _)| path).filter(|path| part_at(path, controller.place).is_some());
                let (Some(first), Some(action)) = (first, self.action_of(&chord.output, |kind| kind == ActionKind::Boolean)) else { continue };
                let split = |(path, what): &(String, String)| {
                    let (place, part) = path.split_at(path.find("/input/")?);
                    let evaluator = Evaluator::new(Mode::Button, &Parameters::default(), part);
                    Some(ChordPart { place: place.to_owned(), part: part.to_owned(), what: what.clone(), evaluator })
                };
                let Some(parts) = chord.inputs.iter().map(split).collect() else { continue };
                let origin = number_of(&mut self.origins, first);
                device.chords.push(BoundChord { origin, action, foreign, parts });
            }
        }
        device.inputs = inputs.len();
        self.devices.push(device);
        // The left hand before the right one, however they were switched on.
        self.devices.sort_by(|a, b| self.places[a.place].cmp(&self.places[b.place]).then(a.device.cmp(&b.device)));
    }

    /// A device is gone, or has no binding any more.
    pub fn remove_controller(&mut self, device: u32) {
        self.devices.retain(|known| known.device != device);
    }

    /// The action `name`, if the program has it and it is of the right kind.
    fn action_of(&self, name: &str, fits: impl Fn(ActionKind) -> bool) -> Option<usize> {
        let action = self.manifest.action(name).filter(|action| fits(self.manifest.actions[*action].kind));
        if action.is_none() {
            tracing::debug!(action = name, "the binding has an action that the program doesn't have");
        }
        action
    }

    /// Look at all devices.  Those that aren't in `values` count as not
    /// connected.  With `listening` false nothing is pressed for the program,
    /// because something else is in front; poses go on.
    pub fn update(&mut self, sets: &[ActiveSet], values: &[Values], now_ns: u64, listening: bool) {
        let readings = |device: u32| values.iter().find(|values| values.device == device).map(|values| values.readings.as_slice());
        let mut candidates = Vec::new();
        for device in &mut self.devices {
            device.active.clear();
            let Some(readings) = readings(device.device) else { continue };
            device.active = priorities(sets, &self.places[device.place], self.manifest.sets.len());
            let priority = |set: usize| device.active.get(set).copied().flatten();
            let mut highest: Vec<Option<i32>> = vec![None; device.inputs];
            for source in &device.sources {
                highest[source.input] = highest[source.input].max(priority(source.set));
            }
            for source in &mut device.sources {
                let priority = priority(source.set);
                let counts = listening && priority.is_some() && priority == highest[source.input];
                let sample = source.part.sample(readings);
                source.evaluator.update(&sample, now_ns, counts);
                for (input, action) in source.actions.iter().filter(|_| counts) {
                    if let Some(value) = source.evaluator.output(input, &sample) {
                        let (place, origin) = (device.place, source.origin);
                        candidates.push(Candidate { action: *action, place, origin, value, changed_ns: sample.changed_ns });
                    }
                }
            }
        }
        self.update_chords(values, now_ns, listening, &mut candidates);
        self.settle(&candidates, now_ns);
        self.updated_ns = now_ns;
    }

    fn update_chords(&mut self, values: &[Values], now_ns: u64, listening: bool, candidates: &mut Vec<Candidate>) {
        for index in 0..self.devices.len() {
            let mut chords = std::mem::take(&mut self.devices[index].chords);
            for chord in &mut chords {
                let (mut all, mut changed_ns) = (true, 0);
                for part in &mut chord.parts {
                    let device = self.devices.iter().find(|device| self.places[device.place] == part.place);
                    let sample = device.and_then(|device| {
                        let readings = &values.iter().find(|values| values.device == device.device)?.readings;
                        Some(resolve(&device.components, &part.part, chord.foreign, &[])?.1.sample(readings))
                    });
                    let sample = sample.unwrap_or_default();
                    part.evaluator.update(&sample, now_ns, listening);
                    all &= part.evaluator.output(&part.what, &sample).is_some_and(|value| value[0] > 0.5);
                    changed_ns = changed_ns.max(sample.changed_ns);
                }
                let device = &self.devices[index];
                if listening && device.priority(self.manifest.actions[chord.action].set).is_some() {
                    let value = [f32::from(u8::from(all)), 0.0, 0.0];
                    candidates.push(Candidate { action: chord.action, place: device.place, origin: chord.origin, value, changed_ns });
                }
            }
            self.devices[index].chords = chords;
        }
    }

    /// Decide for each action which candidate counts.
    fn settle(&mut self, candidates: &[Candidate], now_ns: u64) {
        let mut next: HashMap<(usize, Option<usize>), Candidate> = HashMap::new();
        for candidate in candidates {
            let mut candidate = *candidate;
            let numbers = match self.manifest.actions[candidate.action].kind {
                ActionKind::Boolean => {
                    candidate.value[0] = f32::from(u8::from(candidate.value[0] > 0.5));
                    1
                }
                ActionKind::Vector1 => 1,
                ActionKind::Vector2 => 2,
                _ => 3,
            };
            candidate.value[numbers..].fill(0.0);
            for key in [(candidate.action, None), (candidate.action, Some(candidate.place))] {
                let last = self.states.get(&key).and_then(|state| state.origin);
                let better = next.get(&key).is_none_or(|best| {
                    let size = |c: &Candidate| c.value.iter().map(|v| v * v).sum::<f32>();
                    match size(&candidate).partial_cmp(&size(best)) {
                        Some(Ordering::Greater) => true,
                        // Stay with what it was when there is nothing to choose.
                        Some(Ordering::Equal) => Some(candidate.origin) == last && Some(best.origin) != last,
                        _ => false,
                    }
                });
                if better {
                    next.insert(key, candidate);
                }
            }
        }
        for (key, state) in self.states.iter_mut().filter(|(key, _)| !next.contains_key(*key)) {
            let changed_ns = if state.value == [0.0; 3] { state.changed_ns } else { now_ns };
            tracing::trace!(action = key.0, "nothing does this any more");
            *state = State { before: state.value, changed_ns, ..State::default() };
        }
        for (key, candidate) in next {
            let state = self.states.entry(key).or_default();
            state.before = state.value;
            state.value = candidate.value;
            state.active = true;
            state.origin = Some(candidate.origin);
            if state.value != state.before {
                // The driver's time, unless it can't be when this happened.
                let plausible = candidate.changed_ns > self.updated_ns && candidate.changed_ns <= now_ns;
                state.changed_ns = if plausible { candidate.changed_ns } else { now_ns };
            }
        }
    }

    /// The place a program restricts a question to.  `Err` when nothing has
    /// ever been there.
    fn restriction(&self, restrict: Option<&str>) -> Result<Option<usize>, ()> {
        let Some(path) = restrict else { return Ok(None) };
        self.places.iter().position(|place| part_at(path, place).is_some()).map(Some).ok_or(())
    }

    fn state(&self, action: usize, restrict: Option<&str>) -> State {
        let Ok(place) = self.restriction(restrict) else { return State::default() };
        self.states.get(&(action, place)).copied().unwrap_or_default()
    }

    /// An action that is a yes or a no, as of the last update.  With
    /// `restrict`, as if there were only the device at that place.
    pub fn digital(&self, action: usize, restrict: Option<&str>) -> Digital {
        let state = self.state(action, restrict);
        let pressed = state.value[0] > 0.5;
        let changed = pressed != (state.before[0] > 0.5);
        Digital { active: state.active, origin: state.origin, state: pressed, changed, changed_ns: state.changed_ns }
    }

    /// An action that has numbers, as of the last update.
    pub fn analog(&self, action: usize, restrict: Option<&str>) -> Analog {
        let State { active, origin, value, before, changed_ns } = self.state(action, restrict);
        Analog { active, origin, value, delta: std::array::from_fn(|i| value[i] - before[i]), changed_ns }
    }

    /// Devices at the place, or all, for which the action's set is active.
    fn devices_for(&self, action: usize, restrict: Option<&str>) -> Vec<&Device> {
        let (Ok(place), Some(action)) = (self.restriction(restrict), self.manifest.actions.get(action)) else { return Vec::new() };
        let here = |device: &&Device| place.is_none_or(|place| device.place == place);
        self.devices.iter().filter(here).filter(|device| device.priority(action.set).is_some()).collect()
    }

    /// Where the pose of an action comes from.  Hands with fingers have the
    /// pose of the controller.
    pub fn pose(&self, action: usize, restrict: Option<&str>) -> Option<PoseSource> {
        self.devices_for(action, restrict).into_iter().find_map(|device| {
            let pose = device.poses.iter().find(|link| link.action == action).map(|link| (link, link.path.as_str()));
            let hand = || device.skeletons.iter().find(|link| link.action == action).map(|link| (link, "/pose/raw"));
            let (link, path) = pose.or_else(hand)?;
            Some(PoseSource { device: device.device, origin: link.origin, path: path.to_owned() })
        })
    }

    /// Where the bones of an action come from.
    pub fn skeletal(&self, action: usize) -> Option<SkeletonSource> {
        self.devices_for(action, None).into_iter().find_map(|device| {
            let link = device.skeletons.iter().find(|link| link.action == action)?;
            Some(SkeletonSource { device: device.device, origin: link.origin, component: link.component? })
        })
    }

    /// What an action lets vibrate.
    pub fn haptic(&self, action: usize, restrict: Option<&str>) -> Vec<MotorSource> {
        let Ok(place) = self.restriction(restrict) else { return Vec::new() };
        let mut motors: Vec<MotorSource> = Vec::new();
        for device in self.devices.iter().filter(|device| place.is_none_or(|place| device.place == place)) {
            for component in device.motors.iter().filter(|link| link.action == action).filter_map(|link| link.component) {
                let motor = MotorSource { device: device.device, component };
                if !motors.contains(&motor) {
                    motors.push(motor);
                }
            }
        }
        motors
    }

    /// Everything an action is bound to on the devices that are there.
    pub fn origins(&self, action: usize) -> Vec<OriginId> {
        let mut origins = Vec::new();
        for device in &self.devices {
            let sources = device.sources.iter().filter(|source| source.actions.iter().any(|(_, a)| *a == action)).map(|source| source.origin);
            let links = device.poses.iter().chain(&device.motors).chain(&device.skeletons);
            let links = links.filter(|link| link.action == action).map(|link| link.origin);
            let chords = device.chords.iter().filter(|chord| chord.action == action).map(|chord| chord.origin);
            for origin in sources.chain(links).chain(chords) {
                if !origins.contains(&origin) {
                    origins.push(origin);
                }
            }
        }
        origins
    }

    /// The path of an origin.
    pub fn origin_path(&self, origin: OriginId) -> &str {
        self.origins.get(origin).map_or("", String::as_str)
    }

    /// The device that a path is about: an origin's or a place.
    pub fn origin_info(&self, path: &str) -> Option<OriginInfo> {
        self.devices.iter().find_map(|device| {
            let place = &self.places[device.place];
            let part = part_at(path, place)?.to_owned();
            Some(OriginInfo { device: device.device, place: place.clone(), controller_type: device.controller_type.clone(), part })
        })
    }

    /// How an action is bound.
    pub fn binding_info(&self, action: usize) -> Vec<BindingInfo> {
        let mut infos = Vec::new();
        for device in &self.devices {
            let mut add = |part: &str, mode: &'static str, slot: &str, source_type: &'static str| {
                let place = self.places[device.place].clone();
                infos.push(BindingInfo { place, part: part.to_owned(), mode, slot: slot.to_owned(), source_type });
            };
            for source in &device.sources {
                for (slot, _) in source.actions.iter().filter(|(_, a)| *a == action) {
                    add(&source.name, source.evaluator.mode().name(), slot, kind_of(&source.name, &source.part));
                }
            }
            for (links, name) in [(&device.poses, "pose"), (&device.motors, "haptic"), (&device.skeletons, "skeleton")] {
                for link in links.iter().filter(|link| link.action == action) {
                    add(&link.path, name, name, name);
                }
            }
        }
        infos
    }
}

/// What a part is, as SteamVR's descriptions of controllers call it.
fn kind_of(name: &str, part: &Part) -> &'static str {
    match part {
        Part { position: Some(_), .. } if name.ends_with("pad") => "trackpad",
        Part { position: Some(_), .. } => "joystick",
        Part { value: None, force: None, .. } => "button",
        _ => "trigger",
    }
}

/// The priority of each set at a place.
fn priorities(sets: &[ActiveSet], place: &str, count: usize) -> Vec<Option<i32>> {
    let mut priorities = vec![None; count];
    for active in sets {
        let here = active.restrict.as_deref().is_none_or(|path| part_at(path, place).is_some());
        let set = if here { Some(active.set) } else { active.secondary };
        if let Some(slot) = set.and_then(|set| priorities.get_mut(set)) {
            *slot = (*slot).max(Some(active.priority));
        }
    }
    priorities
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
