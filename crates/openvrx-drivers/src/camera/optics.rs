//! What drivers say about the lenses of their cameras.
//!
//! The `lighthouse` driver only gives the numbers of its lenses for the
//! pictures *it* would make without distortion, in the pixels of those, and
//! the kind of lens along with them.  Its projection for the pictures as they
//! come is that of a lens without distortion that sees the whole frame of
//! both cameras, which is wrong by a factor of two for one of them: such
//! answers are recognised by their pixels, which aren't square.
//!
//! Drivers may also have a function that says where the picture without
//! distortion is in the one that comes.  What was made of their numbers is
//! compared with it, and the log says how well the two agree.

use glam::{Affine3A, Mat3A, Vec3A};
use openvrx_core::camera::{Bend, FrameLayout, Lens};
use openvrx_core::display::Fov;
use openvrx_core::properties::{tag, PropertyStore};

use crate::openvr::driver_side::{call, CameraVtable};
use crate::openvr::Pointer;

/// `Prop_CameraToHeadTransform_Matrix34`.
const TO_HEAD: u32 = 2016;
/// `Prop_CameraToHeadTransforms_Matrix34_Array`.
const TO_HEADS: u32 = 2055;

/// `EVRTrackedCameraFrameType`: the pictures as they come.
const DISTORTED: i32 = 0;
/// Without distortion, as large as the pictures that come.
const UNDISTORTED: i32 = 1;
/// Without distortion, with everything the camera sees.
const MAXIMUM_UNDISTORTED: i32 = 2;

/// By how much the pixels of a camera may differ from squares.
const SQUARE: std::ops::Range<f32> = 0.8..1.25;
/// The `lighthouse` driver's undistorted pictures show things this much
/// smaller than the raw ones do in their middle.
const SMALLER: f32 = 0.7;

/// What each camera's lens does.  `size`: a whole picture, in pixels.
///
/// # Safety
/// The component must be alive.
pub(super) unsafe fn lenses(camera: Pointer<CameraVtable>, size: [u32; 2], layout: FrameLayout) -> [Option<Lens>; 2] {
    let mut lenses = [None; 2];
    if size.contains(&0) {
        tracing::warn!(?size, "the driver doesn't say how big the camera's pictures are, so not what its lenses see either");
        return lenses;
    }
    for (index, slot) in lenses.iter_mut().enumerate().take(layout.cameras()) {
        *slot = lens(camera, index as u32, size, layout);
        match slot {
            Some(lens) => tracing::info!(camera = index, ?lens, "the camera's lens is known"),
            None => tracing::warn!(camera = index, "the driver doesn't say what the camera's lens does; its picture is shown flat, as it is"),
        }
    }
    lenses
}

/// The size of one camera's part of a frame.
fn part(size: [u32; 2], layout: FrameLayout) -> [u32; 2] {
    match layout {
        FrameLayout::Mono => size,
        FrameLayout::LeftRight => [size[0] / 2, size[1]],
        FrameLayout::TopBottom => [size[0], size[1] / 2],
    }
}

unsafe fn lens(camera: Pointer<CameraVtable>, index: u32, size: [u32; 2], layout: FrameLayout) -> Option<Lens> {
    let raw = part(size, layout);
    for frame_type in [DISTORTED, MAXIMUM_UNDISTORTED, UNDISTORTED] {
        let (mut focal, mut center, mut kind, mut numbers) = ([0f32; 2], [0f32; 2], 0i32, [0f64; 8]);
        if call!(camera, get_camera_intrinsics, index, frame_type, &mut focal, &mut center, &mut kind, &mut numbers) == 0 {
            continue;
        }
        let mut bounds = [0u32; 4];
        let [left, top, width, height] = &mut bounds;
        let bounded = call!(camera, get_camera_frame_bounds, frame_type, left, top, width, height) != 0;
        tracing::info!(index, frame_type, ?focal, ?center, kind, ?numbers, ?bounds, "the driver's numbers for the camera");
        let undistorted = (frame_type != DISTORTED && bounded).then(|| part([bounds[2], bounds[3]], layout));
        let Some(lens) = from_intrinsics(focal, center, kind, numbers, raw, undistorted) else { continue };
        match undistorted {
            Some(size) => check(camera, index, &lens, raw, size),
            None => check_shape(camera, index, &lens, raw),
        }
        return Some(lens);
    }
    let mut projection = [[0f32; 4]; 4];
    if call!(camera, get_camera_projection, index, DISTORTED, 0.1, 100.0, &mut projection) == 0 {
        return None;
    }
    tracing::info!(index, ?projection, "the driver's projection for the camera");
    from_projection(&projection).and_then(Lens::from_fov).filter(|lens| square(lens, raw))
}

/// Whether the picture's pixels are squares, as those of every camera.
fn square(lens: &Lens, size: [u32; 2]) -> bool {
    let shape = (lens.focal[0] * size[0] as f32) / (lens.focal[1] * size[1] as f32);
    SQUARE.contains(&shape)
}

/// The lens from its focal length and centre in pixels.  `undistorted`: the
/// size of the camera's picture without distortion, if the centre is one in
/// that, which has the raw picture in its middle.
fn from_intrinsics(
    focal: [f32; 2],
    center: [f32; 2],
    kind: i32,
    numbers: [f64; 8],
    raw: [u32; 2],
    undistorted: Option<[u32; 2]>,
) -> Option<Lens> {
    let bend = match kind {
        0 => Bend::Straight,
        // `VRDistortionFunctionType_FTheta` and `..._Extended_FTheta`: by the
        // angle, corrected.  Without numbers it is the angle itself.
        1 | 2 => Bend::Fisheye([0, 1, 2, 3].map(|i| numbers[i] as f32)),
        other => {
            tracing::warn!(kind = other, "OpenVRX doesn't know this kind of lens");
            return None;
        }
    };
    let around = undistorted.unwrap_or(raw);
    let center = [0, 1].map(|i| center[i] - (around[i] as f32 - raw[i] as f32) / 2.0);
    Lens::from_pixels(focal, center, raw, bend).filter(|lens| square(lens, raw))
}

/// Compare the lens with the driver's own function for pictures as they come.
/// How large the picture without distortion would be isn't known, but in it
/// straight lines are straight: only a lens that is right makes places that are
/// evenly spread there evenly spread as tangents.
unsafe fn check_shape(camera: Pointer<CameraVtable>, index: u32, lens: &Lens, raw: [u32; 2]) {
    let mut places = Vec::new();
    for (u, v) in (1..10).flat_map(|x| (1..10).map(move |y| (x as f32 / 10.0, y as f32 / 10.0))) {
        let (mut x, mut y) = (0f32, 0f32);
        if call!(camera, get_camera_distortion, index, u, v, &mut x, &mut y) != 0 && x.is_finite() && y.is_finite() {
            places.push(([u, v], [x, y]));
        }
    }
    let plain = Lens { bend: Bend::Fisheye([0.0; 4]), ..*lens };
    match (unevenness(lens, &places, raw), unevenness(&plain, &places, raw)) {
        (None, _) => tracing::info!(index, answers = places.len(), "the driver can't be asked where its lens puts things"),
        (Some(pixels), plain) if pixels < 3.0 => {
            tracing::info!(index, pixels, without_numbers = ?plain, "the lens agrees with the driver's own function");
        }
        (Some(pixels), plain) => {
            tracing::warn!(index, pixels, without_numbers = ?plain, places = ?places.iter().step_by(20).collect::<Vec<_>>(), "the lens doesn't agree with the driver's own function");
        }
    }
}

/// How far (pixels of the raw picture, the middle of all) places are from
/// where they would be if the lens were right.  Each is where something is
/// without distortion, and where the driver says it is with it.  `None` if
/// there are too few.
fn unevenness(lens: &Lens, places: &[([f32; 2], [f32; 2])], raw: [u32; 2]) -> Option<f32> {
    let inside = places.iter().filter(|(_, at)| at.iter().all(|v| (0.0..=1.0).contains(v)));
    // Tangents beyond two are mostly stretched corners.
    let known: Vec<_> = inside
        .filter_map(|(flat, at)| Some((flat, at, lens.direction(*at).filter(|ray| ray.z < -0.45)?)))
        .collect();
    if known.len() < 12 {
        return None;
    }
    // A straight line for each axis from the places to the tangents.
    let lines = [0, 1].map(|axis| {
        let points = || known.iter().map(move |(flat, _, ray)| (f64::from(flat[axis]), f64::from(ray[axis] / -ray.z)));
        let count = known.len() as f64;
        let (sum_a, sum_b) = points().fold((0.0, 0.0), |sums, (a, b)| (sums.0 + a, sums.1 + b));
        let (mean_a, mean_b) = (sum_a / count, sum_b / count);
        let (across, along) = points().fold((0.0, 0.0), |s, (a, b)| (s.0 + (a - mean_a) * (b - mean_b), s.1 + (a - mean_a).powi(2)));
        let slope = across / along.max(1e-12);
        (slope, mean_b - slope * mean_a)
    });
    let mut off: Vec<f32> = known
        .iter()
        .filter_map(|(flat, at, _)| {
            let [x, y] = [0, 1].map(|axis| (lines[axis].0 * f64::from(flat[axis]) + lines[axis].1) as f32);
            let ours = lens.project(glam::Vec3::new(x, y, -1.0))?;
            Some(((ours[0] - at[0]) * raw[0] as f32).hypot((ours[1] - at[1]) * raw[1] as f32))
        })
        .collect();
    let middle = off.len() / 2;
    (off.len() >= 12).then(|| *off.select_nth_unstable_by(middle, f32::total_cmp).1)
}

/// Compare the lens with the driver's own function for it, and note how far
/// they are apart, in pixels of the raw picture.
unsafe fn check(camera: Pointer<CameraVtable>, index: u32, lens: &Lens, raw: [u32; 2], undistorted: [u32; 2]) {
    let mut farthest = None;
    for (u, v) in [(0.5, 0.5), (0.3, 0.5), (0.7, 0.4), (0.4, 0.8), (0.25, 0.25)] {
        let (mut x, mut y) = (0f32, 0f32);
        if call!(camera, get_camera_distortion, index, u, v, &mut x, &mut y) == 0 {
            continue;
        }
        // The middles of both pictures are at the same place.
        let ray = |at: f32, axis: usize| {
            let from_center = (at - 0.5) * undistorted[axis] as f32 - (lens.center[axis] - 0.5) * raw[axis] as f32;
            from_center / (lens.focal[axis] * raw[axis] as f32 * SMALLER)
        };
        let Some(ours) = lens.project(glam::Vec3::new(ray(u, 0), -ray(v, 1), -1.0)) else { continue };
        let apart = ((ours[0] - x) * raw[0] as f32).hypot((ours[1] - y) * raw[1] as f32);
        farthest = Some(farthest.map_or(apart, |farthest: f32| farthest.max(apart)));
    }
    match farthest {
        None => tracing::info!(index, "the driver can't be asked where its lens puts things"),
        Some(pixels) if pixels < 3.0 => tracing::info!(index, pixels, "the lens agrees with the driver's own function"),
        Some(pixels) => tracing::warn!(index, pixels, "the lens doesn't agree with the driver's own function"),
    }
}

/// The view of a camera from an OpenVR projection matrix (rows), whose y
/// points down as in `IVRSystem::GetProjectionRaw`.
fn from_projection(m: &[[f32; 4]; 4]) -> Option<Fov> {
    if m[0][0] == 0.0 || m[1][1] == 0.0 {
        return None;
    }
    let (left, right) = ((m[0][2] - 1.0) / m[0][0], (m[0][2] + 1.0) / m[0][0]);
    let (top, bottom) = ((m[1][2] - 1.0) / m[1][1], (m[1][2] + 1.0) / m[1][1]);
    let fov = Fov { left, right, up: -top, down: -bottom };
    let usable = [left, right, top, bottom].iter().all(|v| v.is_finite() && v.abs() < 20.0) && fov.left < fov.right && fov.down < fov.up;
    usable.then_some(fov)
}

/// Where the cameras are on the headset.
pub(super) fn to_head(properties: &PropertyStore) -> [Option<Affine3A>; 2] {
    let matrices: Vec<[[f32; 4]; 3]> = match properties.get(TO_HEADS) {
        Some(value) if value.tag == tag::MATRIX34 && !value.data.is_empty() && value.data.len() % 48 == 0 => value
            .data
            .chunks_exact(48)
            .map(|chunk| {
                let number = |i: usize| f32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap_or_default());
                std::array::from_fn(|row| std::array::from_fn(|column| number(row * 4 + column)))
            })
            .collect(),
        _ => properties.get(TO_HEAD).and_then(|value| value.as_matrix34()).into_iter().collect(),
    };
    [matrices.first().and_then(placed), matrices.get(1).and_then(placed)]
}

/// A camera's place from the rows of its matrix.  `None` if that is no
/// place, as when a driver left it empty.
fn placed(m: &[[f32; 4]; 3]) -> Option<Affine3A> {
    let column = |i: usize| Vec3A::new(m[0][i], m[1][i], m[2][i]);
    let turn = Mat3A::from_cols(column(0), column(1), column(2));
    let place = Affine3A { matrix3: turn, translation: column(3) };
    if !place.is_finite() || !(0.9..1.1).contains(&turn.determinant()) {
        return None;
    }
    if turn.z_axis.z >= 0.0 {
        return Some(place);
    }
    // A headset's camera looks away from the face.  This one is described
    // the way image processing does it: y down, looking along +z.
    tracing::info!("the camera's place on the headset is given for a camera that looks along +z; it is turned over");
    Some(place * Affine3A::from_rotation_x(std::f32::consts::PI))
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use openvrx_core::properties::PropertyValue;

    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn the_lens_comes_from_the_intrinsics() {
        let lens = from_intrinsics([100.0, 100.0], [50.0, 40.0], 0, [0.0; 8], [100, 100], None).unwrap();
        assert_eq!(lens, Lens { focal: [1.0, 1.0], center: [0.5, 0.4], bend: Bend::Straight });
        assert!(from_intrinsics([0.0, 0.0], [0.0, 0.0], 2, [0.1; 8], [100, 100], None).is_none(), "lighthouse for the raw pictures");
        assert!(from_intrinsics([100.0, 100.0], [50.0, 40.0], 9, [0.0; 8], [100, 100], None).is_none(), "an unknown kind");
        assert!(from_intrinsics([100.0, 200.0], [50.0, 50.0], 0, [0.0; 8], [100, 100], None).is_none(), "pixels are square");
    }

    /// Numbers like those of headsets with Windows Mixed Reality.
    const NUMBERS: [f64; 8] = [0.19, 0.023, -0.19, 0.07, 0.0, 0.0, 0.0, 0.0];

    fn of_kind_1(numbers: [f64; 8]) -> Lens {
        from_intrinsics([269.0, 269.4], [321.0, 233.0], 1, numbers, [640, 480], None).unwrap()
    }

    #[test]
    fn the_numbers_of_an_f_theta_lens_count() {
        let (lens, plain) = (of_kind_1(NUMBERS), of_kind_1([0.0; 8]));
        assert_eq!(plain.bend, Bend::Fisheye([0.0; 4]), "without numbers it goes by the angle alone");
        for (degrees, percent) in [(10.0f32, 0.6), (34.0, 6.3), (57.0, 9.35)] {
            let angle = degrees.to_radians();
            let t = f64::from(angle * angle);
            let right = f64::from(angle) * (1.0 + 0.19 * t + 0.023 * t.powi(2) - 0.19 * t.powi(3) + 0.07 * t.powi(4));
            let at = lens.project(Vec3::new(angle.sin(), 0.0, -angle.cos())).unwrap();
            assert!((f64::from(at[0]) * 640.0 - 321.0 - 269.0 * right).abs() < 0.02, "{degrees} degrees: {at:?}");
            let farther = (lens.radius(angle) / plain.radius(angle) - 1.0) * 100.0;
            assert!((farther - percent).abs() < 0.3, "{degrees} degrees: {farther} %");
        }
    }

    #[test]
    fn a_lens_is_told_from_a_wrong_one_by_the_drivers_function() {
        let (lens, plain) = (of_kind_1(NUMBERS), of_kind_1([0.0; 8]));
        // A picture without distortion that sees 1.4 to each side, a little
        // off the middle.
        let places: Vec<_> = (1..10)
            .flat_map(|x| (1..10).map(move |y| [x as f32 / 10.0, y as f32 / 10.0]))
            .filter_map(|[u, v]| Some(([u, v], lens.project(Vec3::new(u * 2.8 - 1.43, 1.0 - v * 2.1, -1.0))?)))
            .collect();
        let off = |lens| unevenness(lens, &places, [640, 480]).unwrap();
        assert!(off(&lens) < 0.05, "{}", off(&lens));
        assert!(off(&plain) > 3.0, "{}", off(&plain));
        assert_eq!(unevenness(&lens, &places[..5], [640, 480]), None, "too few to say");
        assert_eq!(unevenness(&lens, &[([0.5, 0.5], [f32::NAN; 2]); 40], [640, 480]), None);
    }

    #[test]
    fn a_center_in_the_larger_picture_is_moved_into_the_raw_one() {
        // Twice as large each way: the raw picture begins at 300, 200.
        let numbers = [0.1, 0.2, -0.3, 0.4, 0.0, 0.0, 0.0, 0.0];
        let lens = from_intrinsics([280.0, 280.0], [610.0, 420.0], 2, numbers, [600, 400], Some([1200, 800])).unwrap();
        assert!(near(lens.center[0] * 600.0, 310.0) && near(lens.center[1] * 400.0, 220.0), "{lens:?}");
        assert_eq!(lens.bend, Bend::Fisheye([0.1, 0.2, -0.3, 0.4]));
    }

    #[test]
    fn a_projection_for_both_cameras_together_isnt_one_for_either() {
        // left -1, right 1, top -1 (up), bottom 0.5 (down) in OpenVR's terms.
        let m = [[1.0, 0.0, 0.0, 0.0], [0.0, 2.0 / 1.5, -0.5 / 1.5, 0.0], [0.0; 4], [0.0; 4]];
        let fov = from_projection(&m).unwrap();
        assert!(near(fov.left, -1.0) && near(fov.right, 1.0) && near(fov.up, 1.0) && near(fov.down, -0.5), "{fov:?}");
        let lens = Lens::from_fov(fov).unwrap();
        assert!(square(&lens, [400, 300]));
        assert!(!square(&lens, [200, 300]), "that would show everything stretched");
    }

    #[test]
    fn the_cameras_are_placed_on_the_head() {
        let mut properties = PropertyStore::default();
        let shifted = |x: f32| [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -0.1]];
        properties.set(TO_HEAD, PropertyValue::matrix34(shifted(0.0)));
        assert_eq!(to_head(&properties)[0].unwrap().translation, Vec3A::new(0.0, 0.0, -0.1));
        let both: Vec<u8> = [shifted(-0.03), shifted(0.03)].iter().flatten().flatten().flat_map(|v| v.to_le_bytes()).collect();
        properties.set(TO_HEADS, PropertyValue::raw(tag::MATRIX34, both));
        let [left, right] = to_head(&properties);
        assert_eq!((left.unwrap().translation.x, right.unwrap().translation.x), (-0.03, 0.03));
    }

    #[test]
    fn a_camera_never_looks_into_the_face() {
        let backwards = [[1.0, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, -1.0, -0.1]];
        let ahead = placed(&backwards).unwrap().transform_vector3(Vec3::NEG_Z);
        assert!(ahead.abs_diff_eq(Vec3::NEG_Z, 1e-5), "{ahead}");
        assert_eq!(placed(&[[0.0; 4]; 3]), None, "a driver that left it empty");
    }
}
