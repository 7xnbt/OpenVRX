//! The interfaces of OpenVR, one module each.
//!
//! A module has the list of its methods (`METHODS`) and a `State` with
//! what it remembers of a program.

pub mod applications;
pub mod chaperone;
pub mod chaperone_setup;
pub mod compositor;
pub mod input;
pub mod notifications;
pub mod overlay;
pub mod overlay_view;
pub mod render_models;
pub mod screenshots;
pub mod settings;
pub mod small;
pub mod system;

use crate::abi::tables::Interface;

const fn interface(name: &'static str, methods: &'static [crate::abi::Method]) -> Interface {
    Interface { name, methods }
}

/// Every interface there is.  For others programs get an error, which they
/// have to expect: no runtime has all of them.
pub const ALL: &[Interface] = &[
    interface("IVRSystem", system::METHODS),
    interface("IVRCompositor", compositor::METHODS),
    interface("IVRChaperone", chaperone::METHODS),
    interface("IVRChaperoneSetup", chaperone_setup::METHODS),
    interface("IVRInput", input::METHODS),
    interface("IVROverlay", overlay::METHODS),
    interface("IVROverlayView", overlay_view::METHODS),
    interface("IVRRenderModels", render_models::METHODS),
    interface("IVRSettings", settings::METHODS),
    interface("IVRApplications", applications::METHODS),
    interface("IVRNotifications", notifications::METHODS),
    interface("IVRScreenshots", screenshots::METHODS),
    interface("IVRExtendedDisplay", small::EXTENDED_DISPLAY),
    interface("IVRHeadsetView", small::HEADSET_VIEW),
    interface("IVRResources", small::RESOURCES),
    interface("IVRDriverManager", small::DRIVER_MANAGER),
    interface("IVRDebug", small::DEBUG),
    interface("IVRProperties", small::PROPERTIES),
    interface("IVRTrackedCamera", small::TRACKED_CAMERA),
    interface("IVRSpatialAnchors", small::SPATIAL_ANCHORS),
];

/// What the interfaces remember.
#[derive(Default)]
pub struct States {
    /// [`system`].
    pub system: system::State,
    /// [`compositor`].
    pub compositor: compositor::State,
    /// [`chaperone`].
    pub chaperone: chaperone::State,
    /// [`chaperone_setup`].
    pub chaperone_setup: chaperone_setup::State,
    /// [`applications`].
    pub applications: applications::State,
    /// [`input`].
    pub input: input::State,
    /// [`overlay`].
    pub overlay: overlay::State,
    /// [`render_models`].
    pub render_models: render_models::State,
    /// [`notifications`].
    pub notifications: notifications::State,
    /// [`screenshots`].
    pub screenshots: screenshots::State,
    /// [`small`].
    pub small: small::State,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{slots, tables};

    /// Every version of an interface has all of its methods.  Those
    /// with a question mark are in no header, only their place is known.
    #[test]
    fn nothing_is_missing() {
        for interface in ALL {
            let known = slots::of(interface.name).unwrap_or_else(|| panic!("{} isn't in interfaces.txt", interface.name));
            let mut gaps: Vec<String> = known
                .versions
                .iter()
                .flat_map(|(version, _)| tables::missing(interface, *version).into_iter().map(move |name| format!("{version:03} {name}")))
                .filter(|gap| !gap.contains('?'))
                .collect();
            gaps.dedup();
            assert!(gaps.is_empty(), "{} lacks {gaps:#?}", interface.name);
            // And the other way round: names that no version has are typing
            // mistakes.
            let has = |name: &str| known.versions.iter().any(|(_, methods)| methods.contains(&name));
            let unknown: Vec<&str> = interface.methods.iter().map(|method| method.name).filter(|name| !has(name)).collect();
            assert!(unknown.is_empty(), "{} has methods that OpenVR doesn't have: {unknown:?}", interface.name);
        }
    }
}
