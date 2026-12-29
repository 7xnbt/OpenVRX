//! Which icon shows a device: its kind and its state, from what the runtime
//! says about it.  The app and the dashboard in the headset both ask here,
//! so that they show the same device alike.

use openvrx_core::device::{DeviceClass, Handedness};
use openvrx_core::pose::TrackingResult;
use openvrx_core::DeviceSnapshot;

use crate::icons::named_icons;
use crate::{IconKind, IconRequest, IconState};

/// The icon kind of a device.
pub fn kind_of(dev: &DeviceSnapshot) -> IconKind {
    let d = &dev.descriptor;
    match (d.class, d.handedness) {
        (DeviceClass::HeadMountedDisplay, _) => IconKind::Headset,
        (DeviceClass::Controller, Some(Handedness::Left)) => IconKind::LeftController,
        (DeviceClass::Controller, Some(Handedness::Right)) => IconKind::RightController,
        (DeviceClass::Controller, _) => IconKind::Controller,
        (DeviceClass::GenericTracker, _) => IconKind::Tracker,
        (DeviceClass::TrackingReference, _) => {
            let model = d.appearance.render_model.as_deref().unwrap_or("");
            if model.to_ascii_lowercase().contains("gen2") || d.model.contains("2.0") {
                IconKind::BaseStation2
            } else {
                IconKind::BaseStation
            }
        }
        _ => IconKind::Other,
    }
}

/// The status a device's icon shows.
pub fn state_of(dev: &DeviceSnapshot) -> IconState {
    if !dev.connected {
        return IconState::Off;
    }
    let low = dev
        .battery
        .is_some_and(|b| b.level.is_some_and(|l| l < 0.15) && !b.charging);
    let state = match dev.pose.result {
        TrackingResult::Valid if low => IconState::ReadyLow,
        TrackingResult::Valid => IconState::Ready,
        TrackingResult::Limited => IconState::ReadyAlert,
        TrackingResult::Uninitialized | TrackingResult::Calibrating => IconState::Searching,
        TrackingResult::Lost | TrackingResult::OutOfRange => IconState::SearchingAlert,
        TrackingResult::Error => IconState::NotReady,
    };
    match state {
        _ if dev.activated => state,
        // Hidden from applications: show it idle.
        IconState::Ready => IconState::Standby,
        _ => IconState::StandbyAlert,
    }
}

/// The asset request for a device: from the files and the driver its descriptor names, for
/// its kind and its state.
pub fn request_for(dev: &DeviceSnapshot) -> IconRequest {
    let a = &dev.descriptor.appearance;
    let state = state_of(dev);
    IconRequest {
        driver: a.icon_driver.clone(),
        key: a.icon_key.clone(),
        kind: kind_of(dev),
        state,
        named: named_icons(state, &a.status_icons),
        own: None,
    }
}
