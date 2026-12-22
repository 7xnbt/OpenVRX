//! Making and destroying action sets and actions.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::paths::{is_name, Paths, LEFT, RIGHT};
use super::{trackers, Action, ActionSet};
use crate::border::{fixed_text, guard, input, list, Out};
use crate::error::{Failure, Outcome};
use crate::handles::{ACTIONS, ACTION_SETS};
use crate::lock;
use crate::sys::*;

/// Held from the moment a new set or action is checked until it is there, so
/// that two threads can't take the same name, and no set gets another action
/// while it is attached.
static CREATING: Mutex<()> = Mutex::new(());

/// Whether a path is that of a hand or another user, or of a tracker.
pub fn is_user(path: &str) -> bool {
    [LEFT, RIGHT, "/user/head", "/user/gamepad", "/user/treadmill"].contains(&path) || trackers::is_tracker(path)
}

/// Check the two names of a set or an action against the rules and against
/// its siblings.
fn check_names(what: &str, name: &str, label: &str, siblings: &[(&str, &str)]) -> Outcome<()> {
    let fail = |code, why: String| Err(Failure::new(code, why));
    if name.is_empty() {
        return fail(XrResult::ERROR_NAME_INVALID, format!("{what} has no name"));
    }
    if !is_name(name) {
        let why = format!("'{name}' can't be the name of {what}: only small letters, digits, '-', '_' and '.' are allowed");
        return fail(XrResult::ERROR_PATH_FORMAT_INVALID, why);
    }
    if label.is_empty() {
        return fail(XrResult::ERROR_LOCALIZED_NAME_INVALID, format!("{what} '{name}' has no localized name"));
    }
    if siblings.iter().any(|(other, _)| *other == name) {
        return fail(XrResult::ERROR_NAME_DUPLICATED, format!("there is {what} with the name '{name}' already"));
    }
    if siblings.iter().any(|(_, other)| *other == label) {
        return fail(XrResult::ERROR_LOCALIZED_NAME_DUPLICATED, format!("there is {what} with the localized name '{label}' already"));
    }
    Ok(())
}

/// Check the hands (or others) an action tells apart.
fn check_hands(name: &str, hands: &[XrPath], paths: &Paths) -> Outcome<()> {
    for (i, hand) in hands.iter().enumerate() {
        let text = paths.text(*hand)?;
        if !is_user(&text) {
            let why = format!("the action '{name}' can't have the subaction path {text}: it doesn't name a hand or another user");
            return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, why));
        }
        if hands[..i].contains(hand) {
            let why = format!("the action '{name}' has the subaction path {text} twice");
            return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, why));
        }
    }
    Ok(())
}

/// Have the sets belong to a session: nothing can be added to them any more.
/// Returns the actions in them.
pub fn close(sets: &[Arc<ActionSet>]) -> Vec<Arc<Action>> {
    let _creating = lock(&CREATING);
    for set in sets {
        set.attached.store(true, Ordering::Release);
    }
    let mut actions = ACTIONS.all();
    actions.retain(|action| sets.iter().any(|set| set.handle == action.set.handle));
    actions
}

/// `xrCreateActionSet`
pub unsafe extern "system" fn create_set(instance: XrInstance, info: *const XrActionSetCreateInfo, set: *mut XrActionSet) -> XrResult {
    guard("xrCreateActionSet", || {
        let instance = instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(set, "actionSet")?) };
        let name = fixed_text(&info.action_set_name, "actionSetName")?;
        let label = fixed_text(&info.localized_action_set_name, "localizedActionSetName")?;
        let _creating = lock(&CREATING);
        let all = ACTION_SETS.all();
        let siblings: Vec<_> = all.iter().filter(|set| set.instance == instance.handle).map(|set| (&*set.name, &*set.label)).collect();
        check_names("an action set", name, label, &siblings)?;
        let (handle, _) = ACTION_SETS.insert_with(|handle| ActionSet {
            instance: instance.handle,
            handle: XrActionSet(handle),
            name: name.to_owned(),
            label: label.to_owned(),
            priority: info.priority,
            attached: AtomicBool::new(false),
        })?;
        out.set(XrActionSet(handle));
        Ok(XrResult::SUCCESS)
    })
}

/// `xrDestroyActionSet`
pub unsafe extern "system" fn destroy_set(set: XrActionSet) -> XrResult {
    guard("xrDestroyActionSet", || {
        // A session the set is attached to goes on using it.
        let set = ACTION_SETS.remove(set.0)?;
        drop(ACTIONS.remove_where(|action| action.set.handle == set.handle));
        Ok(XrResult::SUCCESS)
    })
}

/// `xrCreateAction`
pub unsafe extern "system" fn create(set: XrActionSet, info: *const XrActionCreateInfo, action: *mut XrAction) -> XrResult {
    guard("xrCreateAction", || {
        let set = set.get()?;
        let instance = set.instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(action, "action")?) };
        // SAFETY: as above.
        let hands = unsafe { list(info.subaction_paths, info.count_subaction_paths, "subactionPaths") }?;
        let name = fixed_text(&info.action_name, "actionName")?;
        let label = fixed_text(&info.localized_action_name, "localizedActionName")?;
        let kinds = [
            XR_ACTION_TYPE_BOOLEAN_INPUT,
            XR_ACTION_TYPE_FLOAT_INPUT,
            XR_ACTION_TYPE_VECTOR2F_INPUT,
            XR_ACTION_TYPE_POSE_INPUT,
            XR_ACTION_TYPE_VIBRATION_OUTPUT,
        ];
        if !kinds.contains(&info.action_type) {
            return Err(Failure::invalid(format!("the action '{name}' has the unknown type {}", info.action_type)));
        }
        let _creating = lock(&CREATING);
        set.check_open()?;
        let all = ACTIONS.all();
        let siblings: Vec<_> = all.iter().filter(|action| action.set.handle == set.handle).map(|action| (&*action.name, &*action.label)).collect();
        check_names("an action", name, label, &siblings)?;
        check_hands(name, hands, &instance.paths)?;
        let (handle, _) = ACTIONS.insert_with(|handle| Action {
            instance: set.instance,
            handle: XrAction(handle),
            set: set.clone(),
            name: name.to_owned(),
            label: label.to_owned(),
            kind: info.action_type,
            hands: hands.to_vec(),
        })?;
        out.set(XrAction(handle));
        Ok(XrResult::SUCCESS)
    })
}

/// `xrDestroyAction`
pub unsafe extern "system" fn destroy(action: XrAction) -> XrResult {
    guard("xrDestroyAction", || {
        // A session its set is attached to goes on using it.
        ACTIONS.remove(action.0)?;
        Ok(XrResult::SUCCESS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_rules() {
        let others = [("grab", "Grab"), ("walk", "Walk")];
        let check = |name, label| check_names("an action", name, label, &others).map_err(|failure| failure.code);
        assert_eq!(check("jump", "Jump!"), Ok(()));
        assert_eq!(check("", "Jump"), Err(XrResult::ERROR_NAME_INVALID));
        assert_eq!(check("Jump", "Jump"), Err(XrResult::ERROR_PATH_FORMAT_INVALID));
        assert_eq!(check("a/b", "Jump"), Err(XrResult::ERROR_PATH_FORMAT_INVALID));
        assert_eq!(check("jump", ""), Err(XrResult::ERROR_LOCALIZED_NAME_INVALID));
        assert_eq!(check("grab", "Take"), Err(XrResult::ERROR_NAME_DUPLICATED));
        assert_eq!(check("take", "Grab"), Err(XrResult::ERROR_LOCALIZED_NAME_DUPLICATED));
    }

    #[test]
    fn an_action_can_tell_hands_and_trackers_apart_but_not_buttons() {
        let paths = Paths::default();
        let number = |path: &str| paths.number(path).unwrap();
        let check = |hands: &[XrPath]| check_hands("grab", hands, &paths).map_err(|failure| failure.code);
        assert_eq!(check(&[]), Ok(()));
        assert_eq!(check(&[number(LEFT), number(RIGHT), number("/user/vive_tracker_htcx/role/waist")]), Ok(()));
        assert_eq!(check(&[number(LEFT), number(LEFT)]), Err(XrResult::ERROR_PATH_UNSUPPORTED));
        assert_eq!(check(&[number("/user/hand/left/input/a")]), Err(XrResult::ERROR_PATH_UNSUPPORTED));
        assert_eq!(check(&[XR_NULL_PATH]), Err(XrResult::ERROR_PATH_INVALID));
    }
}
