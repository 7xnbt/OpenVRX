//! How a camera's lens puts what it sees onto its picture.
//!
//! The cameras on headsets have fisheye lenses: shown as it is, their
//! picture bends every straight line and makes things at its edge too small.
//! With a [`Lens`] each direction can be looked up in the picture instead, so
//! that lines are straight and angles are the real ones.

use glam::Vec3;

use crate::display::Fov;

/// The farthest direction from the middle, in radians, at which the lens
/// descriptions of drivers mean anything (a tangent of 4).
const FARTHEST: f32 = 1.325_817_7;
/// The widest a flat picture goes to each side, as a tangent.  Farther out
/// a flat picture of a fisheye lens is mostly stretched corners.
const FLAT_SIDE: f32 = 1.3;

/// How far from the middle of the picture a direction lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bend {
    /// By the tangent of its angle: straight lines are straight already.
    Straight,
    /// By its angle `t`, corrected: `t (1 + a t² + b t⁴ + c t⁶ + d t⁸)`.
    Fisheye([f32; 4]),
}

/// The lens of one camera.  Positions are parts of the camera's own picture:
/// 0, 0 is its upper left corner, 1, 1 its lower right one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// Focal length, as a part of the picture's width and of its height.
    pub focal: [f32; 2],
    /// Where the camera looks straight ahead.
    pub center: [f32; 2],
    /// What the lens does to directions farther out.
    pub bend: Bend,
}

impl Lens {
    /// From a focal length and a centre in pixels of a picture of this size.
    /// `None` for numbers that no lens has.
    pub fn from_pixels(focal: [f32; 2], center: [f32; 2], size: [u32; 2], bend: Bend) -> Option<Self> {
        let [width, height] = size.map(|s| s as f32);
        let lens = Self { focal: [focal[0] / width, focal[1] / height], center: [center[0] / width, center[1] / height], bend };
        lens.usable().then_some(lens)
    }

    /// A lens without distortion that sees exactly `fov`.
    pub fn from_fov(fov: Fov) -> Option<Self> {
        let (width, height) = (fov.right - fov.left, fov.up - fov.down);
        let lens = Self { focal: [1.0 / width, 1.0 / height], center: [-fov.left / width, fov.up / height], bend: Bend::Straight };
        lens.usable().then_some(lens)
    }

    /// The numbers can be calculated with, and the middle isn't far outside
    /// of the picture.
    fn usable(&self) -> bool {
        let numbers = match self.bend {
            Bend::Straight => [0.0; 4],
            Bend::Fisheye(numbers) => numbers,
        };
        self.focal.iter().all(|f| f.is_finite() && (0.02..50.0).contains(f))
            && self.center.iter().all(|c| c.is_finite() && (-1.0..=2.0).contains(c))
            && numbers.iter().all(|n| n.is_finite() && n.abs() < 100.0)
    }

    /// How far from the middle a direction at `angle` radians lands, in
    /// focal lengths.
    pub fn radius(&self, angle: f32) -> f32 {
        match self.bend {
            Bend::Straight => angle.tan(),
            Bend::Fisheye([a, b, c, d]) => {
                let t = angle * angle;
                angle * (1.0 + t * (a + t * (b + t * (c + t * d))))
            }
        }
    }

    /// The angle in radians up to which the description holds: beyond it the
    /// picture would fold back over itself.
    pub fn limit(&self) -> f32 {
        const STEPS: usize = 64;
        let at = |step: usize| FARTHEST * step as f32 / STEPS as f32;
        let mut last = 0.0;
        for step in 1..=STEPS {
            let radius = self.radius(at(step));
            if radius <= last {
                return at(step - 1);
            }
            last = radius;
        }
        FARTHEST
    }

    /// Where a direction (x right, y up, looking along -z) lands in the
    /// picture.  Outside of 0 to 1 the camera doesn't see it; `None` is
    /// beyond what the lens is known for.
    pub fn project(&self, direction: Vec3) -> Option<[f32; 2]> {
        self.project_within(direction, self.limit())
    }

    /// The same for many directions: `limit` is what [`Lens::limit`] says,
    /// which takes much longer to find out than all the rest.
    pub fn project_within(&self, direction: Vec3, limit: f32) -> Option<[f32; 2]> {
        let aside = direction.truncate().length();
        let angle = aside.atan2(-direction.z);
        if !angle.is_finite() || angle > limit {
            return None;
        }
        // Close to the middle the radius is the angle, which is the tangent.
        let scale = if aside > 1e-6 { self.radius(angle) / aside } else { 1.0 / (-direction.z).max(1e-6) };
        Some([self.center[0] + self.focal[0] * scale * direction.x, self.center[1] - self.focal[1] * scale * direction.y])
    }

    /// The direction, as long as one, that lands at this place of the
    /// picture: [`Lens::project`] the other way round.  `None` beyond what the
    /// lens is known for.
    pub fn direction(&self, at: [f32; 2]) -> Option<Vec3> {
        let across = (at[0] - self.center[0]) / self.focal[0];
        let up = (self.center[1] - at[1]) / self.focal[1];
        let radius = across.hypot(up);
        let (mut low, mut high) = (0.0, self.limit());
        if !radius.is_finite() || radius > self.radius(high) {
            return None;
        }
        // The radius only grows up to there.
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if self.radius(middle) < radius {
                low = middle;
            } else {
                high = middle;
            }
        }
        let (sin, cos) = low.sin_cos();
        let aside = if radius > 1e-6 { sin / radius } else { 1.0 };
        Some(Vec3::new(across * aside, up * aside, -cos).normalize())
    }

    /// The largest part a flat picture can show of what the camera sees,
    /// without empty corners and without going so far out that they are
    /// mostly stretched.
    pub fn flat_view(&self) -> Fov {
        // `spare`: how far outside still counts, for rounding.
        let seen = |x: f32, y: f32, spare: f32| {
            self.project(Vec3::new(x, y, -1.0)).is_some_and(|at| at.iter().all(|v| (-spare..=1.0 + spare).contains(v)))
        };
        // How far the picture goes along one axis, by halving.
        let reach = |x: f32, y: f32| {
            let (mut inside, mut outside) = (0.0f32, FLAT_SIDE);
            if seen(x * outside, y * outside, 0.0) {
                return outside;
            }
            for _ in 0..24 {
                let middle = (inside + outside) / 2.0;
                if seen(x * middle, y * middle, 0.0) {
                    inside = middle;
                } else {
                    outside = middle;
                }
            }
            inside
        };
        let mut fov = Fov { left: -reach(-1.0, 0.0), right: reach(1.0, 0.0), up: reach(0.0, 1.0), down: -reach(0.0, -1.0) };
        let corners = |f: &Fov| [f.left, f.right].iter().all(|x| [f.up, f.down].iter().all(|y| seen(*x, *y, 1e-4)));
        for _ in 0..60 {
            if corners(&fov) {
                break;
            }
            fov = Fov { left: fov.left * 0.97, right: fov.right * 0.97, up: fov.up * 0.97, down: fov.down * 0.97 };
        }
        fov
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up camera like those of headsets: 960 by 960 pixels, 420 of
    /// them to a radian, and a correction that isn't small.
    fn fisheye() -> Lens {
        Lens::from_pixels([420.0, 420.0], [470.0, 490.0], [960, 960], Bend::Fisheye([0.2, 0.03, -0.2, 0.08])).unwrap()
    }

    #[test]
    fn a_lens_without_distortion_sees_its_view() {
        let fov = Fov { left: -1.0, right: 0.5, up: 0.75, down: -1.25 };
        let lens = Lens::from_fov(fov).unwrap();
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        assert!(near(lens.project(Vec3::new(-1.0, 0.75, -1.0)).unwrap(), [0.0, 0.0]), "upper left");
        assert!(near(lens.project(Vec3::new(1.0, -2.5, -2.0)).unwrap(), [1.0, 1.0]), "lower right");
        let seen = lens.flat_view();
        assert!((seen.left + 1.0).abs() < 1e-3 && (seen.right - 0.5).abs() < 1e-3 && (seen.down + 1.25).abs() < 1e-3, "{seen:?}");
    }

    #[test]
    fn a_fisheye_lens_goes_by_the_angle() {
        let lens = Lens { bend: Bend::Fisheye([0.0; 4]), ..fisheye() };
        let straight = lens.project(Vec3::NEG_Z).unwrap();
        assert!((straight[0] * 960.0 - 470.0).abs() < 1e-3 && (straight[1] * 960.0 - 490.0).abs() < 1e-3);
        for degrees in [10.0f32, 30.0, 60.0] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let right = lens.project(Vec3::new(sin, 0.0, -cos)).unwrap();
            assert!((right[0] * 960.0 - 470.0 - 420.0 * degrees.to_radians()).abs() < 1e-2, "{degrees} degrees");
            let up = lens.project(Vec3::new(0.0, sin, -cos)).unwrap();
            assert!((490.0 - up[1] * 960.0 - 420.0 * degrees.to_radians()).abs() < 1e-2, "up is up");
        }
        assert_eq!(lens.project(Vec3::Z), None, "nothing behind it");
        assert_eq!(lens.project(Vec3::new(f32::NAN, 0.0, -1.0)), None);
    }

    #[test]
    fn a_place_in_the_picture_has_a_direction() {
        for lens in [fisheye(), Lens { bend: Bend::Straight, ..fisheye() }] {
            for (x, y) in [(0.49, 0.51), (0.2, 0.3), (0.9, 0.1), (0.5, 0.95)] {
                let direction = lens.direction([x, y]).expect("the lens is known there");
                let back = lens.project(direction).unwrap();
                assert!((back[0] - x).abs() < 1e-4 && (back[1] - y).abs() < 1e-4, "{x} {y}: {back:?}");
                assert!((direction.length() - 1.0).abs() < 1e-5);
            }
        }
        assert_eq!(fisheye().direction([9.0, 0.5]), None, "far outside");
        assert_eq!(fisheye().direction([f32::NAN, 0.5]), None);
    }

    #[test]
    fn a_picture_never_folds_back() {
        let lens = Lens { bend: Bend::Fisheye([-0.5, 0.0, 0.0, 0.0]), ..fisheye() };
        // t - t³ / 2 is largest at the root of two thirds.
        assert!((lens.limit() - (2.0f32 / 3.0).sqrt()).abs() < 0.03, "{}", lens.limit());
        assert_eq!(lens.project(Vec3::new(1.5, 0.0, -1.0)), None);
        assert_eq!(fisheye().limit(), FARTHEST);
    }

    #[test]
    fn a_flat_picture_has_no_empty_corners_and_isnt_endless() {
        let fov = fisheye().flat_view();
        assert!(fov.right > 1.0 && fov.right <= FLAT_SIDE && fov.left < -1.0, "{fov:?}");
        for x in [fov.left, fov.right] {
            for y in [fov.up, fov.down] {
                let at = fisheye().project(Vec3::new(x, y, -1.0)).unwrap();
                assert!(at.iter().all(|v| (-0.001..=1.001).contains(v)), "{at:?}");
            }
        }
    }

    #[test]
    fn numbers_that_no_lens_has_are_refused() {
        let made = |focal, center| Lens::from_pixels(focal, center, [960, 960], Bend::Straight);
        assert!(made([0.0, 420.0], [480.0, 480.0]).is_none(), "the lighthouse driver's answer for the raw picture");
        assert!(made([420.0, f32::NAN], [480.0, 480.0]).is_none());
        assert!(made([420.0, 420.0], [48000.0, 480.0]).is_none());
        assert!(Lens::from_pixels([1.0; 2], [1.0; 2], [0, 0], Bend::Straight).is_none());
        assert!(Lens::from_fov(Fov { left: 1.0, right: 1.0, up: 1.0, down: -1.0 }).is_none());
    }
}
