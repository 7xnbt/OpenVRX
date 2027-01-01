//! The program's actions and the devices they are bound to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::SystemTime;

use openvrx_client::inputs::{Input, Inputs};
use openvrx_core::components::ComponentKind;
use openvrx_core::properties::id as prop;
use openvrx_core::time::shared_now_ns;
use openvrx_input::editing::CONTROLLER_TYPES;
use openvrx_input::{nearest_binding, ActionManifest, ActiveSet, Binding, Controller, InputEngine, Reading, Values};
use openvrx_ipc::session::{AppRequest, AppResponse, DeviceDetail, SettingValue};
use openvrx_ipc::shared::{Placement, DEVICE_CONNECTED, MAX_COMPONENTS};

use crate::interfaces::{render_models, system};
use crate::program::Program;
use crate::types::{class, role, Matrix34, DEVICE_COUNT, NO_DEVICE};

/// What kind of controller one without a name is.
const NAMELESS: &str = "generic";
/// How often the user's choice of bindings, and the files, are looked at
/// again while the program runs, so that a change counts without a restart.
const LOOK_AGAIN_NS: u64 = 1_000_000_000;

/// A device that has been looked at.
struct Known {
    detail: Arc<DeviceDetail>,
    place: String,
    /// Where its poses are, as far as somebody has asked.
    poses: HashMap<String, Matrix34>,
    /// The binding it has, and its file.
    bound: Option<(PathBuf, Arc<Binding>)>,
}

/// A binding file as it was read.
struct Loaded {
    /// When it was changed then, and its size; `None` when it wasn't there.
    stamp: Option<(SystemTime, u64)>,
    /// `None` when it can't be used.
    binding: Option<Arc<Binding>>,
}

/// The actions of a program that has some.
pub struct Actions {
    /// Their state.
    pub engine: InputEngine,
    /// The file they come from.
    pub manifest: PathBuf,
    /// When they were read.
    pub since_ns: u64,
    /// Whose settings count.
    app_key: String,
    devices: HashMap<u32, Known>,
    /// Bindings by their files.
    bindings: HashMap<PathBuf, Loaded>,
    /// When the bindings were last looked at again.
    looked_ns: u64,
}

/// What kind of controller a device is.
pub fn controller_type(detail: &DeviceDetail) -> String {
    let name = detail.properties.string(prop::CONTROLLER_TYPE).unwrap_or_default().trim().to_lowercase();
    if name.is_empty() {
        NAMELESS.to_owned()
    } else {
        name
    }
}

/// Whether a controller's kind tells nothing: there is none, or it was made
/// from the name of its tracking system, as SteamVR does for drivers that
/// give none (`alvr_server_controller`).  People and programs know such a
/// controller as [`NAMELESS`].
pub fn is_nameless(detail: &DeviceDetail) -> bool {
    let kind = controller_type(detail);
    let system = detail.properties.string(prop::TRACKING_SYSTEM_NAME).unwrap_or_default().to_lowercase();
    let made = kind.strip_prefix(system.as_str()).is_some_and(|ending| matches!(ending, "_controller" | "_tracker"));
    kind == NAMELESS || (made && !CONTROLLER_TYPES.iter().any(|(known, _)| *known == kind))
}

/// Where a device is for OpenVR, such as `/user/hand/left`.  `None` for
/// those that are nowhere, and for a second controller for the same hand.
pub fn place_of(program: &Program, device: u32, detail: &DeviceDetail) -> Option<String> {
    let name = controller_type(detail);
    match program.class(device) {
        class::HEADSET => Some("/user/head".to_owned()),
        class::CONTROLLER | class::TRACKER => {
            let hint = detail.properties.int32(prop::CONTROLLER_ROLE_HINT).unwrap_or(role::NONE);
            let hand = match hint {
                role::LEFT_HAND => Some("/user/hand/left"),
                role::RIGHT_HAND => Some("/user/hand/right"),
                4 => Some("/user/treadmill"),
                5 => Some("/user/stylus"),
                _ => None,
            };
            if program.class(device) == class::CONTROLLER && matches!(hint, role::LEFT_HAND | role::RIGHT_HAND) {
                let first = system::device_with_role(program, hint);
                return hand.filter(|_| first == device || first == NO_DEVICE).map(str::to_owned);
            }
            hand.map(str::to_owned).or_else(|| place_of_type(&name))
        }
        _ => None,
    }
}

/// Where a device is that says so with its type.
fn place_of_type(name: &str) -> Option<String> {
    if name == "gamepad" {
        return Some("/user/gamepad".to_owned());
    }
    // SteamVR names trackers after what the user wears them on.
    let worn = name.strip_prefix("vive_tracker_")?;
    let sided = ["left", "right"].into_iter().find_map(|side| Some((side, worn.strip_prefix(side)?.strip_prefix('_')?)));
    match (sided, worn) {
        (Some((side, part @ ("foot" | "shoulder" | "elbow" | "knee" | "wrist" | "ankle"))), _) => Some(format!("/user/{part}/{side}")),
        (None, "waist" | "chest" | "camera" | "keyboard") => Some(format!("/user/{worn}")),
        _ => None,
    }
}

/// The device at a place, or one of whose parts has this path.
pub fn device_at(program: &Program, path: &str) -> Option<(u32, Arc<DeviceDetail>)> {
    (0..DEVICE_COUNT).filter(|device| program.class(*device) != class::NONE).find_map(|device| {
        let detail = program.link().device(device)?;
        let place = place_of(program, device, &detail)?;
        path.strip_prefix(place.as_str()).filter(|part| part.is_empty() || part.starts_with('/'))?;
        Some((device, detail))
    })
}

/// What a device reports at the moment, as far as it is meant for the
/// program.  Whatever has to do with buttons and axes begins here.
pub fn readings(program: &Program, device: u32, count: usize) -> Vec<Reading> {
    let block = program.link().block().devices.get(device as usize);
    block.map_or_else(Vec::new, |block| read_all(Inputs::new(block, program.application_type().kind()), count))
}

/// The first `count` components.
pub fn read_all(inputs: Inputs, count: usize) -> Vec<Reading> {
    let read = |Input { value, active, changed_ns }| Reading { value, active, changed_ns };
    (0..count.min(MAX_COMPONENTS)).filter_map(|component| inputs.get(component)).map(read).collect()
}

/// The device is switched on and can be reached.
pub fn is_connected(program: &Program, device: u32) -> bool {
    program.class(device) != class::NONE && program.link().device_pose(device).has(DEVICE_CONNECTED)
}

/// The text of a setting, if it has one.
fn setting(program: &Program, section: &str, key: &str) -> Option<String> {
    match program.link().app(AppRequest::GetSetting { section: section.to_owned(), key: key.to_owned() }) {
        Ok(AppResponse::Setting { value: Some(SettingValue::Text(text)) }) => Some(text).filter(|text| !text.is_empty()),
        Ok(_) => None,
        Err(error) => {
            tracing::debug!(section, key, "the setting can't be read: {error}");
            None
        }
    }
}

/// The file that a path or a `file:` address means.  `None` when it is
/// neither, or not complete.
pub fn file_of(address: &str) -> Option<PathBuf> {
    let Some(rest) = address.strip_prefix("file://").filter(|rest| rest.starts_with('/')) else {
        return Some(PathBuf::from(address)).filter(|path| path.is_absolute());
    };
    // A path of Windows doesn't begin with the slash.
    let rest = if cfg!(windows) { &rest[1..] } else { rest };
    let mut bytes = Vec::with_capacity(rest.len());
    let mut left = rest.as_bytes();
    while let Some((first, after)) = left.split_first() {
        let code = after.get(..2).and_then(|digits| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok());
        left = match (first, code) {
            (b'%', Some(code)) => {
                bytes.push(code);
                &after[2..]
            }
            _ => {
                bytes.push(*first);
                after
            }
        };
    }
    Some(PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())).filter(|path| path.is_absolute())
}

/// Read a file that people edit: it needn't be proper UTF-8.
fn read(path: &Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) => {
            tracing::warn!(file = %path.display(), "the file can't be read: {error}");
            None
        }
    }
}

impl Actions {
    /// Read a program's manifest.  Why it can't be used is in the log.
    pub fn load(program: &Program, manifest: &Path) -> Option<Self> {
        match ActionManifest::parse(&read(manifest)?) {
            Ok(actions) => {
                tracing::info!(
                    file = %manifest.display(),
                    actions = actions.actions.len(),
                    bindings = actions.default_bindings.len(),
                    "the program has actions"
                );
                Some(Self {
                    engine: InputEngine::new(actions),
                    manifest: manifest.to_owned(),
                    since_ns: shared_now_ns(),
                    app_key: program.link().identity().app_key.clone(),
                    devices: HashMap::new(),
                    bindings: HashMap::new(),
                    looked_ns: shared_now_ns(),
                })
            }
            Err(error) => {
                tracing::error!(file = %manifest.display(), "the program's list of actions is no use: {error}");
                None
            }
        }
    }

    /// Take notice of devices that appeared, changed or vanished.
    pub fn refresh(&mut self, program: &Program) {
        for device in 0..DEVICE_COUNT {
            let detail = if program.class(device) == class::NONE { None } else { program.link().device(device) };
            let place = detail.as_ref().and_then(|detail| place_of(program, device, detail));
            let (Some(detail), Some(place)) = (detail, place) else {
                if self.devices.remove(&device).is_some() {
                    self.engine.remove_controller(device);
                }
                continue;
            };
            if self.devices.get(&device).is_some_and(|known| Arc::ptr_eq(&known.detail, &detail) && known.place == place) {
                continue;
            }
            let bound = self.binding_for(program, &detail, false);
            self.bind(device, &detail, &place, bound.clone());
            self.devices.insert(device, Known { detail, place, poses: HashMap::new(), bound });
        }
    }

    /// Use a binding for a device, or none.
    fn bind(&mut self, device: u32, detail: &DeviceDetail, place: &str, bound: Option<(PathBuf, Arc<Binding>)>) {
        let kind = controller_type(detail);
        let Some((file, binding)) = bound else {
            // Normal for headsets and trackers.
            tracing::info!(device, kind, place, "the program has no binding for this device");
            self.engine.remove_controller(device);
            return;
        };
        tracing::info!(device, kind, place, made_for = binding.controller_type, file = %file.display(), "the device gets a binding");
        self.engine.set_controller(&Controller { device, place, controller_type: &kind, components: &detail.components, binding: &binding });
    }

    /// Look again which binding each device is to have: the user may have
    /// chosen another one, or changed the file, while the program runs.
    fn look_again(&mut self, program: &Program) {
        let mut devices: Vec<u32> = self.devices.keys().copied().collect();
        devices.sort_unstable();
        for device in devices {
            let Some(known) = self.devices.get(&device) else { continue };
            let (detail, place, old) = (Arc::clone(&known.detail), known.place.clone(), known.bound.clone());
            let bound = self.binding_for(program, &detail, true);
            let same = match (&old, &bound) {
                (Some((old_file, old)), Some((file, new))) => old_file == file && Arc::ptr_eq(old, new),
                (None, None) => true,
                _ => false,
            };
            if same {
                continue;
            }
            tracing::info!(device, "the binding changed while the program runs");
            self.bind(device, &detail, &place, bound.clone());
            if let Some(known) = self.devices.get_mut(&device) {
                known.bound = bound;
            }
        }
    }

    /// The user's choice, then the program's own binding for this kind of
    /// controller, then the one for the most similar kind.  A nameless
    /// controller also gets what is meant for generic ones.  With `look_again`
    /// files that have changed since they were read are read again.
    fn binding_for(&mut self, program: &Program, detail: &DeviceDetail, look_again: bool) -> Option<(PathBuf, Arc<Binding>)> {
        let (kind, components) = (controller_type(detail), &detail.components);
        let mut kinds = vec![kind.as_str()];
        if kind != NAMELESS && is_nameless(detail) {
            kinds.push(NAMELESS);
        }
        for kind in &kinds {
            let Some(address) = setting(program, &self.app_key, &format!("{kind}_CurrentURL")) else { continue };
            match file_of(&address) {
                Some(file) => {
                    if let Some(binding) = self.binding(&file, look_again) {
                        return Some((file, binding));
                    }
                }
                None => tracing::warn!(address, "the binding the user has chosen is no file on this PC"),
            }
        }
        let folder = self.manifest.parent().map(Path::to_owned).unwrap_or_default();
        let manifest = self.engine.manifest();
        let file = |kind: &str| Some(folder.join(manifest.default_binding(kind)?.file.replace('\\', "/")));
        let own = kinds.iter().find_map(|kind| file(kind));
        let is_held = components.iter().any(|component| component.path.starts_with("/input/trigger") || component.path.starts_with("/input/grip"));
        let has_stick = components.iter().any(|c| matches!(c.path.as_str(), "/input/joystick/x" | "/input/thumbstick/x"));
        let available: Vec<&str> = manifest.default_bindings.iter().map(|binding| binding.controller_type.as_str()).collect();
        let other = nearest_binding(&kind, has_stick, &available).filter(|_| is_held && !kind.starts_with("vive_tracker")).and_then(file);
        [own, other].into_iter().flatten().find_map(|file| Some((file.clone(), self.binding(&file, look_again)?)))
    }

    /// The binding in a file, read once; with `look_again` once more if the
    /// file has changed since.
    fn binding(&mut self, file: &Path, look_again: bool) -> Option<Arc<Binding>> {
        let stamp = || std::fs::metadata(file).ok().map(|meta| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len()));
        let now = match self.bindings.get(file) {
            Some(known) if !look_again => return known.binding.clone(),
            Some(known) => {
                let now = stamp();
                if known.stamp == now {
                    return known.binding.clone();
                }
                tracing::info!(file = %file.display(), "the binding file has changed");
                now
            }
            None => stamp(),
        };
        let binding = read(file).and_then(|text| match Binding::parse(&text) {
            Ok(binding) => Some(Arc::new(binding)),
            Err(error) => {
                tracing::error!(file = %file.display(), "the binding is no use: {error}");
                None
            }
        });
        self.bindings.insert(file.to_owned(), Loaded { stamp: now, binding: binding.clone() });
        binding
    }

    /// Read all devices and work out what the actions are like.
    pub fn update(&mut self, program: &Program, sets: &[ActiveSet], now_ns: u64, listening: bool) {
        self.refresh(program);
        if now_ns.saturating_sub(self.looked_ns) >= LOOK_AGAIN_NS {
            self.looked_ns = now_ns;
            self.look_again(program);
        }
        let here = self.devices.iter().filter(|(device, _)| is_connected(program, **device));
        let values: Vec<Values> =
            here.map(|(device, known)| Values { device: *device, readings: readings(program, *device, known.detail.components.len()) }).collect();
        self.engine.update(sets, &values, now_ns, listening);
    }

    /// What is known of a device.
    pub fn detail(&self, device: u32) -> Option<&Arc<DeviceDetail>> {
        self.devices.get(&device).map(|known| &known.detail)
    }

    /// The variant of the controller that a binding is for.
    pub fn variant(&mut self, program: &Program, device: u32) -> Option<String> {
        let detail = Arc::clone(self.detail(device)?);
        let (_, binding) = self.binding_for(program, &detail, false)?;
        Some(binding.variant.clone())
    }

    /// Where one of a device's poses is, seen from the device.  Its driver
    /// knows best; otherwise the model of the controller has a place of this
    /// name.  A device that has neither is taken as a point.
    pub fn pose_offset(&mut self, program: &Program, device: u32, path: &str) -> Matrix34 {
        let Some(known) = self.devices.get_mut(&device) else { return Matrix34::IDENTITY };
        let components = &known.detail.components;
        if let Some(index) = components.iter().position(|c| c.path == path && c.kind == ComponentKind::Pose) {
            let number = components[..index].iter().filter(|c| c.kind == ComponentKind::Pose).count();
            let block = &program.link().block().devices[device as usize];
            let is_told = block.components.get(index).is_some_and(|component| component.active.load(Ordering::Acquire) != 0);
            if let Some(offset) = block.offsets.get(number).filter(|_| is_told) {
                let offset = offset.load();
                return Placement { position: offset.position, orientation: offset.rotation }.into();
            }
        }
        let Some(name) = path.strip_prefix("/pose/").filter(|name| *name != "raw") else { return Matrix34::IDENTITY };
        if let Some(offset) = known.poses.get(path) {
            return *offset;
        }
        let model = known.detail.properties.string(prop::RENDER_MODEL_NAME).unwrap_or_default();
        // The names of OpenXR are newer than most models.
        let names: &[&str] = match name {
            "openxr_aim" => &["openxr_aim", "tip"],
            "openxr_grip" => &["openxr_grip", "handgrip", "grip"],
            _ => &[name],
        };
        let offset = names.iter().find_map(|name| render_models::place_of_part(program, model, name)).unwrap_or_else(|| {
            tracing::debug!(device, model, name, "nobody knows where this pose of the controller is");
            Matrix34::IDENTITY
        });
        known.poses.insert(path.to_owned(), offset);
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trackers_are_where_they_are_worn() {
        let place = |name: &str| place_of_type(name);
        assert_eq!(place("vive_tracker_left_foot").as_deref(), Some("/user/foot/left"));
        assert_eq!(place("vive_tracker_waist").as_deref(), Some("/user/waist"));
        assert_eq!((place("vive_tracker_handed"), place("vive_tracker"), place("knuckles")), (None, None, None));
        assert_eq!(place("gamepad").as_deref(), Some("/user/gamepad"));
    }

    #[test]
    fn addresses_of_files() {
        let (plain, address, means) = if cfg!(windows) {
            (r"C:\My games\actions.json", "file:///C:/My%20games/100%/%C3%A4.json", "C:/My games/100%/ä.json")
        } else {
            ("/home/me/My games/actions.json", "file:///home/me/My%20games/100%/%C3%A4.json", "/home/me/My games/100%/ä.json")
        };
        assert_eq!(file_of(plain), Some(PathBuf::from(plain)));
        assert_eq!(file_of(address), Some(PathBuf::from(means)));
        assert_eq!((file_of("actions.json"), file_of("vr-input-workshop://12"), file_of("")), (None, None, None));
    }
}
