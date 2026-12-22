//! The plan: which part of which device does which action.
//!
//! It is made from a program's suggestions and the controllers that are
//! there, and made anew when either of them changes.  See the steps in
//! [`crate::input`].

use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_client::RuntimeLink;
use openvrx_core::components::BoneTransform;
use openvrx_core::properties::id;
use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::{DeviceBlock, Placement, DEVICE_ACTIVE, DEVICE_CONNECTED, DEVICE_POSE_VALID};

use super::controllers::{pose_on_controller, told_pose, Candidate, Hands, Model, Pose, Role};
use super::paths::{Paths, LEFT, RIGHT};
use super::profiles::Profile;
use super::sources::{Finder, Memory, Source};
use super::trackers::{self, Tracker};
use super::{Action, Suggested};
use crate::extensions::{Enabled, Extension};
use crate::sys::*;
use crate::system::device_name;

/// OpenVR's device class of a controller.
const CONTROLLER: u32 = 2;

/// The profile for trackers.
const TRACKER_PROFILE: &str = "htc/vive_tracker_htcx";

/// The controllers and trackers that are there.  Finding out may ask the
/// daemon, so it happens before anything is locked.
#[derive(Default)]
pub struct Present {
    /// Controllers.
    pub controllers: Vec<(Candidate, Arc<DeviceDetail>)>,
    /// Trackers, if the program cares.
    pub trackers: Vec<Tracker>,
}

impl Present {
    /// Look around.
    pub fn now(link: &RuntimeLink, enabled: Enabled) -> Self {
        if !link.is_alive() {
            return Self::default();
        }
        let devices = &link.block().devices;
        let head = Some(devices[0].pose.load()).filter(|pose| pose.has(DEVICE_POSE_VALID)).map(|pose| pose.placement.inverse());
        let controllers = devices.iter().zip(0..).filter(|(block, _)| block.class.load(Ordering::Acquire) == CONTROLLER);
        let controllers = controllers.filter_map(|(block, device)| {
            let pose = block.pose.load();
            if !pose.has(DEVICE_CONNECTED | DEVICE_ACTIVE) {
                return None;
            }
            let detail = link.device(device)?;
            let role = match detail.properties.int32(id::CONTROLLER_ROLE_HINT) {
                Some(1) => Role::Left,
                Some(2) => Role::Right,
                _ => Role::Any,
            };
            let side = head.filter(|_| pose.has(DEVICE_POSE_VALID)).map(|head| head.then(&pose.placement).position[0]);
            Some((Candidate { device, role, side, used_ns: block.used_ns.load(Ordering::Acquire) }, detail))
        });
        let trackers = if enabled.has(Extension::ViveTracker) { trackers::connected(link) } else { Vec::new() };
        Self { controllers: controllers.collect(), trackers }
    }

    /// Put the controllers into the hands.
    pub fn share_out(&self, hands: &mut Hands) {
        let candidates: Vec<Candidate> = self.controllers.iter().map(|(candidate, _)| *candidate).collect();
        hands.follow(&candidates);
    }

    /// What there is to know about a controller.
    pub fn detail(&self, device: u32) -> Option<&Arc<DeviceDetail>> {
        self.controllers.iter().find(|(candidate, _)| candidate.device == device).map(|(_, detail)| detail)
    }
}

/// What a device is to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hand { left: bool, model: Model },
    Tracker,
}

/// A hand with a controller, or something with a tracker on it.
pub struct Holder {
    /// `/user/hand/left`, for example.
    pub user: XrPath,
    /// Index of the device.
    pub device: u32,
    /// What there is to know about the device.
    pub detail: Arc<DeviceDetail>,
    /// What the program believes it is; `None` when it knows nothing that
    /// comes close.
    pub profile: Option<&'static Profile>,
    kind: Kind,
}

impl Holder {
    fn is_same(&self, other: &Self) -> bool {
        (self.user, self.device, self.kind) == (other.user, other.device, other.kind) && Arc::ptr_eq(&self.detail, &other.detail)
    }

    /// What to call the device.
    pub fn name(&self) -> String {
        let (known, other) = match self.kind {
            Kind::Hand { model, .. } => (model.name(), "Controller"),
            Kind::Tracker => (None, "Tracker"),
        };
        known.map(str::to_owned).or_else(|| device_name(&self.detail)).unwrap_or_else(|| other.to_owned())
    }

    /// Where a pose is on the device.
    pub fn pose(&self, pose: Pose, block: &DeviceBlock) -> Placement {
        let offset = |i: usize| block.offsets.get(i).map_or_else(BoneTransform::default, |offset| offset.load());
        match self.kind {
            Kind::Hand { left, model } => pose_on_controller(&self.detail, offset, model, pose, left),
            Kind::Tracker => told_pose(&self.detail, offset, pose).unwrap_or_default(),
        }
    }
}

/// An input (or output) that does an action.
pub struct Binding {
    /// The action.
    pub action: Arc<Action>,
    /// Whose input it is.
    pub user: XrPath,
    /// The path the program suggested.
    pub path: XrPath,
    /// A number for the input.  All bindings of one trigger have the same,
    /// whether they are about its click or its value.
    pub input: usize,
    /// Place in [`Plan::holders`].
    pub holder: usize,
    /// Which part of the device it is.
    pub source: Source,
    /// What has to be remembered about it.
    pub memory: Memory,
}

/// What matters of the program.
#[derive(Clone, Copy)]
pub struct Program<'a> {
    /// Its paths.
    pub paths: &'a Paths,
    /// It was written for OpenXR 1.1.
    pub version_1_1: bool,
    /// The extensions it uses.
    pub enabled: Enabled,
}

/// The plan.
#[derive(Default)]
pub struct Plan {
    /// Who has what.
    pub holders: Vec<Holder>,
    /// What does what.
    pub bindings: Vec<Binding>,
    /// How many different [`Binding::input`] there are.
    pub inputs: usize,
}

impl Plan {
    /// The profile in use for a hand or tracker.
    pub fn profile(&self, user: XrPath) -> Option<&'static Profile> {
        self.holders.iter().find(|holder| holder.user == user)?.profile
    }

    /// Notice controllers that came, went or changed.  Returns whether the
    /// program sees other profiles than before.
    pub fn follow(&mut self, hands: &mut Hands, present: &Present, suggested: &Suggested, program: Program) -> bool {
        let holders = holders(hands, present, suggested, program.paths);
        let same = holders.len() == self.holders.len() && holders.iter().zip(&self.holders).all(|(new, old)| new.is_same(old));
        if same {
            return false;
        }
        let profiles = |holders: &[Holder]| holders.iter().filter_map(|h| Some((h.user, h.profile?.name))).collect::<Vec<_>>();
        let changed = profiles(&holders) != profiles(&self.holders);
        *self = Self::new(holders, suggested, program);
        changed
    }

    /// Fit the suggestions to the devices.
    fn new(holders: Vec<Holder>, suggested: &Suggested, program: Program) -> Self {
        let mut bindings = Vec::new();
        let mut inputs: Vec<(XrPath, &str)> = Vec::new();
        for (place, holder) in holders.iter().enumerate() {
            let Some((profile, suggestions)) = holder.profile.and_then(|p| Some((p, suggested.get(p.name)?))) else { continue };
            let left = matches!(holder.kind, Kind::Hand { left: true, .. });
            let finder = Finder::new(&holder.detail, left, profile);
            for suggestion in suggestions.iter().filter(|suggestion| suggestion.user == holder.user) {
                let Some(input) = profile.parse(&suggestion.text, program.version_1_1, program.enabled) else { continue };
                let action = &suggestion.action;
                let Some(source) = finder.find(input.output, input.identifier, input.component, action.want()) else {
                    tracing::debug!(action = action.name, input = &*suggestion.text, "this controller has nothing that could do it");
                    continue;
                };
                tracing::debug!(action = action.name, input = &*suggestion.text, ?source, "bound");
                let key = (suggestion.user, input.identifier);
                let number = inputs.iter().position(|known| *known == key).unwrap_or_else(|| {
                    inputs.push(key);
                    inputs.len() - 1
                });
                bindings.push(Binding {
                    action: action.clone(),
                    user: suggestion.user,
                    path: suggestion.path,
                    input: number,
                    holder: place,
                    source,
                    memory: Memory::default(),
                });
            }
        }
        let inputs = inputs.len();
        Self { holders, bindings, inputs }
    }
}

/// Who has which device, and what the program knows that comes closest to it.
fn holders(hands: &mut Hands, present: &Present, suggested: &Suggested, paths: &Paths) -> Vec<Holder> {
    present.share_out(hands);
    let mut holders = Vec::new();
    for (left, path, device) in [(true, LEFT, hands.devices[0]), (false, RIGHT, hands.devices[1])] {
        // A path the program never named can't be in a suggestion, but the
        // program may ask for the profile later.
        let (Some(device), Ok(user)) = (device, paths.number(path)) else { continue };
        let Some(detail) = present.detail(device) else { continue };
        let model = Model::of(detail);
        let profile = model.choose(|profile| suggested.contains_key(profile.name));
        holders.push(Holder { user, device, detail: detail.clone(), profile, kind: Kind::Hand { left, model } });
    }
    if let Some(suggestions) = suggested.get(TRACKER_PROFILE) {
        for suggestion in suggestions.iter() {
            if holders.iter().any(|holder| holder.user == suggestion.user) {
                continue;
            }
            let Ok(user) = paths.text(suggestion.user) else { continue };
            let Some(Tracker { device, detail }) = present.trackers.iter().find(|tracker| tracker.is(&user)).cloned() else { continue };
            let profile = super::profiles::PROFILES.iter().find(|profile| profile.name == TRACKER_PROFILE);
            holders.push(Holder { user: suggestion.user, device, detail, profile, kind: Kind::Tracker });
        }
    }
    holders
}
