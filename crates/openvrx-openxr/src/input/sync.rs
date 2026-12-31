//! `xrSyncActions`: what the user does at the moment.

use std::collections::HashMap;
use std::sync::Arc;

use openvrx_client::Inputs;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::Placement;

use super::controllers::Hands;
use super::paths::Paths;
use super::plan::{Binding, Holder, Plan, Present, Program};
use super::profiles::Profile;
use super::sources::{Reading, Source, Want};
use super::{none_attached, not_attached, Action, ActionSet, Suggested, Suggestion};
use crate::border::{find, guard, input, list};
use crate::error::{Failure, Outcome};
use crate::events::Event;
use crate::extensions::Extension;
use crate::lock;
use crate::sys::*;

/// What an action says.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct State {
    /// There is something that can do the action, and the program asked for
    /// it.
    pub active: bool,
    /// The number, or both; 0 and 1 for no and yes.
    pub value: [f32; 2],
    /// It was another one at the previous sync.
    pub changed: bool,
    /// Since when it is what it is.
    pub changed_ns: u64,
    /// For a pose: the device, and where on it.
    pub pose: Option<(u32, Placement)>,
}

impl State {
    /// Take in what one of the action's inputs says.
    fn add(&mut self, want: Want, reading: Reading, pose: Option<(u32, Placement)>) {
        let size = |[x, y]: [f32; 2]| if want == Want::Vector { x.hypot(y) } else { x.abs() };
        // The one that is moved most counts.  For yes and no that means: one
        // yes is enough.
        if !self.active || size(reading.value) > size(self.value) {
            (self.value, self.changed_ns) = (reading.value, reading.changed_ns);
        }
        // The first pose counts as long as it's there.
        self.pose = self.pose.or(pose);
        self.active = true;
    }

    /// Compare with the previous sync, which was at `then`.
    fn follow(&mut self, before: &State, then: u64, now: u64) {
        self.changed = self.value != before.value;
        self.changed_ns = if self.changed {
            // Another input may have taken over, one that moved long ago.
            if self.changed_ns > then && self.changed_ns <= now {
                self.changed_ns
            } else {
                now
            }
        } else if before.active {
            before.changed_ns
        } else if self.changed_ns == 0 {
            now
        } else {
            self.changed_ns.min(now)
        };
    }
}

/// An action set the program wants to use now.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Active {
    set: XrActionSet,
    /// Only for this hand, or `XR_NULL_PATH`.
    user: XrPath,
    priority: u32,
}

/// The actions of a session.
pub struct Attached {
    sets: Vec<Arc<ActionSet>>,
    actions: Vec<Arc<Action>>,
    suggested: Suggested,
    plan: Plan,
    /// By action and hand; `XR_NULL_PATH` is any.  What isn't here is not
    /// active.
    states: HashMap<(XrAction, XrPath), State>,
    /// When they were read.
    synced_ns: u64,
}

impl Attached {
    /// Attach `sets`, in which there are `actions`.
    pub fn new(sets: Vec<Arc<ActionSet>>, actions: Vec<Arc<Action>>, suggested: Suggested) -> Self {
        let here = |suggestion: &&Suggestion| actions.iter().any(|action| action.handle == suggestion.action.handle);
        let suggested = suggested.into_iter().filter_map(|(profile, suggestions)| {
            let suggestions: Vec<_> = suggestions.iter().filter(here).cloned().collect();
            (!suggestions.is_empty()).then(|| (profile, Arc::new(suggestions)))
        });
        let suggested = suggested.collect();
        Self { sets, actions, suggested, plan: Plan::default(), states: HashMap::new(), synced_ns: 0 }
    }

    /// Whether the set is one of them.
    pub fn has(&self, set: &ActionSet) -> bool {
        self.sets.iter().any(|other| other.handle == set.handle)
    }

    /// What an action says for one hand, or for any.
    pub fn state(&self, action: &Action, hand: XrPath) -> State {
        self.states.get(&(action.handle, hand)).copied().unwrap_or_default()
    }

    /// The profile in use for a hand or a tracker.
    pub fn profile(&self, user: XrPath) -> Option<&'static Profile> {
        self.plan.profile(user)
    }

    /// The bindings of an action, for one hand or for any.
    pub fn bindings<'a>(&'a self, action: &'a Action, hand: XrPath) -> impl Iterator<Item = &'a Binding> {
        let is_it = move |b: &&Binding| b.action.handle == action.handle && (hand == XR_NULL_PATH || b.user == hand);
        self.plan.bindings.iter().filter(is_it)
    }

    /// The binding of a path, with its device.
    pub fn binding(&self, path: XrPath) -> Option<(&Binding, &Holder)> {
        let binding = self.plan.bindings.iter().find(|binding| binding.path == path)?;
        Some((binding, self.holder(binding)))
    }

    /// The device of a binding.
    pub fn holder(&self, binding: &Binding) -> &Holder {
        &self.plan.holders[binding.holder]
    }

    /// The device in a hand.
    pub fn holder_of(&self, user: XrPath) -> Option<&Holder> {
        self.plan.holders.iter().find(|holder| holder.user == user)
    }

    /// Check which sets the program wants to use.
    fn active(&self, sets: &[XrActiveActionSet], overrides: &[XrActiveActionSetPriorityEXT], paths: &Paths) -> Outcome<Vec<Active>> {
        let check = |wanted: &XrActiveActionSet| {
            let set = wanted.action_set.get()?;
            if !self.has(&set) {
                return Err(not_attached(&set));
            }
            let user = wanted.subaction_path;
            let mut actions = self.actions.iter().filter(|action| action.set.handle == set.handle);
            if user != XR_NULL_PATH && !actions.any(|action| action.hands.contains(&user)) {
                let text = format!("no action of the set '{}' has the subaction path {}", set.name, paths.text(user)?);
                return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, text));
            }
            let other = overrides.iter().find(|other| other.action_set == set.handle);
            let priority = other.map_or(set.priority, |other| other.priority_override);
            Ok(Active { set: set.handle, user, priority })
        };
        sets.iter().map(check).collect()
    }

    /// Notice controllers that came or went.  Returns whether the program
    /// sees other profiles than before.
    fn follow(&mut self, hands: &mut Hands, present: &Present, program: Program) -> bool {
        self.plan.follow(hands, present, &self.suggested, program)
    }

    /// Read everything.  `inputs` has what the program is to know of a
    /// device.
    fn update<'b>(&mut self, active: &[Active], inputs: impl Fn(u32) -> Option<Inputs<'b>>, now: u64) {
        let priority = |binding: &Binding| {
            let its = |a: &&Active| a.set == binding.action.set.handle && (a.user == XR_NULL_PATH || a.user == binding.user);
            active.iter().filter(its).map(|a| a.priority).max()
        };
        // Poses and motors can serve everybody.  Of the sets that want any
        // other input only the most important ones get it.
        let is_shared = |binding: &Binding| matches!(binding.source, Source::Pose(_) | Source::Motor(_));
        let mut highest = vec![None; self.plan.inputs];
        for binding in self.plan.bindings.iter().filter(|binding| !is_shared(binding)) {
            highest[binding.input] = highest[binding.input].max(priority(binding));
        }
        let mut states: HashMap<(XrAction, XrPath), State> = HashMap::with_capacity(self.states.len());
        let Plan { holders, bindings, .. } = &mut self.plan;
        // Once for each device, so that all that is read of it now agrees.
        let inputs: Vec<Option<Inputs>> = holders.iter().map(|holder| inputs(holder.device)).collect();
        for binding in bindings {
            let priority = priority(binding);
            let holder = &holders[binding.holder];
            let is_wanted = priority.is_some() && (is_shared(binding) || priority == highest[binding.input]);
            let Some(inputs) = inputs[binding.holder].as_ref().filter(|_| is_wanted) else {
                binding.memory = Default::default();
                continue;
            };
            let reading = binding.source.read(inputs, &mut binding.memory);
            let pose = match binding.source {
                Source::Pose(pose) => Some((holder.device, holder.pose(pose, inputs.block()))),
                _ => None,
            };
            let hand = Some(binding.user).filter(|user| binding.action.hands.contains(user));
            for hand in hand.into_iter().chain([XR_NULL_PATH]) {
                states.entry((binding.action.handle, hand)).or_default().add(binding.action.want(), reading, pose);
            }
        }
        for (key, state) in &mut states {
            state.follow(&self.states.get(key).copied().unwrap_or_default(), self.synced_ns, now);
        }
        (self.states, self.synced_ns) = (states, now);
    }
}

/// `xrSyncActions`
pub unsafe extern "system" fn sync(session: XrSession, info: *const XrActionsSyncInfo) -> XrResult {
    guard("xrSyncActions", || {
        let session = session.get()?;
        let instance = &session.instance;
        // SAFETY: the program passes pointers as the specification says.
        let (sets, overrides) = unsafe {
            let info = input(info, "syncInfo")?;
            let sets = list(info.active_action_sets, info.count_active_action_sets, "activeActionSets")?;
            let enabled = instance.enabled.has(Extension::ActionSetPriority);
            let overrides = match find::<XrActiveActionSetPrioritiesEXT>(info.next).filter(|_| enabled) {
                Some(more) => list(more.action_set_priorities, more.action_set_priority_count, "actionSetPriorities")?,
                None => &[],
            };
            (sets, overrides)
        };
        for other in overrides {
            other.action_set.get()?;
        }
        let code = session.code()?;
        session.follow();
        let focused = session.life().is_focused();
        let present = Present::now(session.link(), instance.enabled);
        let changed = {
            let mut attached = session.input.lock();
            let attached = attached.as_mut().ok_or_else(none_attached)?;
            let mut active = attached.active(sets, overrides, &instance.paths)?;
            if !focused {
                active.clear();
            }
            let program = Program { paths: &instance.paths, version_1_1: instance.is_1_1(), enabled: instance.enabled };
            let changed = attached.follow(&mut lock(&session.input.hands), &present, program);
            let kind = session.client.kind();
            let inputs = |device: u32| session.link().block().devices.get(device as usize).map(|block| Inputs::new(block, kind));
            attached.update(&active, inputs, shared_now_ns());
            changed
        };
        if changed {
            instance.events.push(Event::InteractionProfileChanged { session: session.handle });
        }
        Ok(if code == XrResult::SUCCESS && !focused { XrResult::SESSION_NOT_FOCUSED } else { code })
    })
}
