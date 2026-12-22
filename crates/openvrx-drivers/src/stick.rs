//! A dead zone for thumbsticks, which some wear down so far that they don't
//! rest at the middle any more.
//!
//! The axes of a stick (`/input/joystick/x` and `/y`, `/input/thumbstick/x`
//! and `/y`, and the like) are taken together: while the stick is closer to
//! the middle than the dead zone, both are 0; beyond it, the distance from
//! the middle starts again from 0, so that the whole way is still there.
//! This happens where the driver's values come in, so legacy axes, actions
//! and OpenXR all see the same.  What the driver said is kept, so that a
//! change of the dead zone counts at once, also for a stick that is held
//! still.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use openvrx_core::components::ComponentKind;
use openvrx_core::device::DeviceId;
use openvrx_core::registry::DeviceEntry;
use openvrx_core::time::Timestamp;

use crate::driver::Shared;
use crate::sync::lock;

/// The largest dead zone: beyond it the stick would hardly have a way left.
pub(crate) const LARGEST: f32 = 0.9;

/// The dead zone, and what drivers said about their sticks.
#[derive(Debug, Default)]
pub(crate) struct StickDeadZone {
    /// The dead zone's radius as the bits of an `f32`; 0 is none.
    radius: AtomicU32,
    /// What the driver last said, by device and component.
    raw: Mutex<HashMap<(DeviceId, u32), f32>>,
}

impl StickDeadZone {
    /// The radius, from 0 for none to [`LARGEST`].
    pub fn radius(&self) -> f32 {
        f32::from_bits(self.radius.load(Ordering::Acquire))
    }

    /// Use a dead zone of this radius from now on, also for what the sticks
    /// said last.  What isn't a number counts as none.
    pub fn set(&self, shared: &Shared, radius: f32) {
        let radius = if radius.is_finite() { radius.clamp(0.0, LARGEST) } else { 0.0 };
        if self.radius.swap(radius.to_bits(), Ordering::AcqRel) == radius.to_bits() {
            return;
        }
        tracing::info!(percent = radius * 100.0, "the thumbsticks' dead zone has changed");
        let raw = lock(&self.raw);
        for (&(id, index), &value) in raw.iter() {
            let Some((entry, now)) = shared.drivers.iter().filter_map(crate::driver::Driver::run).find_map(|run| {
                let device = run.device_by_id(id)?;
                Some((std::sync::Arc::clone(&device.entry), run.context.now()))
            }) else {
                continue;
            };
            let Some(component) = entry.components().get(index) else { continue };
            if let Some(axis) = axis_of(&component.path) {
                apply(&raw, radius, &entry, index, axis, value, now);
            }
        }
    }

    /// A driver gives the value of a scalar component.  Returns `false` if it
    /// isn't an axis of a stick, which is left to the caller.
    pub fn update(&self, entry: &DeviceEntry, index: u32, path: &str, value: f32, at: Timestamp) -> bool {
        let Some(axis) = axis_of(path) else { return false };
        let mut raw = lock(&self.raw);
        raw.insert((entry.id(), index), value);
        apply(&raw, self.radius(), entry, index, axis, value, at);
        true
    }

    /// The device is gone.
    pub fn forget(&self, id: DeviceId) {
        lock(&self.raw).retain(|(device, _), _| *device != id);
    }
}

/// An axis of a stick: whether it's x, and the path of the other one.
struct Axis {
    is_x: bool,
    other: String,
}

/// Whether a path is that of a stick's axis.
fn axis_of(path: &str) -> Option<Axis> {
    let (stick, axis) = path.rsplit_once('/')?;
    // Drivers send values a thousand times a second: nothing is allocated
    // for what isn't a stick.
    let name = stick.rsplit('/').next()?.as_bytes();
    let has = |word: &str| name.windows(word.len()).any(|part| part.eq_ignore_ascii_case(word.as_bytes()));
    if !(has("joystick") || has("thumbstick")) {
        return None;
    }
    let (is_x, other) = match axis {
        "x" => (true, "y"),
        "y" => (false, "x"),
        "X" => (true, "Y"),
        "Y" => (false, "X"),
        _ => return None,
    };
    Some(Axis { is_x, other: format!("{stick}/{other}") })
}

/// Put the axis `index`, whose driver said `value`, and the other axis of
/// its stick into the registry with the dead zone taken out.
fn apply(raw: &HashMap<(DeviceId, u32), f32>, radius: f32, entry: &DeviceEntry, index: u32, axis: Axis, value: f32, at: Timestamp) {
    let components = entry.components();
    let is_scalar = |kind| matches!(kind, ComponentKind::ScalarOneSided | ComponentKind::ScalarTwoSided);
    // The other axis counts once its driver has said something about it.
    let other = components
        .all()
        .iter()
        .position(|component| component.path == axis.other && is_scalar(component.kind))
        .map(|other| other as u32)
        .and_then(|other| Some((other, *raw.get(&(entry.id(), other))?)));
    match other {
        Some((other, other_value)) => {
            let (x, y) = if axis.is_x { (value, other_value) } else { (other_value, value) };
            let [x, y] = radial([x, y], radius);
            let (mine, theirs) = if axis.is_x { (x, y) } else { (y, x) };
            set(entry, index, mine, at);
            set(entry, other, theirs, at);
        }
        None => set(entry, index, radial([value, 0.0], radius)[0], at),
    }
}

/// Set a value.  Most drivers send all of them all the time, so only what is
/// new goes on to applications.
fn set(entry: &DeviceEntry, index: u32, value: f32, at: Timestamp) {
    let Some(component) = entry.components().get(index) else { return };
    if !component.is_active() || component.value() != value {
        entry.set_component(index, value, at);
    }
}

/// A stick's place with a dead zone of `radius` taken out: nothing inside
/// it, and from its edge on, the distance from the middle starts again from
/// 0 and reaches 1 where it did before.  The direction stays.
pub(crate) fn radial(place: [f32; 2], radius: f32) -> [f32; 2] {
    if radius <= 0.0 {
        return place;
    }
    let [x, y] = place;
    let distance = x.hypot(y);
    if distance <= radius {
        return [0.0, 0.0];
    }
    // Beyond 1, where some sticks reach, it stays as it was.
    let new = ((distance - radius) / (1.0 - radius)).min(distance.max(1.0));
    let scale = new / distance;
    [x * scale, y * scale]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_is_still_and_the_edge_stays_where_it_was() {
        assert_eq!(radial([0.3, -0.4], 0.0), [0.3, -0.4], "no dead zone changes nothing");
        assert_eq!(radial([0.1, 0.1], 0.2), [0.0, 0.0]);
        let [x, y] = radial([0.6, 0.8], 0.2);
        assert!((x - 0.6).abs() < 1e-6 && (y - 0.8).abs() < 1e-6, "at the edge: {x} {y}");
        let [x, y] = radial([0.0, -0.6], 0.2);
        assert!(x == 0.0 && (y + 0.5).abs() < 1e-6, "half way out of the dead zone is half way: {y}");
        let [x, y] = radial([0.3, 0.4], 0.25);
        assert!((y / x - 4.0 / 3.0).abs() < 1e-5, "the direction stays");
        assert_eq!(radial([1.2, 0.0], 0.2), [1.2, 0.0]);
    }

    #[test]
    fn sticks_are_told_by_their_paths() {
        let x = axis_of("/input/joystick/x").unwrap();
        assert!(x.is_x && x.other == "/input/joystick/y");
        let y = axis_of("/input/thumbstick/y").unwrap();
        assert!(!y.is_x && y.other == "/input/thumbstick/x");
        assert!(axis_of("/input/Thumbstick_Left/x").is_some());
        for other in ["/input/trackpad/x", "/input/trigger/value", "/input/joystick/click", "x"] {
            assert!(axis_of(other).is_none(), "{other}");
        }
    }
}
