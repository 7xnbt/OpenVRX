//! Which input is for which action: what a program suggests, and what became
//! of it.

use super::profiles::{self, Place, Profile};
use super::sources::Want;
use super::sync::Attached;
use super::{action_of, actions, names, Suggestion};
use crate::border::{enumerate, enumerate_text, guard, input, list, output};
use crate::error::{Failure, Outcome};
use crate::instance::Instance;
use crate::sys::*;

/// Whether an input can be for an action of this type at all.
fn fits(want: Want, place: &Place) -> bool {
    let pose = place.component == Some("pose") || matches!(place.identifier, "grip" | "aim" | "grip_surface" | "palm_ext");
    match want {
        Want::Vibration => place.output,
        Want::Pose => pose && !place.output,
        Want::Vector => place.component.is_none() && matches!(place.identifier, "thumbstick" | "trackpad" | "thumbstick_left" | "thumbstick_right"),
        Want::Boolean | Want::Number => !pose && !place.output,
    }
}

/// Check one suggestion.
fn suggestion(instance: &Instance, profile: &Profile, binding: &XrActionSuggestedBinding) -> Outcome<Suggestion> {
    let action = binding.action.get()?;
    if action.instance != instance.handle {
        return Err(Failure::invalid(format!("the action '{}' belongs to another instance", action.name)));
    }
    action.set.check_open()?;
    let text = instance.paths.text(binding.binding)?;
    let Some(place) = profile.parse(&text, instance.is_1_1(), instance.enabled) else {
        let text = format!("{text} (for the action '{}') is nothing that {} has", action.name, profile.path());
        return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, text));
    };
    if !fits(action.want(), &place) {
        // The specification leaves it to the runtime, and others accept it.
        tracing::warn!(action = action.name, input = &*text, "this input can't do an action of this type and is ignored");
    }
    let user = instance.paths.number(place.user)?;
    Ok(Suggestion { action, path: binding.binding, text: text.clone(), user })
}

/// `xrSuggestInteractionProfileBindings`
pub unsafe extern "system" fn suggest(instance: XrInstance, info: *const XrInteractionProfileSuggestedBinding) -> XrResult {
    guard("xrSuggestInteractionProfileBindings", || {
        let instance = instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, bindings) = unsafe {
            let info = input(info, "suggestedBindings")?;
            (info, list(info.suggested_bindings, info.count_suggested_bindings, "suggestedBindings")?)
        };
        let path = instance.paths.text(info.interaction_profile)?;
        let Some(profile) = profiles::find(&path, instance.is_1_1(), instance.enabled) else {
            let known = path.strip_prefix(profiles::PREFIX).is_some_and(|name| profiles::PROFILES.iter().any(|p| p.name == name));
            let why = if known { "needs OpenXR 1.1 or an extension that isn't enabled" } else { "is unknown" };
            return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, format!("the interaction profile {path} {why}")));
        };
        if bindings.is_empty() {
            return Err(Failure::invalid(format!("no bindings are suggested for {path}")));
        }
        let suggestions = bindings.iter().map(|binding| suggestion(&instance, profile, binding)).collect::<Outcome<Vec<_>>>()?;
        // Some programs try every binding one by one first.
        tracing::debug!(profile = profile.name, bindings = suggestions.len(), "the program suggests bindings");
        instance.suggestions.set(profile.name, suggestions);
        Ok(XrResult::SUCCESS)
    })
}

/// `xrAttachSessionActionSets`
pub unsafe extern "system" fn attach(session: XrSession, info: *const XrSessionActionSetsAttachInfo) -> XrResult {
    guard("xrAttachSessionActionSets", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let handles = unsafe {
            let info = input(info, "attachInfo")?;
            list(info.action_sets, info.count_action_sets, "actionSets")?
        };
        let code = session.code()?;
        if handles.is_empty() {
            return Err(Failure::invalid("no action sets are given"));
        }
        let sets = handles.iter().map(|handle| handle.get()).collect::<Outcome<Vec<_>>>()?;
        if let Some(set) = sets.iter().find(|set| set.instance != session.instance.handle) {
            return Err(Failure::invalid(format!("the action set '{}' belongs to another instance", set.name)));
        }
        let mut attached = session.input.lock();
        if attached.is_some() {
            let text = "the session has action sets already, and they can't change any more";
            return Err(Failure::new(XrResult::ERROR_ACTIONSETS_ALREADY_ATTACHED, text));
        }
        let actions = actions::close(&sets);
        let suggested = session.instance.suggestions.all();
        let mut controllers: Vec<_> = suggested.iter().map(|(profile, all)| format!("{profile} ({})", all.len())).collect();
        controllers.sort_unstable();
        tracing::info!(sets = sets.len(), actions = actions.len(), ?controllers, "the program knows these controllers (and so many bindings)");
        *attached = Some(Attached::new(sets, actions, suggested));
        Ok(code)
    })
}

/// `xrGetCurrentInteractionProfile`
pub unsafe extern "system" fn current_profile(session: XrSession, user: XrPath, state: *mut XrInteractionProfileState) -> XrResult {
    guard("xrGetCurrentInteractionProfile", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let state = unsafe { output(state, "xrGetCurrentInteractionProfile", "interactionProfile") }?;
        let code = session.code()?;
        let paths = &session.instance.paths;
        let text = paths.text(user)?;
        if !actions::is_user(&text) {
            return Err(Failure::new(XrResult::ERROR_PATH_UNSUPPORTED, format!("{text} is not the path of a hand or another user")));
        }
        let profile = session.input.with(|attached| attached.profile(user))?;
        state.interaction_profile = match profile {
            Some(profile) => paths.number(&profile.path())?,
            None => XR_NULL_PATH,
        };
        Ok(code)
    })
}

/// `xrEnumerateBoundSourcesForAction`
pub unsafe extern "system" fn bound_sources(
    session: XrSession,
    info: *const XrBoundSourcesForActionEnumerateInfo,
    capacity: u32,
    count: *mut u32,
    sources: *mut XrPath,
) -> XrResult {
    guard("xrEnumerateBoundSourcesForAction", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let info = unsafe { input(info, "enumerateInfo") }?;
        let code = session.code()?;
        let action = action_of(&session, info.action)?;
        let paths: Vec<XrPath> =
            session.input.with_action(&action, |attached| attached.bindings(&action, XR_NULL_PATH).map(|binding| binding.path).collect())?;
        // SAFETY: as above.
        unsafe { enumerate(&paths, capacity, count, sources) }.map(|_| code)
    })
}

/// `xrGetInputSourceLocalizedName`
pub unsafe extern "system" fn localized_name(
    session: XrSession,
    info: *const XrInputSourceLocalizedNameGetInfo,
    capacity: u32,
    count: *mut u32,
    buffer: *mut std::ffi::c_char,
) -> XrResult {
    guard("xrGetInputSourceLocalizedName", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let info = unsafe { input(info, "getInfo") }?;
        let code = session.code()?;
        let path = session.instance.paths.text(info.source_path)?;
        let which = names::Parts::new(info.which_components)?;
        let name = session.input.with(|attached| names::source(attached, info.source_path, &path, which, &session.instance.paths))??;
        // SAFETY: as above.
        unsafe { enumerate_text(&name, capacity, count, buffer) }.map(|_| code)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::Enabled;

    #[test]
    fn an_input_of_the_wrong_kind_is_noticed() {
        let index = profiles::PROFILES.iter().find(|profile| profile.name == "valve/index_controller").unwrap();
        let fits = |want, path: &str| fits(want, &index.parse(path, false, Enabled::default()).unwrap());
        assert!(fits(Want::Boolean, "/user/hand/left/input/trigger/value"));
        assert!(fits(Want::Vector, "/user/hand/left/input/thumbstick"));
        assert!(fits(Want::Pose, "/user/hand/left/input/aim/pose") && fits(Want::Pose, "/user/hand/left/input/aim"));
        assert!(fits(Want::Vibration, "/user/hand/left/output/haptic"));
        assert!(!fits(Want::Vector, "/user/hand/left/input/thumbstick/x"));
        assert!(!fits(Want::Pose, "/user/hand/left/input/trigger/value"));
        assert!(!fits(Want::Number, "/user/hand/left/input/grip/pose"));
        assert!(!fits(Want::Vibration, "/user/hand/left/input/trigger"));
    }
}
