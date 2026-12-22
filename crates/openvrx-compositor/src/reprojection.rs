//! Showing an image to a head that has moved since it was drawn.
//!
//! A program draws each eye for the pose it expects the head to have when the
//! image lights up.  The compositor knows that pose better, because it looks
//! later, and turns the image by the difference.  It does that for every
//! frame, also for one that is in time, and in particular for one that is
//! shown a second time because its successor is late.
//!
//! Only rotation can be undone without knowing how far away things are, and
//! rotation is what the eye notices.  Per pixel the way is: from the pixel to
//! the direction it is seen in, by the rotation between the two poses to the
//! direction in the image's own view, and from there to the place in the
//! image.  `shaders/layers.hlsl` does the same on the graphics card.

use glam::{Mat3, Vec3};
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;

/// The rotation from directions of an eye at `now` to directions of the eye
/// an image was drawn for.
pub fn turn(drawn_for: &Placement, now: &Placement) -> Mat3 {
    Mat3::from_quat((drawn_for.rotation().inverse() * now.rotation()).normalize())
}

/// Direction in which an eye sees the point `uv` (0..1, from the upper left)
/// of its view.  Not normalized: its z is -1.
pub fn direction(fov: Fov, uv: [f32; 2]) -> Vec3 {
    Vec3::new(fov.left + fov.width() * uv[0], fov.up - fov.height() * uv[1], -1.0)
}

/// Where the point `uv` of an eye's view is in an image that was drawn with
/// the view `image_fov`.  `None` when the image doesn't reach that far.
pub fn source(turn: &Mat3, eye_fov: Fov, image_fov: Fov, uv: [f32; 2]) -> Option<[f32; 2]> {
    image_fov.project(*turn * direction(eye_fov, uv)).filter(|p| p.iter().all(|c| (0.0..=1.0).contains(c)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    const FOV: Fov = Fov { left: -1.39, right: 1.25, up: 1.47, down: -1.46 };

    fn facing(yaw: f32, pitch: f32) -> Placement {
        Placement::new(Vec3::new(0.3, 1.7, -2.0), Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch))
    }

    #[test]
    fn a_head_that_kept_still_sees_the_image_as_it_is() {
        let turn = turn(&facing(0.4, -0.2), &facing(0.4, -0.2));
        for uv in [[0.5, 0.5], [0.1, 0.9], [0.999, 0.001]] {
            let found = source(&turn, FOV, FOV, uv).unwrap();
            assert!((found[0] - uv[0]).abs() < 1e-5 && (found[1] - uv[1]).abs() < 1e-5, "{uv:?} {found:?}");
        }
    }

    #[test]
    fn turning_left_moves_the_image_to_the_right() {
        // One degree to the left: what was straight ahead is now one degree
        // to the right, so the point there shows the middle of the image.
        let angle = 1f32.to_radians();
        let turn = turn(&facing(0.0, 0.0), &facing(angle, 0.0));
        let ahead = [-FOV.left / FOV.width(), FOV.up / FOV.height()];
        let right = [(angle.tan() - FOV.left) / FOV.width(), ahead[1]];
        let found = source(&turn, FOV, FOV, right).unwrap();
        assert!((found[0] - ahead[0]).abs() < 1e-5 && (found[1] - ahead[1]).abs() < 1e-5, "{found:?}");
        // At the left edge the image has nothing to show any more.
        assert!(source(&turn, FOV, FOV, [0.001, 0.5]).is_none());
    }

    #[test]
    fn looking_up_moves_the_image_down() {
        let angle = 2f32.to_radians();
        let turn = turn(&facing(1.0, 0.0), &facing(1.0, angle));
        let below = [-FOV.left / FOV.width(), (FOV.up + angle.tan()) / FOV.height()];
        let found = source(&turn, FOV, FOV, below).unwrap();
        assert!((found[1] - FOV.up / FOV.height()).abs() < 1e-5, "{found:?}");
    }

    #[test]
    fn what_is_behind_the_image_is_not_in_it() {
        let turn = turn(&facing(0.0, 0.0), &facing(3.0, 0.0));
        assert!(source(&turn, FOV, FOV, [0.5, 0.5]).is_none());
    }

    #[test]
    fn a_narrower_image_keeps_its_place() {
        let turn = turn(&facing(0.0, 0.0), &facing(0.0, 0.0));
        let half = FOV.narrowed(0.5);
        // The edge of the narrow image, seen in the full view.
        let edge = [(half.right - FOV.left) / FOV.width(), 0.5];
        let inside = source(&turn, FOV, half, [edge[0] - 0.001, edge[1]]).unwrap();
        assert!(inside[0] > 0.99);
        assert!(source(&turn, FOV, half, [edge[0] + 0.001, edge[1]]).is_none());
    }
}
