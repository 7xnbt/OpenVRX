//! Where overlays are.

use openvrx_client::space::{Space, TrackingSpace};
use openvrx_ipc::session::{OverlayAnchor, OverlayStereo};
use openvrx_ipc::shared::Placement;

use super::looks::{flag, order, Looks};
use super::surface::Surface;
use super::{own, OverlayError};
use crate::abi::{In, Out, Text};
use crate::program::{ApplicationType, Program};
use crate::types::overlay::Projection;
use crate::types::{Matrix34, Vector2, DEVICE_COUNT};

/// How far away the rectangle is that stands for a picture an eye sees.  Its
/// size makes up for the distance; being far away, it stays in place when the
/// head moves before the picture is renewed.
const PROJECTION_DISTANCE: f32 = 10.0;
/// Overlays that are on overlays that are on overlays.
pub(super) const DEEPEST: u32 = 8;

/// Where an overlay is, as the program says it.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// In the room.
    Absolute {
        /// `ETrackingUniverseOrigin`.
        origin: i32,
        /// From there to the overlay.
        transform: Matrix34,
    },
    /// On a device.
    Device {
        /// Its index.
        device: u32,
        /// From there to the overlay.
        transform: Matrix34,
    },
    /// It is the cursor of other overlays.
    Cursor {
        /// The place in its picture that points, from the upper left.
        hotspot: Vector2,
    },
    /// It is all that an eye sees.
    Projection {
        /// `ETrackingUniverseOrigin`.
        origin: i32,
        /// From there to the eye.
        transform: Matrix34,
        /// What the eye sees.
        projection: Projection,
        /// `EVREye`.
        eye: i32,
    },
    /// It is a part of another one.
    Part {
        /// That one.
        parent: u32,
        /// From the upper left corner of that one to its own, in pixels of
        /// the other one's picture.
        position: [f32; 2],
    },
    /// It is a page of the dashboard.
    DashboardTab,
    /// It is the icon of one.
    DashboardThumb,
}

impl Place {
    /// `VROverlayTransformType`.
    fn kind(&self) -> i32 {
        match self {
            Self::Absolute { .. } => 0,
            Self::Device { .. } => 1,
            Self::Cursor { .. } => 4,
            Self::DashboardTab => 5,
            Self::DashboardThumb => 6,
            Self::Projection { .. } => 8,
            Self::Part { .. } => 9,
        }
    }
}

/// Where and how an overlay is drawn, for the runtime.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Panel {
    /// Where it is, in real metres.
    pub anchor: OverlayAnchor,
    /// Its width, in real metres.
    pub width_m: f32,
    /// 0 for a flat one, 1 for a whole cylinder.
    pub curvature: f32,
    /// Width of a texel relative to its height, if the place decides that.
    pub texel_aspect: Option<f32>,
    /// The eye that sees it, if only one does.
    pub eye: Option<OverlayStereo>,
    /// Number for the order.
    pub order: u32,
    /// The program shows it.
    pub visible: bool,
    /// It goes away while the dashboard is open.
    pub hidden_by_dashboard: bool,
}

fn transform_of(anchor: &OverlayAnchor) -> Matrix34 {
    match anchor {
        OverlayAnchor::Room { transform, .. } | OverlayAnchor::Device { transform, .. } => Matrix34(*transform),
    }
}

impl Panel {
    /// For one that isn't drawn.
    pub fn nowhere() -> Self {
        Self {
            anchor: OverlayAnchor::Room { transform: Matrix34::IDENTITY.0, seated: false },
            width_m: 1.0,
            curvature: 0.0,
            texel_aspect: None,
            eye: None,
            order: 0,
            visible: false,
            hidden_by_dashboard: false,
        }
    }

    /// Everything in it is a number, and it has a size.
    pub fn is_usable(&self) -> bool {
        let numbers = transform_of(&self.anchor).0.into_iter().flatten().all(f32::is_finite);
        numbers && self.width_m.is_finite() && self.width_m > 0.0
    }

    /// Something that is placed relative to this.  The offset is in real
    /// metres.
    fn carry(&self, offset: &Placement) -> OverlayAnchor {
        let transform = transform_of(&self.anchor).times(&Matrix34::from(*offset)).0;
        match self.anchor {
            OverlayAnchor::Room { seated, .. } => OverlayAnchor::Room { transform, seated },
            OverlayAnchor::Device { index, .. } => OverlayAnchor::Device { index, transform },
        }
    }
}

/// `matrix` with its position in real metres.
fn shrunk(matrix: &Matrix34, tracking: &TrackingSpace) -> [[f32; 4]; 3] {
    let mut rows = matrix.0;
    for row in &mut rows {
        row[3] = tracking.length_from_app(row[3]);
    }
    rows
}

/// A place in the room, as the program sees it, for the runtime.
fn in_room(tracking: &TrackingSpace, origin: i32, matrix: &Matrix34) -> OverlayAnchor {
    match origin {
        0 => OverlayAnchor::Room { transform: shrunk(matrix, tracking), seated: true },
        2 => {
            // The runtime knows no places relative to the tracking system's
            // origin.  `pointer::follow` looks after them when the room changes.
            let standing = Matrix34::from(tracking.origin(Space::Standing).inverse()).times(matrix);
            OverlayAnchor::Room { transform: shrunk(&standing, tracking), seated: false }
        }
        _ => OverlayAnchor::Room { transform: shrunk(matrix, tracking), seated: false },
    }
}

/// Where an overlay of the program is drawn; `None` when that is nowhere.
pub(super) fn panel(program: &Program, looks: &Looks) -> Option<Panel> {
    nested(program, looks, 0)
}

fn nested(program: &Program, looks: &Looks, depth: u32) -> Option<Panel> {
    let tracking = program.tracking();
    let of_scene = program.application_type() == ApplicationType::Scene && !looks.has(flag::SORT_WITH_OTHERS);
    let panel = Panel {
        width_m: tracking.length_from_app(looks.width_m),
        curvature: looks.curvature,
        order: order::encode(looks.sort_order, of_scene),
        visible: looks.shown,
        hidden_by_dashboard: !looks.has(flag::VISIBLE_IN_DASHBOARD),
        ..Panel::nowhere()
    };
    let parent = |id: u32| {
        let parent = program.states.overlay.own(id).filter(|_| depth < DEEPEST)?.looks();
        let panel = nested(program, &parent, depth + 1)?;
        Some((parent, panel))
    };
    Some(match &looks.place {
        Place::Absolute { origin, transform } => Panel { anchor: in_room(&tracking, *origin, transform), ..panel },
        Place::Device { device, transform } => {
            Panel { anchor: OverlayAnchor::Device { index: *device, transform: shrunk(transform, &tracking) }, ..panel }
        }
        // The dashboard says where, and it ignores all of this.
        Place::DashboardTab | Place::DashboardThumb => panel,
        Place::Projection { origin, transform, projection, eye } => {
            // Programs write down the tangents with one sign or the other.
            let [left, right, top, bottom] = [projection.left, projection.right, projection.top, projection.bottom].map(f32::abs);
            let middle = [(right - left) / 2.0, (top - bottom) / 2.0, -1.0].map(|side| side * PROJECTION_DISTANCE);
            let ahead = Matrix34([[1.0, 0.0, 0.0, middle[0]], [0.0, 1.0, 0.0, middle[1]], [0.0, 0.0, 1.0, middle[2]]]);
            let shape = looks.shown_pixels().map(|[width, height]| height / width * (left + right) / (top + bottom));
            Panel {
                anchor: in_room(&tracking, *origin, &transform.times(&ahead)),
                width_m: tracking.length_from_app((left + right) * PROJECTION_DISTANCE),
                curvature: 0.0,
                texel_aspect: shape.filter(|shape| shape.is_finite() && *shape > 0.0),
                eye: Some(if *eye == 1 { OverlayStereo::RightEye } else { OverlayStereo::LeftEye }),
                ..panel
            }
        }
        Place::Part { parent: id, position } => {
            let (on, carrier) = parent(*id)?;
            let [width, height] = on.shown_pixels()?;
            let [own_width, own_height] = looks.shown_pixels()?;
            let surface = local(&on, &carrier, [width, height]);
            let uv = [(position[0] + own_width / 2.0) / width, 1.0 - (position[1] + own_height / 2.0) / height];
            let part = own_width / width;
            Panel {
                anchor: carrier.carry(&surface.at(uv)),
                width_m: carrier.width_m * part,
                // The same radius.
                curvature: carrier.curvature * part,
                texel_aspect: Some(on.texel_aspect),
                order: order::of_part(carrier.order, looks.sort_order),
                visible: looks.shown && carrier.visible,
                hidden_by_dashboard: carrier.hidden_by_dashboard,
                eye: None,
            }
        }
        Place::Cursor { hotspot } => {
            let (id, at) = looks.on?;
            let (on, carrier) = parent(id)?;
            let surface = local(&on, &carrier, on.shown_pixels()?);
            let uv = [at.0[0] / on.mouse_scale.0[0], at.0[1] / on.mouse_scale.0[1]];
            let [width, height] = looks.shown_pixels()?;
            let height_m = panel.width_m * height / (width * looks.texel_aspect);
            // From the place that points to the middle.
            let offset = [(0.5 - hotspot.0[0]) * panel.width_m, (hotspot.0[1] - 0.5) * height_m];
            let offset = Placement::new(glam::Vec3::new(offset[0], offset[1], 0.0), glam::Quat::IDENTITY);
            Panel {
                anchor: carrier.carry(&surface.at(uv).then(&offset)),
                // Over everything on the overlay.
                order: order::of_part(carrier.order, u32::MAX),
                visible: carrier.visible,
                hidden_by_dashboard: carrier.hidden_by_dashboard,
                ..panel
            }
        }
    })
}

/// An overlay without its place, in real metres.
fn local(looks: &Looks, panel: &Panel, [width, height]: [f32; 2]) -> Surface {
    let texel_aspect = panel.texel_aspect.unwrap_or(looks.texel_aspect);
    let size = [panel.width_m, panel.width_m * height / (width * texel_aspect)];
    Surface { placement: Placement::default(), size, bend: 0.0, tilt: looks.pre_curve_pitch }.bent(panel.curvature)
}

/// Put an overlay somewhere else.
fn put(program: &Program, handle: u64, place: impl FnOnce(&Place) -> Place) -> OverlayError {
    own::change(program, handle, |looks| {
        if looks.in_dashboard() || matches!(looks.place, Place::Part { .. }) {
            return OverlayError::WRONG_TRANSFORM_TYPE;
        }
        looks.place = place(&looks.place);
        OverlayError::NONE
    })
}

fn is_origin(origin: i32) -> bool {
    (0..=2).contains(&origin)
}

pub(super) fn get_overlay_transform_type(program: &Program, handle: u64, kind: Out<i32>) -> OverlayError {
    own::read(program, handle, kind, |looks| Ok(looks.place.kind()))
}

pub(super) fn set_overlay_transform_absolute(program: &Program, handle: u64, origin: i32, transform: In<Matrix34>) -> OverlayError {
    let Some(transform) = transform.read().filter(|_| is_origin(origin)) else { return OverlayError::INVALID_PARAMETER };
    put(program, handle, |_| Place::Absolute { origin, transform })
}

pub(super) fn get_overlay_transform_absolute(program: &Program, handle: u64, origin: Out<i32>, transform: Out<Matrix34>) -> OverlayError {
    own::look(program, handle, |looks| {
        let Place::Absolute { origin: from, transform: to } = &looks.place else { return OverlayError::WRONG_TRANSFORM_TYPE };
        origin.write(*from);
        transform.write(*to);
        OverlayError::NONE
    })
}

pub(super) fn set_overlay_transform_tracked_device_relative(
    program: &Program,
    handle: u64,
    device: u32,
    transform: In<Matrix34>,
) -> OverlayError {
    if device >= DEVICE_COUNT {
        return OverlayError::INVALID_TRACKED_DEVICE;
    }
    let Some(transform) = transform.read() else { return OverlayError::INVALID_PARAMETER };
    put(program, handle, |_| Place::Device { device, transform })
}

pub(super) fn get_overlay_transform_tracked_device_relative(
    program: &Program,
    handle: u64,
    device: Out<u32>,
    transform: Out<Matrix34>,
) -> OverlayError {
    own::look(program, handle, |looks| {
        let Place::Device { device: from, transform: to } = &looks.place else { return OverlayError::WRONG_TRANSFORM_TYPE };
        device.write(*from);
        transform.write(*to);
        OverlayError::NONE
    })
}

/// SteamVR wraps the picture around a part of the device's model.  OpenVRX
/// can only draw overlays as panels, so it says no.
pub(super) fn set_overlay_transform_tracked_device_component(program: &Program, handle: u64, device: u32, name: Text) -> OverlayError {
    if device >= DEVICE_COUNT {
        return OverlayError::INVALID_TRACKED_DEVICE;
    }
    own::look(program, handle, |looks| {
        tracing::warn!(overlay = looks.key, device, part = name.or_empty(), "overlays can't be drawn on a part of a device's model");
        OverlayError::REQUEST_FAILED
    })
}

pub(super) fn get_overlay_transform_tracked_device_component(
    program: &Program,
    handle: u64,
    _device: Out<u32>,
    _name: Out<std::ffi::c_char>,
    _room: u32,
) -> OverlayError {
    own::look(program, handle, |_| OverlayError::WRONG_TRANSFORM_TYPE)
}

pub(super) fn set_overlay_transform_cursor(program: &Program, handle: u64, hotspot: In<Vector2>) -> OverlayError {
    let Some(hotspot) = hotspot.read().filter(|spot| spot.0.iter().all(|side| side.is_finite())) else {
        return OverlayError::INVALID_PARAMETER;
    };
    put(program, handle, |_| Place::Cursor { hotspot })
}

pub(super) fn get_overlay_transform_cursor(program: &Program, handle: u64, hotspot: Out<Vector2>) -> OverlayError {
    own::look(program, handle, |looks| {
        let Place::Cursor { hotspot: spot } = &looks.place else { return OverlayError::WRONG_TRANSFORM_TYPE };
        hotspot.write(*spot);
        OverlayError::NONE
    })
}

pub(super) fn set_overlay_transform_projection(
    program: &Program,
    handle: u64,
    origin: i32,
    transform: In<Matrix34>,
    projection: In<Projection>,
    eye: i32,
) -> OverlayError {
    let (Some(transform), Some(projection)) = (transform.read(), projection.read()) else { return OverlayError::INVALID_PARAMETER };
    if !is_origin(origin) || !matches!(eye, 0 | 1) {
        return OverlayError::INVALID_PARAMETER;
    }
    put(program, handle, |_| Place::Projection { origin, transform, projection, eye })
}

pub(super) fn set_subview_position(program: &Program, handle: u64, x: f32, y: f32) -> OverlayError {
    if !(x.is_finite() && y.is_finite()) {
        return OverlayError::INVALID_PARAMETER;
    }
    own::change(program, handle, |looks| match &mut looks.place {
        Place::Part { position, .. } => {
            *position = [x, y];
            OverlayError::NONE
        }
        _ => OverlayError::WRONG_TRANSFORM_TYPE,
    })
}

/// The overlay as a program sees it, with its looks, whoever made it.
pub(super) fn surface(program: &Program, handle: u64, origin: i32) -> Result<(Surface, Looks, bool), OverlayError> {
    let space = match origin {
        0 => Space::Seated,
        1 => Space::Standing,
        2 => Space::Tracking,
        _ => return Err(OverlayError::INVALID_PARAMETER),
    };
    let (state, looks) = own::drawn(program, handle)?;
    // Without a picture it is as if it had a square one.
    let size = looks.picture.map_or([1; 2], |shown| shown.image_size);
    let aspect = state.aspect(size).ok_or(OverlayError::REQUEST_FAILED)?;
    let surface = Surface::of(program, &state, aspect, space).ok_or(OverlayError::REQUEST_FAILED)?;
    Ok((surface, looks, state.visible))
}

/// The place with these mouse coordinates.  SteamVR leaves the curvature out;
/// here the place is where the user sees it.
pub(super) fn get_transform_for_overlay_coordinates(
    program: &Program,
    handle: u64,
    origin: i32,
    at: Vector2,
    transform: Out<Matrix34>,
) -> OverlayError {
    if !transform.is_wanted() {
        return OverlayError::INVALID_PARAMETER;
    }
    match surface(program, handle, origin) {
        Ok((surface, looks, _)) => {
            let uv = [at.0[0] / looks.mouse_scale.0[0], at.0[1] / looks.mouse_scale.0[1]];
            if !uv.iter().all(|side| side.is_finite()) {
                return OverlayError::INVALID_PARAMETER;
            }
            transform.write(Matrix34::from(surface.at(uv)));
            OverlayError::NONE
        }
        Err(code) => code,
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};
    use openvrx_ipc::shared::RoomOrigins;

    use super::*;

    fn at(x: f32, y: f32, z: f32) -> Matrix34 {
        Matrix34([[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]])
    }

    fn position(anchor: OverlayAnchor) -> Vec3 {
        transform_of(&anchor).position()
    }

    #[test]
    fn places_mean_the_same_for_the_runtime() {
        let room = RoomOrigins { standing: Placement::new(Vec3::new(1.0, -0.5, 2.0), Quat::IDENTITY), ..Default::default() };
        let tracking = TrackingSpace::new(&room, 1.0);
        assert_eq!(in_room(&tracking, 1, &at(1.0, 2.0, 3.0)), OverlayAnchor::Room { transform: at(1.0, 2.0, 3.0).0, seated: false });
        assert_eq!(in_room(&tracking, 0, &at(1.0, 2.0, 3.0)), OverlayAnchor::Room { transform: at(1.0, 2.0, 3.0).0, seated: true });
        assert_eq!(position(in_room(&tracking, 2, &at(1.0, 2.0, 3.0))), Vec3::new(0.0, 2.5, 1.0));
        // A user who is made twice as large sees everything half as far away.
        let large = TrackingSpace::new(&room, 2.0);
        for (origin, seen) in [(1, at(1.0, 2.0, 3.0)), (2, at(1.0, 2.0, 3.0))] {
            let placed = room.standing.then(&Placement::from_rows(&transform_of(&in_room(&large, origin, &seen)).0));
            let space = if origin == 1 { Space::Standing } else { Space::Tracking };
            let expected = large.from_app(space, &Placement::from_rows(&seen.0));
            assert!(placed.translation().distance(expected.translation()) < 1e-5, "{origin}");
        }
    }

    #[test]
    fn a_scaled_matrix_scales_what_is_on_the_overlay() {
        let twice = [[2.0, 0.0, 0.0, 5.0], [0.0, 2.0, 0.0, 0.0], [0.0, 0.0, 2.0, 0.0]];
        let panel = Panel { anchor: OverlayAnchor::Room { transform: twice, seated: false }, ..Panel::nowhere() };
        let offset = Placement::new(Vec3::new(0.25, 0.0, 0.0), Quat::IDENTITY);
        assert_eq!(position(panel.carry(&offset)), Vec3::new(5.5, 0.0, 0.0));
        assert!(panel.is_usable());
        assert!(!Panel { width_m: 0.0, ..panel }.is_usable() && !Panel { width_m: f32::NAN, ..panel }.is_usable());
    }
}
