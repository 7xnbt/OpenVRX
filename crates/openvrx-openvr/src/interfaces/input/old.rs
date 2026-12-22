//! Buttons and axes for programs that know nothing of actions.

use std::collections::HashMap;
use std::sync::Arc;

use openvrx_assets::parts::Controls;
use openvrx_core::time::shared_now_ns;
use openvrx_input::{OldButtons, OldDevice};
use openvrx_ipc::session::DeviceDetail;

use super::{devices, is_listening};
use crate::paths;
use crate::program::{lock, Program};
use crate::types::{class, ControllerAxis, ControllerState};

/// A controller that has been asked for.
struct Controller {
    detail: Arc<DeviceDetail>,
    /// `None` when it has no buttons.
    device: Option<OldDevice>,
    last: OldButtons,
    /// Goes up whenever something changes.
    packet: u32,
}

/// All of them, by their numbers.
#[derive(Default)]
pub struct Controllers(HashMap<u32, Controller>);

/// What the user does to a controller, whatever the program is.
fn buttons(program: &Program, device: u32) -> Option<(OldButtons, u32)> {
    if !matches!(program.class(device), class::CONTROLLER | class::TRACKER) || !devices::is_connected(program, device) {
        return None;
    }
    let detail = program.link().device(device)?;
    let mut controllers = lock(&program.states.input.old);
    let known = controllers.0.entry(device).or_insert_with(|| new(&detail, 0));
    if !Arc::ptr_eq(&known.detail, &detail) {
        *known = new(&detail, known.packet);
    }
    let readings = devices::readings(program, device, detail.components.len());
    let now = known.device.as_mut()?.update(&readings, shared_now_ns());
    if now != known.last {
        known.last = now;
        known.packet = known.packet.wrapping_add(1);
    }
    Some((now, known.packet))
}

fn new(detail: &Arc<DeviceDetail>, packet: u32) -> Controller {
    let device = OldDevice::new(&devices::controller_type(detail), &detail.components);
    Controller { detail: Arc::clone(detail), device, last: OldButtons::default(), packet }
}

/// A controller for programs that know nothing of actions: its buttons and
/// axes as they are numbered for such programs.  `None` for devices without
/// any.  For programs that have actions nothing is ever pressed.
pub fn old_state(program: &Program, device: u32) -> Option<ControllerState> {
    let (buttons, packet) = buttons(program, device)?;
    if !super::is_using_legacy_input(program) {
        return Some(ControllerState::default());
    }
    // Another number than before, so that programs look at the empty state.
    let nothing = ControllerState { packet: packet.wrapping_add(1 << 30), ..ControllerState::default() };
    if !is_listening(program) {
        return Some(nothing);
    }
    let axes = buttons.axes.map(|[x, y]| ControllerAxis { x, y });
    Some(ControllerState { packet, pressed: buttons.pressed, touched: buttons.touched, axes, ..nothing })
}

/// What the user does to the controller at a place, for drawing its parts.
pub fn controls_at(program: &Program, place: u64) -> Controls {
    let path = paths::name(place);
    let device = path.and_then(|path| devices::device_at(program, &path)).map(|(device, _)| device);
    device.and_then(|device| buttons(program, device)).map_or_else(Controls::default, |(buttons, _)| Controls {
        pressed: buttons.pressed,
        touched: buttons.touched,
        axes: buttons.axes,
    })
}
