//! A program's list of actions (`actions.json`).

use std::collections::HashMap;

use serde_json::Value;

use crate::{json, FileError};

/// What an action is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionKind {
    /// Yes or no.
    Boolean,
    /// One number.
    Vector1,
    /// Two numbers.
    Vector2,
    /// Three numbers.
    Vector3,
    /// A hand with fingers.
    Skeleton,
    /// Something the user feels.
    Vibration,
    /// A place and a direction.
    Pose,
    /// Where the user looks.
    EyeTracking,
}

impl ActionKind {
    fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "boolean" => Self::Boolean,
            "vector1" => Self::Vector1,
            "vector2" => Self::Vector2,
            "vector3" => Self::Vector3,
            "skeleton" => Self::Skeleton,
            "vibration" => Self::Vibration,
            "pose" => Self::Pose,
            "eyetracking" => Self::EyeTracking,
            _ => return None,
        })
    }

    /// It has numbers.
    pub fn is_analog(self) -> bool {
        matches!(self, Self::Vector1 | Self::Vector2 | Self::Vector3)
    }
}

/// An action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// `/actions/<set>/in/<name>` or `/actions/<set>/out/<name>`.
    pub name: String,
    /// What it is.
    pub kind: ActionKind,
    /// The set it belongs to, as a place in [`ActionManifest::sets`].
    pub set: usize,
    /// For skeletons, which hand: `/skeleton/hand/left`.
    pub skeleton: Option<String>,
}

/// Actions that are used at the same time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionSet {
    /// `/actions/<set>`.
    pub name: String,
}

/// A binding that comes with the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultBinding {
    /// The kind of controller it is for, such as `knuckles`.
    pub controller_type: String,
    /// Its file, relative to the manifest.
    pub file: String,
}

/// A program's actions.  All names are in lower case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionManifest {
    /// The actions, in the order of the file.
    pub actions: Vec<Action>,
    /// Their sets: those the file lists, then those that only actions name.
    pub sets: Vec<ActionSet>,
    /// The bindings it brings.  For a kind of controller that is there twice,
    /// the first counts.
    pub default_bindings: Vec<DefaultBinding>,
    /// The program asks which hand the user prefers.
    pub has_dominant_hand: bool,
    actions_by_name: HashMap<String, usize>,
    sets_by_name: HashMap<String, usize>,
}

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.trim().to_lowercase())
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// `/actions/<set>` of an action's name.
pub(crate) fn set_of(action: &str) -> Option<&str> {
    let rest = action.strip_prefix("/actions/")?;
    let end = rest.find('/')?;
    (end > 0 && rest.len() > end + 1).then(|| &action[.."/actions/".len() + end])
}

impl ActionManifest {
    /// Read a manifest.  Entries that make no sense are left out and noted in
    /// the log, as SteamVR does it.
    pub fn parse(content: &str) -> Result<Self, FileError> {
        let root = json::parse(content)?;
        if root.get("actions").and_then(Value::as_array).is_none() {
            return Err(FileError::Missing("actions"));
        }
        let mut manifest = Self {
            has_dominant_hand: root.get("supports_dominant_hand_setting").and_then(Value::as_bool).unwrap_or(false),
            ..Self::default()
        };
        for set in list(&root, "action_sets") {
            if let Some(name) = text(set, "name").filter(|name| !name.is_empty()) {
                manifest.add_set(&name);
            }
        }
        for action in list(&root, "actions") {
            let Some(name) = text(action, "name") else { continue };
            let kind = text(action, "type").and_then(|kind| ActionKind::parse(&kind));
            let (Some(kind), Some(set)) = (kind, set_of(&name)) else {
                tracing::warn!(name, "the action manifest has an action that can't be used");
                continue;
            };
            if manifest.actions_by_name.contains_key(&name) {
                tracing::debug!(name, "the action manifest has an action twice");
                continue;
            }
            let set = manifest.add_set(set);
            manifest.actions_by_name.insert(name.clone(), manifest.actions.len());
            manifest.actions.push(Action { name, kind, set, skeleton: text(action, "skeleton") });
        }
        for binding in list(&root, "default_bindings") {
            let file = binding.get("binding_url").and_then(Value::as_str);
            if let (Some(controller_type), Some(file)) = (text(binding, "controller_type"), file) {
                manifest.default_bindings.push(DefaultBinding { controller_type, file: file.to_owned() });
            }
        }
        Ok(manifest)
    }

    fn add_set(&mut self, name: &str) -> usize {
        if let Some(index) = self.sets_by_name.get(name) {
            return *index;
        }
        self.sets.push(ActionSet { name: name.to_owned() });
        self.sets_by_name.insert(name.to_owned(), self.sets.len() - 1);
        self.sets.len() - 1
    }

    /// The place of an action.  `name` must be in lower case.
    pub fn action(&self, name: &str) -> Option<usize> {
        self.actions_by_name.get(name).copied()
    }

    /// The place of a set.  `name` must be in lower case.
    pub fn set(&self, name: &str) -> Option<usize> {
        self.sets_by_name.get(name).copied()
    }

    /// The program's own binding for a kind of controller.
    pub fn default_binding(&self, controller_type: &str) -> Option<&DefaultBinding> {
        self.default_bindings.iter().find(|binding| binding.controller_type == controller_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "actions": [
            {"name": "/actions/Main/in/Grab", "type": "boolean", "requirement": "mandatory"},
            {"name": "/actions/main/in/hand", "type": "Skeleton", "skeleton": "/skeleton/hand/left"},
            {"name": "/actions/menu/out/buzz", "type": "vibration"},
            {"name": "/actions/menu/in/what", "type": "smell"},
            {"name": "/actions//in", "type": "boolean"},
            {"name": "/actions/main/in/grab", "type": "pose"},
        ],
        "action_sets": [{"name": "/actions/main", "usage": "leftright"}],
        "default_bindings": [
            {"controller_type": "Knuckles", "binding_url": "Bindings/Index.json"},
            {"controller_type": "knuckles", "binding_url": "second.json"}
        ]
    }"#;

    #[test]
    fn a_manifest_is_read() {
        let manifest = ActionManifest::parse(MANIFEST).unwrap();
        let names: Vec<&str> = manifest.actions.iter().map(|action| action.name.as_str()).collect();
        assert_eq!(names, ["/actions/main/in/grab", "/actions/main/in/hand", "/actions/menu/out/buzz"]);
        assert_eq!(manifest.actions[0].kind, ActionKind::Boolean, "the first of two counts");
        assert_eq!(manifest.actions[1].skeleton.as_deref(), Some("/skeleton/hand/left"));
        assert_eq!((manifest.set("/actions/main"), manifest.set("/actions/menu")), (Some(0), Some(1)), "a set that isn't listed");
        assert_eq!(manifest.default_binding("knuckles").unwrap().file, "Bindings/Index.json");
        assert_eq!((manifest.default_binding("vive_controller"), manifest.has_dominant_hand), (None, false));
    }

    #[test]
    fn something_else_is_no_manifest() {
        assert_eq!(ActionManifest::parse("{}"), Err(FileError::Missing("actions")));
        assert!(matches!(ActionManifest::parse("oops"), Err(FileError::Json(_))));
    }
}
