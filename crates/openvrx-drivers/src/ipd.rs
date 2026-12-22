//! The user's distance between the eyes in place of the headset's.
//!
//! This works like the IPD Override driver for SteamVR, which patches
//! vrserver so that the headset driver's calls pass through it.  OpenVRX is
//! the host itself, so it needs no patches:
//!
//! * `Prop_UserIpdMeters_Float` of the headset: what its driver writes is
//!   kept here, and while the override is on, the override goes into the
//!   registry in its place.  Programs read it there, and hear
//!   `VREvent_IpdChanged`; SteamVR's readout of the IPD shows the override
//!   the same way.
//! * The places of the eyes ([`crate::display`]): they keep their turn
//!   (canted displays) and their height and depth.  Only their sideways
//!   positions move, spread evenly about their old midpoint.
//!
//! Turning the override off puts the headset's latest value back, including
//! changes it made in the meantime, such as an IPD knob that was turned.
//!
//! When the headset's own value moves, also while the override stands in,
//! the program around the host hears it
//! ([`HostEvent::HeadsetIpd`](crate::HostEvent::HeadsetIpd)): it shows the
//! new distance in the headset, as SteamVR does while the knob is turned.

use std::sync::Mutex;

use openvrx_core::device::DeviceClass;
use openvrx_core::properties::{id as prop, PropertyValue};

use crate::device::property_changed;
use crate::display::dirty;
use crate::driver::Shared;
use crate::openvr::types::Matrix34;
use crate::sync::lock;

/// The headset's index.
pub(crate) const HEADSET: u32 = 0;

/// Whether the override is on, and what the headset said.
#[derive(Debug, Default)]
pub(crate) struct IpdOverride(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// The distance in metres; `None` is the headset's own.
    wanted: Option<f32>,
    /// What the headset's driver last wrote, if anything.
    headset: Option<PropertyValue>,
}

impl IpdOverride {
    /// The distance to draw the eyes at, in metres, while the override is
    /// on.
    pub fn wanted(&self) -> Option<f32> {
        lock(&self.0).wanted
    }

    /// The headset's own distance in metres, as its driver last wrote it.
    pub fn headset(&self) -> Option<f32> {
        lock(&self.0).headset.as_ref().and_then(PropertyValue::as_float).filter(|metres| is_distance(*metres))
    }

    /// The headset's driver writes the IPD property: `publish` gets what
    /// goes into the registry.  The lock is held meanwhile, so that a change
    /// of the override can't come in between.
    ///
    /// Returns what `publish` returned, and the new distance when the
    /// headset's own one moved: by a tenth of a millimetre at least, from a
    /// value it had reported before.  The first value isn't a move.
    pub fn headset_writes<R>(&self, value: Option<PropertyValue>, publish: impl FnOnce(Option<PropertyValue>) -> R) -> (R, Option<f32>) {
        let mut state = lock(&self.0);
        let before = state.headset.as_ref().and_then(PropertyValue::as_float).filter(|metres| is_distance(*metres));
        let now = value.as_ref().and_then(PropertyValue::as_float).filter(|metres| is_distance(*metres));
        if let Some(metres) = now.filter(|metres| Some(*metres) != before) {
            tracing::info!(millimetres = metres * 1000.0, "the headset reports its IPD");
        }
        let tenths = |metres: f32| (metres * 10_000.0).round();
        let moved = match (before, now) {
            (Some(before), Some(now)) if tenths(before) != tenths(now) => Some(now),
            _ => None,
        };
        state.headset = value;
        (publish(state.wanted.map(PropertyValue::float).or_else(|| state.headset.clone())), moved)
    }

    /// Turn the override on at `wanted` metres, or off with `None`.  The
    /// headset, if there is one, is redrawn at once.
    pub fn set(&self, shared: &Shared, wanted: Option<f32>) {
        let wanted = wanted.filter(|metres| metres.is_finite() && *metres > 0.0);
        let mut state = lock(&self.0);
        if state.wanted == wanted {
            return;
        }
        state.wanted = wanted;
        match wanted {
            Some(metres) => tracing::info!(millimetres = metres * 1000.0, "the eyes are drawn at the user's IPD"),
            None => tracing::info!("the eyes are drawn at the headset's own IPD"),
        }
        let Some((_, run, headset)) = shared.device(HEADSET).filter(|(_, _, device)| device.class == DeviceClass::HeadMountedDisplay) else {
            return;
        };
        let value = wanted.map(PropertyValue::float).or_else(|| state.headset.clone());
        let entry = &headset.entry;
        if entry.with_properties(|properties| properties.get(prop::USER_IPD_METERS) == value.as_ref()) {
            headset.screen.look_again(dirty::GEOMETRY);
            return;
        }
        match value {
            Some(value) => entry.set_property(prop::USER_IPD_METERS, value, run.context.events()),
            None => entry.erase_property(prop::USER_IPD_METERS, run.context.events()),
        }
        drop(state);
        // Redraws the headset as well.
        property_changed(shared, &run, entry, HEADSET, prop::USER_IPD_METERS);
    }
}

/// A distance between the eyes that can be one.
fn is_distance(metres: f32) -> bool {
    metres.is_finite() && metres > 0.0
}

/// Put the eyes `ipd` metres apart about their midpoint.  Their turn and
/// their height and depth stay; each stays on its own side.
pub(crate) fn spread_eyes(eyes: [Matrix34; 2], ipd: f32) -> [Matrix34; 2] {
    let [mut left, mut right] = eyes;
    let middle = (left[0][3] + right[0][3]) / 2.0;
    let half = if left[0][3] > right[0][3] { -ipd / 2.0 } else { ipd / 2.0 };
    left[0][3] = middle - half;
    right[0][3] = middle + half;
    [left, right]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Matrix34 {
        [[0.99, 0.0, 0.14, x], [0.0, 1.0, 0.0, 0.01], [-0.14, 0.0, 0.99, 0.02]]
    }

    #[test]
    fn only_the_sideways_places_of_the_eyes_move() {
        let [left, right] = spread_eyes([at(-0.031), at(0.033)], 0.08);
        assert!((right[0][3] - left[0][3] - 0.08).abs() < 1e-6);
        assert!(((left[0][3] + right[0][3]) / 2.0 - 0.001).abs() < 1e-6, "about the old midpoint");
        let unchanged = |m: Matrix34, n: Matrix34| (0..3).all(|r| (0..3).all(|c| m[r][c] == n[r][c])) && m[1][3] == n[1][3] && m[2][3] == n[2][3];
        assert!(unchanged(left, at(-0.031)) && unchanged(right, at(0.033)), "turn, height and depth stay");
        let [left, right] = spread_eyes([at(0.03), at(-0.03)], 0.07);
        assert!(left[0][3] > right[0][3], "a driver with the eyes the other way round keeps them so");
    }

    #[test]
    fn the_headsets_value_is_kept_while_the_override_stands_in() {
        let ipd = IpdOverride::default();
        lock(&ipd.0).wanted = Some(0.08);
        let (published, _) = ipd.headset_writes(Some(PropertyValue::float(0.0629)), |value| value);
        assert_eq!(published.and_then(|v| v.as_float()), Some(0.08));
        lock(&ipd.0).wanted = None;
        let (published, _) = ipd.headset_writes(Some(PropertyValue::float(0.064)), |value| value);
        assert_eq!(published.and_then(|v| v.as_float()), Some(0.064));
        assert_eq!(ipd.headset(), Some(0.064));
    }

    #[test]
    fn only_moves_of_the_headsets_own_ipd_count() {
        let ipd = IpdOverride::default();
        let write = |metres: f32| ipd.headset_writes(Some(PropertyValue::float(metres)), |_| ()).1;
        assert_eq!(write(0.0635), None, "the first value is no move");
        assert_eq!(write(0.0635), None, "nor is the same one again");
        assert_eq!(write(0.06352), None, "less than a tenth of a millimetre is noise");
        assert_eq!(write(0.0641), Some(0.0641));
        lock(&ipd.0).wanted = Some(0.07);
        assert_eq!(write(0.0652), Some(0.0652), "the knob counts while the override stands in");
        assert_eq!(write(f32::NAN), None, "nonsense is no move");
        assert_eq!(ipd.headset(), None);
        assert_eq!(write(0.066), None, "nor is what comes after it");
        assert_eq!(ipd.headset_writes(None, |_| ()).1, None);
    }
}
