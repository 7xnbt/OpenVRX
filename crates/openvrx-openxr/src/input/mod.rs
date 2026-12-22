//! Input: what a program can do, and what the user does.
//!
//! A program describes *actions* ("grab", "move") and suggests for every kind
//! of controller it knows ([`profiles`]) which input is for which action.
//! Once it has attached its actions to a session, nothing of that changes any
//! more, and from then on this happens with every `xrSyncActions` ([`sync`]):
//!
//! 1. which controllers are there, and in which hand ([`controllers`]),
//! 2. which of the profiles the program knows comes closest to each of them,
//! 3. which part of the real controller does each job ([`sources`]),
//! 4. what they all say, and what that means for the actions.
//!
//! The first three make a [`plan`], which stays until a controller comes or
//! goes.
//!
//! Getting the state of an action only looks up the result ([`states`]).

pub mod actions;
pub mod bindings;
pub mod controllers;
pub mod haptics;
pub mod names;
pub mod paths;
pub mod plan;
pub mod profiles;
pub mod sources;
pub mod states;
pub mod sync;
pub mod trackers;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::Placement;

use crate::error::{Failure, Outcome};
use crate::lock;
use crate::session::Session;
use crate::sys::*;
use controllers::Hands;
use paths::Paths;
use plan::Present;
use sources::Want;
use sync::Attached;

/// A set of actions that are used together.
pub struct ActionSet {
    /// The instance it belongs to.
    pub instance: XrInstance,
    /// Its own handle.
    pub handle: XrActionSet,
    /// Its name.
    pub name: String,
    /// Its name for people.
    pub label: String,
    /// Which set gets an input that several want.
    pub priority: u32,
    /// It belongs to a session, so nothing can be added any more.
    attached: AtomicBool,
}

impl ActionSet {
    /// Refuse changes to a set that belongs to a session.
    fn check_open(&self) -> Outcome<()> {
        if self.attached.load(Ordering::Acquire) {
            let text = format!("the action set '{}' is attached to a session and can't change any more", self.name);
            return Err(Failure::new(XrResult::ERROR_ACTIONSETS_ALREADY_ATTACHED, text));
        }
        Ok(())
    }
}

/// Something the user can do, or feel.
pub struct Action {
    /// The instance it belongs to.
    pub instance: XrInstance,
    /// Its own handle.
    pub handle: XrAction,
    /// The set it belongs to.
    pub set: Arc<ActionSet>,
    /// Its name.
    pub name: String,
    /// Its name for people.
    pub label: String,
    /// What it is.
    pub kind: XrActionType,
    /// Hands (or others) the program wants to tell apart.
    pub hands: Vec<XrPath>,
}

impl Action {
    /// Refuse a hand that the action doesn't tell apart.  `XR_NULL_PATH`
    /// means any.
    pub fn check_hand(&self, hand: XrPath, paths: &Paths) -> Outcome<()> {
        if hand == XR_NULL_PATH || self.hands.contains(&hand) {
            return Ok(());
        }
        let text = paths.text(hand)?;
        let text = format!("the action '{}' was created without the subaction path {text}", self.name);
        Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, text))
    }

    /// Refuse an action of another type.
    pub fn check_kind(&self, kind: XrActionType) -> Outcome<()> {
        if self.kind == kind {
            return Ok(());
        }
        let text = format!("the action '{}' is of type {}, not {kind}", self.name, self.kind);
        Err(Failure::new(XrResult::ERROR_ACTION_TYPE_MISMATCH, text))
    }

    /// What it needs from an input.
    pub fn want(&self) -> Want {
        match self.kind {
            XR_ACTION_TYPE_FLOAT_INPUT => Want::Number,
            XR_ACTION_TYPE_VECTOR2F_INPUT => Want::Vector,
            XR_ACTION_TYPE_POSE_INPUT => Want::Pose,
            XR_ACTION_TYPE_VIBRATION_OUTPUT => Want::Vibration,
            _ => Want::Boolean,
        }
    }
}

/// "Do this action with that input."
#[derive(Clone)]
pub struct Suggestion {
    /// The action.
    pub action: Arc<Action>,
    /// The input.
    pub path: XrPath,
    /// The same as text.
    pub text: Arc<str>,
    /// Whose input it is: `/user/hand/left`.
    pub user: XrPath,
}

/// A program's suggestions by the name of the interaction profile.
pub type Suggested = HashMap<&'static str, Arc<Vec<Suggestion>>>;

/// What a program has suggested so far.
#[derive(Default)]
pub struct Suggestions(Mutex<Suggested>);

impl Suggestions {
    /// Replace the suggestions for a profile.
    fn set(&self, profile: &'static str, suggestions: Vec<Suggestion>) {
        lock(&self.0).insert(profile, Arc::new(suggestions));
    }

    /// Everything that was suggested.
    fn all(&self) -> Suggested {
        lock(&self.0).clone()
    }
}

/// The controllers and the actions of a session.
#[derive(Default)]
pub struct SessionInput {
    attached: Mutex<Option<Attached>>,
    /// Which controller is in which hand.  Locked after `attached`.
    hands: Mutex<Hands>,
}

/// No action sets belong to the session yet.
fn none_attached() -> Failure {
    Failure::new(XrResult::ERROR_ACTIONSET_NOT_ATTACHED, "the session has no action sets yet (xrAttachSessionActionSets)")
}

/// `set` isn't among those that belong to the session.
fn not_attached(set: &ActionSet) -> Failure {
    Failure::new(XrResult::ERROR_ACTIONSET_NOT_ATTACHED, format!("the action set '{}' isn't attached to the session", set.name))
}

impl SessionInput {
    fn lock(&self) -> MutexGuard<'_, Option<Attached>> {
        lock(&self.attached)
    }

    /// Use the attached actions.  Fails when there are none.
    fn with<T>(&self, use_it: impl FnOnce(&Attached) -> T) -> Outcome<T> {
        self.lock().as_ref().map(use_it).ok_or_else(none_attached)
    }

    /// Use them for `action`.  Fails when it isn't one of them.
    fn with_action<T>(&self, action: &Action, use_it: impl FnOnce(&Attached) -> T) -> Outcome<T> {
        let attached = self.lock();
        let attached = attached.as_ref().ok_or_else(none_attached)?;
        if !attached.has(&action.set) {
            return Err(not_attached(&action.set));
        }
        Ok(use_it(attached))
    }

    /// The device that does a pose action at the moment, and where the pose
    /// is on it.
    pub fn pose(&self, action: &Action, hand: XrPath) -> Option<(u32, Placement)> {
        self.lock().as_ref()?.state(action, hand).pose
    }

    /// The controller in a hand.
    pub fn in_hand(&self, present: &Present, left: bool) -> Option<(u32, Arc<DeviceDetail>)> {
        let mut hands = lock(&self.hands);
        present.share_out(&mut hands);
        let device = hands.devices[usize::from(!left)]?;
        present.detail(device).map(|detail| (device, detail.clone()))
    }
}

/// An action the program passed, with the session it is for.
pub fn action_of(session: &Session, action: XrAction) -> Outcome<Arc<Action>> {
    let action = action.get()?;
    if action.instance != session.instance.handle {
        return Err(Failure::invalid(format!("the action '{}' belongs to another instance", action.name)));
    }
    Ok(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An action for tests, in a set of its own.
    pub fn action(kind: XrActionType, hands: Vec<XrPath>) -> Arc<Action> {
        let set = ActionSet {
            instance: XrInstance(1),
            handle: XrActionSet(1),
            name: "set".into(),
            label: "Set".into(),
            priority: 0,
            attached: AtomicBool::new(false),
        };
        let (name, label) = ("act".into(), "Act".into());
        Arc::new(Action { instance: XrInstance(1), handle: XrAction(1), set: Arc::new(set), name, label, kind, hands })
    }

    #[test]
    fn an_action_knows_only_the_hands_it_was_created_with() {
        let paths = Paths::default();
        let (left, right) = (paths.number(paths::LEFT).unwrap(), paths.number(paths::RIGHT).unwrap());
        let action = action(XR_ACTION_TYPE_FLOAT_INPUT, vec![left]);
        assert!(action.check_hand(XR_NULL_PATH, &paths).is_ok() && action.check_hand(left, &paths).is_ok());
        assert_eq!(action.check_hand(right, &paths).unwrap_err().code, XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(action.check_hand(99, &paths).unwrap_err().code, XrResult::ERROR_PATH_INVALID);
        assert_eq!(action.check_kind(XR_ACTION_TYPE_POSE_INPUT).unwrap_err().code, XrResult::ERROR_ACTION_TYPE_MISMATCH);
        assert_eq!(action.want(), Want::Number);
    }
}
