//! The pointer on overlays: what it touches, its cursor, and what happened
//! there.

use glam::Vec3;
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_core::components::HapticEvent;
use openvrx_core::properties::id as prop;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::events as kind;
use openvrx_ipc::shared::Placement;

use super::own::{self, Own};
use super::placing::{self, Place};
use super::{OverlayError, State};
use crate::abi::{In, Out};
use crate::events::Happened;
use crate::handles;
use crate::interfaces::render_models::place_of_part;
use crate::interfaces::system::device_with_role;
use crate::program::{lock, Program};
use crate::types::overlay::{IntersectionParams, IntersectionResults, MaskPrimitive};
use crate::types::{role, Event, Matrix34, Vector2, Vector3, DEVICE_COUNT};

/// Most parts a mask can have (`k_unMaxOverlayIntersectionMaskPrimitivesCount`).
const MOST_PRIMITIVES: u32 = 32;
/// Size of `VREvent_t` up to version 009.
const EVENT_SIZE_UNTIL_09: u32 = 40;

/// What the program was told about the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointing {
    /// The overlay it is on.
    overlay: u32,
    /// Where, in the overlay's units; nowhere until it has moved there.
    at: Option<Vector2>,
}

impl Pointing {
    /// The overlay it is on.
    pub fn overlay(&self) -> u32 {
        self.overlay
    }
}

/// What has to be looked after when something else has changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surroundings {
    tracking: TrackingSpace,
    scene: u32,
}

/// Place of a mouse event.
fn place_in(data: &[u64; 6]) -> Vector2 {
    Vector2([f32::from_bits(data[0] as u32), f32::from_bits((data[0] >> 32) as u32)])
}

/// Where the pointer is after an event.
pub fn after(pointing: Option<Pointing>, happened: &Happened) -> Option<Pointing> {
    let Happened { overlay, data, .. } = happened;
    match happened.kind {
        kind::FOCUS_ENTER => Some(Pointing { overlay: *overlay, at: None }),
        kind::FOCUS_LEAVE => pointing.filter(|pointing| pointing.overlay != *overlay),
        kind::MOUSE_MOVE..=kind::MOUSE_BUTTON_UP => Some(Pointing { overlay: *overlay, at: Some(place_in(data)) }),
        _ => pointing,
    }
}

/// See to everything that depends on what else happens.  The event methods
/// call this, because programs do so all the time.  `pointing` is where the
/// pointer is now, if that has changed.
pub fn follow(program: &Program, pointing: Option<Option<Pointing>>) {
    let state = &program.states.overlay;
    let all = state.all_own();
    if all.is_empty() {
        return;
    }
    if let Some(pointing) = pointing {
        let before = std::mem::replace(&mut *lock(&state.pointing), pointing);
        for overlay in [before, pointing].into_iter().flatten().filter_map(|pointing| state.own(pointing.overlay)) {
            move_cursor(program, &overlay);
        }
    }
    let scene = if all.iter().any(|own| own.looks().scene_process != 0) { program.scene_application().pid } else { 0 };
    let now = Surroundings { tracking: program.tracking(), scene };
    let before = lock(&state.surroundings).replace(now);
    if before.is_some_and(|before| before != now) {
        for own in all {
            if let Err(code) = own::apply(program, &own) {
                tracing::warn!(overlay = own.id(), code = code.0, "an overlay doesn't follow a change of its surroundings");
            }
        }
    }
}

/// Put the cursor of an overlay where it belongs.
fn move_cursor(program: &Program, own: &Own) {
    let state = &program.states.overlay;
    let looks = own.looks();
    let Some(cursor) = state.own(looks.cursor) else { return };
    let pointed = lock(&state.pointing).filter(|pointing| pointing.overlay == own.id()).and_then(|pointing| pointing.at);
    let on = pointed.map(|at| (own.id(), looks.cursor_at.unwrap_or(at)));
    let moved = cursor.with_looks(|cursor| {
        // It may be on another overlay already.
        if on.is_none() && cursor.on.is_some_and(|(overlay, _)| overlay != own.id()) {
            return false;
        }
        std::mem::replace(&mut cursor.on, on) != on
    });
    if moved {
        if let Err(code) = own::apply(program, &cursor) {
            tracing::debug!(overlay = cursor.id(), code = code.0, "the cursor doesn't move");
        }
    }
}

pub(super) fn get_overlay_input_method(program: &Program, handle: u64, method: Out<i32>) -> OverlayError {
    own::read(program, handle, method, |looks| Ok(looks.input_method))
}

pub(super) fn set_overlay_input_method(program: &Program, handle: u64, method: i32) -> OverlayError {
    own::change(program, handle, |looks| {
        looks.input_method = method;
        OverlayError::NONE
    })
}

pub(super) fn get_overlay_mouse_scale(program: &Program, handle: u64, scale: Out<Vector2>) -> OverlayError {
    own::read(program, handle, scale, |looks| Ok(looks.mouse_scale))
}

pub(super) fn set_overlay_mouse_scale(program: &Program, handle: u64, scale: In<Vector2>) -> OverlayError {
    let Some(scale) = scale.read() else { return OverlayError::INVALID_PARAMETER };
    own::change(program, handle, |looks| {
        looks.mouse_scale = scale;
        OverlayError::NONE
    })
}

/// Whether a place, in the units of the mask, belongs to it.  Its y counts
/// from the top, as in the program's picture.
fn is_inside(mask: &[MaskPrimitive], [x, y]: [f32; 2]) -> bool {
    mask.is_empty()
        || mask.iter().any(|part| match (part.kind, part.data) {
            (0, [left, top, width, height]) => (left..=left + width).contains(&x) && (top..=top + height).contains(&y),
            (_, [middle_x, middle_y, radius, _]) => (x - middle_x).hypot(y - middle_y) <= radius,
        })
}

pub(super) fn set_overlay_intersection_mask(
    program: &Program,
    handle: u64,
    parts: In<MaskPrimitive>,
    count: u32,
    size: u32,
) -> OverlayError {
    if count > MOST_PRIMITIVES {
        return OverlayError::TOO_MANY_MASK_PRIMITIVES;
    }
    if count > 0 && (parts.address().is_null() || size as usize != size_of::<MaskPrimitive>()) {
        return OverlayError::INVALID_PARAMETER;
    }
    let mask = parts.read_all(count as usize);
    if mask.iter().any(|part| !matches!(part.kind, 0 | 1) || !part.data[..3].iter().all(|side| side.is_finite())) {
        return OverlayError::BAD_MASK_PRIMITIVE;
    }
    own::change(program, handle, |looks| {
        looks.mask = mask;
        OverlayError::NONE
    })
}

/// Where a ray hits an overlay that the user sees.
pub(super) fn compute_overlay_intersection(
    program: &Program,
    handle: u64,
    ray: In<IntersectionParams>,
    results: Out<IntersectionResults>,
) -> bool {
    let Some(ray) = ray.read() else { return false };
    let Ok((surface, looks, visible)) = placing::surface(program, handle, ray.origin) else { return false };
    if !visible || looks.picture.is_none() {
        return false;
    }
    let Some(hit) = surface.hit(Vec3::from_array(ray.source.0), Vec3::from_array(ray.direction.0)) else { return false };
    let [width, height] = looks.mouse_scale.0;
    if !is_inside(&looks.mask, [hit.uv[0] * width, (1.0 - hit.uv[1]) * height]) {
        return false;
    }
    results.write(IntersectionResults {
        point: Vector3(hit.point.to_array()),
        normal: Vector3(hit.normal.to_array()),
        uv: Vector2(hit.uv),
        distance: hit.distance,
    });
    true
}

/// The dashboard turns what controllers do into events, which is all this
/// was for.  `IVROverlay` has had no such method since version 018.
pub(super) fn handle_controller_overlay_interaction_as_mouse(program: &Program, handle: u64, _device: u32) -> bool {
    if own::find(program, handle).is_ok_and(|own| own.looks().input_method != 1) {
        let code = set_overlay_input_method(program, handle, 1);
        if code != OverlayError::NONE {
            tracing::warn!(code = code.0, "the overlay gets no events of the pointer");
        }
    }
    false
}

pub(super) fn is_hover_target_overlay(program: &Program, handle: u64) -> bool {
    program.events.look(program);
    let pointing = *lock(&program.states.overlay.pointing);
    own::find(program, handle).is_ok_and(|own| pointing.is_some_and(|pointing| pointing.overlay == own.id()))
}

pub(super) fn poll_next_overlay_event(program: &Program, handle: u64, event: Out<Event>, size: u32) -> bool {
    let Ok(own) = own::find(program, handle) else { return false };
    while let Some(happened) = program.events.next_of_overlay(program, own.id()) {
        let looks = own.looks();
        // The runtime knows nothing of masks: for the program, the pointer
        // isn't there.  A button is let go of wherever that happens.
        if matches!(happened.kind, kind::MOUSE_MOVE | kind::MOUSE_BUTTON_DOWN) {
            let [x, y] = place_in(&happened.data).0;
            if !is_inside(&looks.mask, [x, looks.mouse_scale.0[1] - y]) {
                continue;
            }
        }
        let mut happened = happened;
        if happened.device >= DEVICE_COUNT && matches!(happened.kind, kind::MOUSE_MOVE..=kind::SCROLL_DISCRETE | kind::SCROLL_SMOOTH) {
            happened.device = pointing_device(program, &own).unwrap_or(happened.device);
        }
        event.write_bytes(&happened.event(shared_now_ns()), size as usize);
        return true;
    }
    false
}

pub(super) fn poll_next_overlay_event_until_09(program: &Program, handle: u64, event: Out<Event>) -> bool {
    poll_next_overlay_event(program, handle, event, EVENT_SIZE_UNTIL_09)
}

/// Where a controller points: along the way its model says.
fn aim(program: &Program, device: u32) -> Option<Placement> {
    let pose = program.pose(device, Space::Standing, shared_now_ns());
    let model = program.link().device(device).and_then(|d| d.properties.string(prop::RENDER_MODEL_NAME).map(str::to_owned));
    let tip = model.and_then(|model| place_of_part(program, &model, "tip")).unwrap_or(Matrix34::IDENTITY);
    if pose.valid { pose.matrix.times(&tip).placement() } else { None }
}

/// The controller that holds the pointer on an overlay.  The runtime only
/// tells where the pointer is, so it is the one that points there best.
fn pointing_device(program: &Program, own: &Own) -> Option<u32> {
    /// `TrackingUniverseStanding`.
    const STANDING: i32 = 1;
    let pointing = lock(&program.states.overlay.pointing).filter(|pointing| pointing.overlay == own.id())?;
    let (surface, looks, _) = placing::surface(program, handles::overlay(own.id()), STANDING).ok()?;
    let off = |device: u32| {
        let aim = aim(program, device)?;
        let [u, v] = surface.hit(aim.translation(), aim.rotation() * Vec3::NEG_Z)?.uv;
        let [width, height] = looks.mouse_scale.0;
        Some(pointing.at.map_or(0.0, |at| (u - at.0[0] / width).hypot(v - at.0[1] / height)))
    };
    let hands = [role::RIGHT_HAND, role::LEFT_HAND].map(|role| device_with_role(program, role));
    let pointing = hands.into_iter().filter(|device| *device < DEVICE_COUNT).filter_map(|device| Some((off(device)?, device)));
    pointing.min_by(|(one, _), (other, _)| one.total_cmp(other)).map(|(_, device)| device)
}

/// Let the controller that points at an overlay vibrate.
pub(super) fn trigger_laser_mouse_haptic_vibration(
    program: &Program,
    handle: u64,
    seconds: f32,
    frequency: f32,
    amplitude: f32,
) -> OverlayError {
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    if ![seconds, frequency, amplitude].iter().all(|number| number.is_finite() && *number >= 0.0) {
        return OverlayError::INVALID_PARAMETER;
    }
    program.events.look(program);
    let Some(device) = pointing_device(program, &own) else { return OverlayError::REQUEST_FAILED };
    let event = HapticEvent { duration_secs: seconds, frequency_hz: frequency, amplitude: amplitude.min(1.0) };
    match program.link().trigger_haptic(device, None, event) {
        Ok(()) => OverlayError::NONE,
        Err(error) => {
            tracing::debug!(device, "the controller doesn't vibrate: {error}");
            OverlayError::REQUEST_FAILED
        }
    }
}

/// Change something about the cursor of an overlay.
fn change_cursor(program: &Program, handle: u64, change: impl FnOnce(&mut super::looks::Looks)) -> OverlayError {
    let code = own::change(program, handle, |looks| {
        change(looks);
        OverlayError::NONE
    });
    if let Some(own) = own::find(program, handle).ok().filter(|_| code == OverlayError::NONE) {
        move_cursor(program, &own);
    }
    code
}

/// `cursor` is an overlay made for that with `SetOverlayTransformCursor`.
pub(super) fn set_overlay_cursor(program: &Program, handle: u64, cursor: u64) -> OverlayError {
    let cursor = match cursor {
        0 => None,
        handle => match own::find(program, handle) {
            Ok(cursor) if matches!(cursor.looks().place, Place::Cursor { .. }) => Some(cursor),
            Ok(_) => return OverlayError::WRONG_TRANSFORM_TYPE,
            Err(code) => return code,
        },
    };
    let own = match own::find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let new = cursor.map_or(0, |cursor| cursor.id());
    if let Some(old) = program.states.overlay.own(own.looks().cursor).filter(|old| old.id() != new) {
        let was_there = old.with_looks(|looks| looks.on.take_if(|(on, _)| *on == own.id()).is_some());
        if was_there {
            if let Err(code) = own::apply(program, &old) {
                return code;
            }
        }
    }
    change_cursor(program, handle, |looks| looks.cursor = new)
}

pub(super) fn set_overlay_cursor_position_override(program: &Program, handle: u64, at: In<Vector2>) -> OverlayError {
    let Some(at) = at.read().filter(|at| at.0.iter().all(|side| side.is_finite())) else { return OverlayError::INVALID_PARAMETER };
    change_cursor(program, handle, |looks| looks.cursor_at = Some(at))
}

pub(super) fn clear_overlay_cursor_position_override(program: &Program, handle: u64) -> OverlayError {
    change_cursor(program, handle, |looks| looks.cursor_at = None)
}

/// The controller that the user points with.
pub(super) fn get_primary_dashboard_device(program: &Program) -> u32 {
    let with_role = |role| Some(device_with_role(program, role)).filter(|device| *device < DEVICE_COUNT);
    // The right hand, the left hand; without controllers the headset.
    with_role(role::RIGHT_HAND).or_else(|| with_role(role::LEFT_HAND)).unwrap_or(0)
}

/// Nothing has the focus of a gamepad: the dashboard is for pointers.
pub(super) fn get_gamepad_focus_overlay(_: &Program) -> u64 {
    0
}

pub(super) fn set_gamepad_focus_overlay(_: &Program, _handle: u64) -> OverlayError {
    OverlayError::REQUEST_FAILED
}

pub(super) fn set_overlay_neighbor(_: &Program, _direction: i32, _from: u64, _to: u64) -> OverlayError {
    OverlayError::REQUEST_FAILED
}

pub(super) fn move_gamepad_focus_to_neighbor(_: &Program, _direction: i32, _from: u64) -> OverlayError {
    OverlayError::REQUEST_FAILED
}

impl State {
    /// The pointer was on an overlay that is gone.
    pub(super) fn forget_pointing(&self, overlay: u32) {
        lock(&self.pointing).take_if(|pointing| pointing.overlay == overlay);
    }
}

/// A place in the standing space, in real metres, for the runtime.
pub(super) fn standing_place(program: &Program, origin: i32, place: &Placement) -> Placement {
    let space = match origin {
        0 => Space::Seated,
        2 => Space::Tracking,
        _ => Space::Standing,
    };
    let real = program.tracking().from_app(space, place);
    program.link().block().room.load().standing.inverse().then(&real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_have_rectangles_and_circles() {
        let mask = [
            MaskPrimitive { kind: 0, data: [10.0, 20.0, 30.0, 40.0] },
            MaskPrimitive { kind: 1, data: [100.0, 100.0, 5.0, f32::NAN] },
        ];
        assert!(is_inside(&mask, [10.0, 20.0]) && is_inside(&mask, [40.0, 60.0]) && !is_inside(&mask, [41.0, 30.0]));
        assert!(is_inside(&mask, [103.0, 104.0]) && !is_inside(&mask, [104.0, 104.0]));
        assert!(is_inside(&[], [-5.0, 1e9]), "without a mask all of it");
    }
}
