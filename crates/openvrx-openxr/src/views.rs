//! The views: where the eyes are, and what part of their pictures is seen.

use std::f32::consts::{PI, TAU};

use openvrx_core::display::{Eye, Fov};
use openvrx_ipc::shared::Placement;

use crate::border::{enumerate_structures, guard, input, output};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::space::{space_of, to_xr, Moment};
use crate::sys::*;

/// Corners of the outline that is made from a headset's hidden area.
const OUTLINE_CORNERS: usize = 96;

fn check_stereo(kind: XrViewConfigurationType) -> Outcome<()> {
    if kind == XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO {
        return Ok(());
    }
    let text = format!("the session has no view configuration {kind}");
    Err(Failure::new(XrResult::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED, text))
}

/// A field of view for the program.
fn angles(fov: Fov) -> XrFovf {
    XrFovf { angle_left: fov.left.atan(), angle_right: fov.right.atan(), angle_up: fov.up.atan(), angle_down: fov.down.atan() }
}

/// `xrLocateViews`
pub unsafe extern "system" fn locate(
    session: XrSession,
    info: *const XrViewLocateInfo,
    state: *mut XrViewState,
    capacity: u32,
    count: *mut u32,
    views: *mut XrView,
) -> XrResult {
    guard("xrLocateViews", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, state) = unsafe { (input(info, "viewLocateInfo")?, output(state, "xrLocateViews", "viewState")?) };
        check_stereo(info.view_configuration_type)?;
        let space = space_of(&session, info.space, "space")?;
        let code = session.code()?;
        let setup = session.views()?;
        let moment = Moment::new(&session, info.display_time)?;
        let base = moment.space(&space);
        let head = moment.head();
        let seen = Eye::BOTH.map(|eye| head.then(&setup.eye_to_head_seen(eye)).seen_from(&base));
        state.view_state_flags = seen[0].flags;
        let known: Vec<(Placement, XrFovf)> = Eye::BOTH
            .iter()
            .zip(&seen)
            .map(|(eye, seen)| {
                // Programs that ignore the flags still need two eyes.
                let place = if seen.is_valid() { seen.placement } else { setup.eye_to_head_seen(*eye) };
                (place, angles(setup.fov[eye.index()]))
            })
            .collect();
        // SAFETY: as above.
        let written = unsafe {
            enumerate_structures(&known, (capacity, count, views), "xrLocateViews", |(place, fov), view: &mut XrView| {
                view.pose = to_xr(place);
                view.fov = *fov;
            })
        };
        written.map(|_| code)
    })
}

/// A mesh or an outline on the plane one metre ahead.
#[derive(Debug, Default, PartialEq)]
struct Mask {
    vertices: Vec<XrVector2f>,
    indices: Vec<u32>,
}

type Point = [f32; 2];

fn cross(a: Point, b: Point) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

/// Points as the program wants them.
fn vertices(points: &[Point]) -> Vec<XrVector2f> {
    points.iter().map(|p| XrVector2f { x: p[0], y: p[1] }).collect()
}

/// The hidden triangles, counter-clockwise.
fn hidden_mesh(hidden: &[Point]) -> Mask {
    let mut points = hidden[..hidden.len() - hidden.len() % 3].to_vec();
    for triangle in points.chunks_exact_mut(3) {
        if cross(minus(triangle[1], triangle[0]), minus(triangle[2], triangle[0])) < 0.0 {
            triangle.swap(1, 2);
        }
    }
    Mask { indices: (0..points.len() as u32).collect(), vertices: vertices(&points) }
}

/// Where a ray from `origin` first meets the side from `a` to `b`.
fn meets(origin: Point, direction: Point, a: Point, b: Point) -> Option<f32> {
    let side = minus(b, a);
    let divisor = cross(direction, side);
    if divisor.abs() < 1e-9 {
        return None;
    }
    let to_side = minus(a, origin);
    let (along, on_side) = (cross(to_side, side) / divisor, cross(to_side, direction) / divisor);
    (along > 0.0 && (-1e-4..=1.0001).contains(&on_side)).then_some(along)
}

/// The edge of what can be seen: around the middle of the view, as far as
/// nothing is hidden.  Headsets hide corners and edges, so every point of it
/// can be seen from the middle.
fn outline(hidden: &[Point], fov: Fov) -> Vec<Point> {
    let middle = [(fov.left + fov.right) / 2.0, (fov.up + fov.down) / 2.0];
    let corners = [[fov.left, fov.down], [fov.right, fov.down], [fov.right, fov.up], [fov.left, fov.up]];
    (0..OUTLINE_CORNERS)
        .map(|i| {
            let (sin, cos) = (TAU * i as f32 / OUTLINE_CORNERS as f32).sin_cos();
            let direction = [cos, sin];
            let sides = (0..4).map(|i| (corners[i], corners[(i + 1) % 4]));
            let edge = sides.filter_map(|(a, b)| meets(middle, direction, a, b)).fold(f32::INFINITY, f32::min);
            let triangles = hidden.chunks_exact(3).flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]);
            let seen = triangles.filter_map(|(a, b)| meets(middle, direction, a, b)).fold(edge, f32::min);
            // A little further out, so that the straight lines between the
            // corners cut nothing off that can be seen.
            let reach = (seen / (PI / OUTLINE_CORNERS as f32).cos()).min(edge);
            [middle[0] + cos * reach, middle[1] + sin * reach]
        })
        .collect()
}

/// The mask of an eye.  `hidden` are triangles as tangents; without any,
/// there is no mask and the answer is empty.
fn mask(kind: XrVisibilityMaskTypeKHR, hidden: &[Point], fov: Fov) -> Outcome<Mask> {
    let unknown = !(XR_VISIBILITY_MASK_TYPE_HIDDEN_TRIANGLE_MESH_KHR..=XR_VISIBILITY_MASK_TYPE_LINE_LOOP_KHR).contains(&kind);
    if unknown {
        return Err(Failure::invalid(format!("there is no visibility mask {kind}")));
    }
    if hidden.len() < 3 {
        return Ok(Mask::default());
    }
    Ok(match kind {
        XR_VISIBILITY_MASK_TYPE_HIDDEN_TRIANGLE_MESH_KHR => hidden_mesh(hidden),
        XR_VISIBILITY_MASK_TYPE_LINE_LOOP_KHR => {
            let points = outline(hidden, fov);
            Mask { indices: (0..points.len() as u32).collect(), vertices: vertices(&points) }
        }
        _ => {
            // A fan around the middle.
            let mut points = outline(hidden, fov);
            let count = points.len() as u32;
            points.push([(fov.left + fov.right) / 2.0, (fov.up + fov.down) / 2.0]);
            let indices = (0..count).flat_map(|i| [count, i, (i + 1) % count]).collect();
            Mask { vertices: vertices(&points), indices }
        }
    })
}

/// `xrGetVisibilityMaskKHR`
pub unsafe extern "system" fn visibility_mask(
    session: XrSession,
    kind: XrViewConfigurationType,
    view: u32,
    mask_type: XrVisibilityMaskTypeKHR,
    answer: *mut XrVisibilityMaskKHR,
) -> XrResult {
    guard("xrGetVisibilityMaskKHR", || {
        let session = session.get()?;
        session.instance.need(Extension::VisibilityMask)?;
        // SAFETY: the program passes pointers as the specification says.
        let answer = unsafe { output(answer, "xrGetVisibilityMaskKHR", "visibilityMask") }?;
        check_stereo(kind)?;
        let eye = match view {
            0 => Eye::Left,
            1 => Eye::Right,
            other => return Err(Failure::invalid(format!("there are 2 views, and none with index {other}"))),
        };
        let code = session.code()?;
        let setup = session.views()?;
        let display = session.instance.display().ok_or_else(|| Failure::new(XrResult::ERROR_RUNTIME_FAILURE, "the headset is gone"))?;
        let fov = setup.fov[eye.index()];
        // From places in the picture to tangents.
        let hidden: Vec<Point> =
            setup.hidden_area(&display.geometry, eye).iter().map(|[u, v]| [fov.left + u * fov.width(), fov.up - v * fov.height()]).collect();
        let mask = mask(mask_type, &hidden, fov)?;
        let (vertex_room, index_room) = (answer.vertex_capacity_input, answer.index_capacity_input);
        answer.vertex_count_output = mask.vertices.len() as u32;
        answer.index_count_output = mask.indices.len() as u32;
        if vertex_room == 0 && index_room == 0 {
            return Ok(code);
        }
        if vertex_room < answer.vertex_count_output || index_room < answer.index_count_output {
            let text = format!(
                "there is room for {vertex_room} vertices and {index_room} indices; {} and {} are needed",
                answer.vertex_count_output, answer.index_count_output
            );
            return Err(Failure::new(XrResult::ERROR_SIZE_INSUFFICIENT, text));
        }
        if mask.vertices.is_empty() {
            return Ok(code);
        }
        if answer.vertices.is_null() || answer.indices.is_null() {
            return Err(Failure::invalid("the room for vertices or indices is null"));
        }
        // SAFETY: neither is null, and the program says how much room there
        // is.
        unsafe {
            std::ptr::copy_nonoverlapping(mask.vertices.as_ptr(), answer.vertices, mask.vertices.len());
            std::ptr::copy_nonoverlapping(mask.indices.as_ptr(), answer.indices, mask.indices.len());
        }
        Ok(code)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOV: Fov = Fov { left: -1.2, right: 1.0, up: 1.1, down: -1.1 };

    /// The four corners of the view, cut off by triangles; one of them
    /// clockwise.
    fn hidden() -> Vec<Point> {
        let Fov { left: l, right: r, up: u, down: d } = FOV;
        let s = 0.5;
        [[[l, u], [l, u - s], [l + s, u]], [[r, u], [r, u - s], [r - s, u]], [[l, d], [l + s, d], [l, d + s]], [[r, d], [r, d + s], [r - s, d]]]
            .concat()
    }

    fn area(mask: &Mask) -> f32 {
        let point = |i: &u32| [mask.vertices[*i as usize].x, mask.vertices[*i as usize].y];
        let areas = mask.indices.chunks_exact(3).map(|t| cross(minus(point(&t[1]), point(&t[0])), minus(point(&t[2]), point(&t[0]))) / 2.0);
        areas.inspect(|area| assert!(*area >= 0.0, "a triangle is clockwise")).sum()
    }

    #[test]
    fn hidden_and_visible_part_make_up_the_view() {
        let hidden = hidden();
        let hidden_part = area(&mask(XR_VISIBILITY_MASK_TYPE_HIDDEN_TRIANGLE_MESH_KHR, &hidden, FOV).unwrap());
        let visible_part = area(&mask(XR_VISIBILITY_MASK_TYPE_VISIBLE_TRIANGLE_MESH_KHR, &hidden, FOV).unwrap());
        assert!((hidden_part - 4.0 * 0.125).abs() < 1e-4, "{hidden_part}");
        let whole = FOV.width() * FOV.height();
        assert!((visible_part + hidden_part - whole).abs() < 0.02 * whole, "{visible_part} + {hidden_part} of {whole}");
    }

    #[test]
    fn the_outline_runs_around_the_visible_part() {
        let line = mask(XR_VISIBILITY_MASK_TYPE_LINE_LOOP_KHR, &hidden(), FOV).unwrap();
        assert_eq!((line.vertices.len(), line.indices.len()), (OUTLINE_CORNERS, OUTLINE_CORNERS));
        for v in &line.vertices {
            assert!((FOV.left - 1e-4..=FOV.right + 1e-4).contains(&v.x) && (FOV.down - 1e-4..=FOV.up + 1e-4).contains(&v.y));
            // None of them in a cut-off corner.
            let from_edge = (v.x - FOV.left).min(FOV.right - v.x) + (v.y - FOV.down).min(FOV.up - v.y);
            assert!(from_edge > 0.45, "{v:?}");
        }
    }

    #[test]
    fn without_a_hidden_area_there_is_no_mask() {
        for kind in 1..=3 {
            assert_eq!(mask(kind, &[], FOV).unwrap(), Mask::default());
        }
        assert!(mask(4, &hidden(), FOV).is_err() && mask(0, &[], FOV).is_err());
    }

    #[test]
    fn the_view_is_told_in_angles() {
        let fov = angles(Fov { left: -1.0, right: 1.0, up: 0.5, down: -0.5 });
        assert!((fov.angle_left + PI / 4.0).abs() < 1e-6 && (fov.angle_right - PI / 4.0).abs() < 1e-6);
        assert!(fov.angle_up > 0.0 && fov.angle_down < 0.0);
    }
}
