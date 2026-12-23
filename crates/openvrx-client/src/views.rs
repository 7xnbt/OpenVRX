//! What a program has to draw: the views through the lenses and the size of
//! their images, with the program's limits applied.
//!
//! * The **field of view** limit narrows every edge of both views.  The
//!   compositor leaves the rest of the panel black.
//! * The **render scale** changes the size of the images.  A narrower view
//!   needs a smaller image for the same sharpness, so the size follows the
//!   field of view as well; that is where the performance comes from.
//! * The **world scale** changes how far apart the program is told the eyes
//!   are (see [`crate::space`]).

use glam::Vec3;
use openvrx_core::display::{DisplayGeometry, Eye, Fov};
use openvrx_ipc::session::SwapchainRequest;
use openvrx_ipc::shared::{ImageRef, Layer, LayerView, Placement, SharedLimits, LAYER_PROJECTION};

use crate::mask;
use crate::space::TrackingSpace;

/// The two views to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewSetup {
    /// The view of each eye.
    pub fov: [Fov; 2],
    /// The view each eye could show, without the limit.
    pub lens_fov: [Fov; 2],
    /// Where the eyes the program draws with really are in the head.  They
    /// look straight ahead if the headset wants that, even when its panels
    /// don't: see [`DisplayGeometry::camera`].
    pub eye_to_head: [Placement; 2],
    /// Size each eye's image should have.
    pub render_size: [u32; 2],
    /// The world scale: how large the world is, see
    /// [`crate::space::movement_scale`].
    pub world_scale: f32,
}

fn limit(value: f32, range: std::ops::RangeInclusive<f32>) -> f32 {
    if value.is_finite() && value > 0.0 {
        value.clamp(*range.start(), *range.end())
    } else {
        1.0
    }
}

impl ViewSetup {
    /// For a display and the limits in force.
    pub fn new(display: &DisplayGeometry, limits: &SharedLimits) -> Self {
        let fraction = limit(limits.field_of_view, 0.3..=1.0);
        let scale = limit(limits.render_scale, 0.1..=3.0);
        let cameras = [0, 1].map(|eye| display.camera(eye));
        let lens_fov = cameras.map(|camera| camera.fov);
        let fov = lens_fov.map(|f| f.narrowed(fraction));
        // The same size for both eyes: the larger share of the two.
        let share = |size: fn(Fov) -> f32| (size(fov[0]) / size(lens_fov[0])).max(size(fov[1]) / size(lens_fov[1]));
        let pixels = |full: u32, share: f32| {
            let pixels = (f64::from(full) * f64::from(scale) * f64::from(share) / 2.0).round() as u32 * 2;
            pixels.clamp(16, 16384)
        };
        let [width, height] = display.recommended_size;
        Self {
            fov,
            lens_fov,
            eye_to_head: cameras.map(|camera| Placement::from_rows(&camera.eye_to_head)),
            render_size: [pixels(width, share(Fov::width)), pixels(height, share(Fov::height))],
            world_scale: limit(limits.world_scale, 0.01..=100.0),
        }
    }

    /// Where the program should think an eye is in the head.
    pub fn eye_to_head_seen(&self, eye: Eye) -> Placement {
        let real = &self.eye_to_head[eye.index()];
        Placement::new(real.translation() * crate::space::movement_scale(self.world_scale), real.rotation())
    }

    /// The real pose of an eye, from the real pose of the head.
    pub fn eye_pose(&self, eye: Eye, head: &Placement) -> Placement {
        head.then(&self.eye_to_head[eye.index()])
    }

    /// Where a point of the image a lens shows (0..1) is in the image the
    /// program draws, which may be that of an eye that looks elsewhere.
    pub fn lens_point(&self, display: &DisplayGeometry, eye: Eye, point: [f32; 2]) -> [f32; 2] {
        if !display.straight_cameras {
            return self.narrow_point(eye, point);
        }
        let real = &display.eyes[eye.index()];
        let direction = Vec3::new(real.fov.left + point[0] * real.fov.width(), real.fov.up - point[1] * real.fov.height(), -1.0);
        let turn = self.eye_to_head[eye.index()].rotation().inverse() * Placement::from_rows(&real.eye_to_head).rotation();
        // Behind the program's eye there is nothing it draws.
        self.fov[eye.index()].project(turn * direction).unwrap_or([-1.0; 2])
    }

    /// Where a point of the image without the limit on the view (0..1) is in
    /// the image the program draws.  Outside 0..1 it isn't drawn.
    pub fn narrow_point(&self, eye: Eye, point: [f32; 2]) -> [f32; 2] {
        let (lens, view) = (self.lens_fov[eye.index()], self.fov[eye.index()]);
        if lens == view {
            return point;
        }
        let x = lens.left + point[0] * lens.width();
        let y = lens.up - point[1] * lens.height();
        [(x - view.left) / view.width(), (view.up - y) / view.height()]
    }

    /// Triangles of an eye's image that can't be seen through its lens, in
    /// 0..1 image coordinates.  Empty when unknown.
    ///
    /// Drivers mean them for the images programs draw: SteamVR hands them on
    /// as they are, also when those eyes look straight ahead and the panels
    /// don't.
    pub fn hidden_area(&self, display: &DisplayGeometry, eye: Eye) -> Vec<[f32; 2]> {
        let whole = &display.eyes[eye.index()].hidden_area;
        if self.fov[eye.index()] == self.lens_fov[eye.index()] {
            return whole.clone();
        }
        // Part of it is outside of a narrower view.
        mask::clipped(&whole.iter().map(|p| self.narrow_point(eye, *p)).collect::<Vec<_>>())
    }

    /// The edge of the part of an eye's image that can be seen: see
    /// [`mask::outline`].
    pub fn visible_outline(&self, display: &DisplayGeometry, eye: Eye) -> Vec<[f32; 2]> {
        mask::outline(&self.hidden_area(display, eye))
    }

    /// The layer that shows the world: what the two images contain, drawn
    /// with the views of this setup for the real head pose `head`.
    pub fn projection_layer(&self, images: [ImageRef; 2], bounds: [[f32; 4]; 2], head: &Placement, flags: u32) -> Layer {
        let mut layer = Layer { kind: LAYER_PROJECTION, flags, color_scale: [1.0; 4], ..Layer::default() };
        for eye in Eye::BOTH {
            let i = eye.index();
            layer.views[i] = LayerView {
                image: images[i],
                bounds: bounds[i],
                fov: edges(self.fov[i]),
                pose: self.eye_pose(eye, head),
                ..LayerView::default()
            };
        }
        layer
    }

    /// Textures for both eyes in one swapchain with two slices.
    pub fn swapchain(&self, format: u32) -> SwapchainRequest {
        SwapchainRequest::new(self.render_size[0], self.render_size[1], 2, format)
    }
}

/// A view as [`LayerView::fov`] holds it.
pub fn edges(fov: Fov) -> [f32; 4] {
    [fov.left, fov.right, fov.up, fov.down]
}

/// The real pose of an eye, from what the program says it drew with: a pose
/// relative to `space`.
pub fn submitted_eye_pose(tracking: &TrackingSpace, space: crate::space::Space, seen: &Placement) -> Placement {
    tracking.from_app(space, seen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::Space;
    use glam::Quat;
    use openvrx_core::display::{DistortionGrid, EyeGeometry, PixelRect};

    fn display() -> DisplayGeometry {
        let eye = |side: f32| EyeGeometry {
            viewport: PixelRect { x: if side < 0.0 { 0 } else { 1080 }, y: 0, width: 1080, height: 1200 },
            fov: Fov { left: if side < 0.0 { -1.4 } else { -1.2 }, right: if side < 0.0 { 1.2 } else { 1.4 }, up: 1.5, down: -1.5 },
            eye_to_head: [[1.0, 0.0, 0.0, 0.032 * side], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.015]],
            distortion: DistortionGrid::identity(),
            hidden_area: vec![[0.0, 0.0], [0.1, 0.0], [0.0, 0.1]],
        };
        DisplayGeometry {
            window: PixelRect { x: 0, y: 0, width: 2160, height: 1200 },
            on_desktop: false,
            real: true,
            recommended_size: [1512, 1680],
            eyes: [eye(-1.0), eye(1.0)],
            refresh_hz: 90.0,
            vsync_to_photons_secs: 0.011,
            edid: None,
            dsc: None,
            straight_cameras: false,
            wanted_hz: None,
        }
    }

    fn limits(render_scale: f32, field_of_view: f32, world_scale: f32) -> SharedLimits {
        SharedLimits { render_scale, field_of_view, world_scale, ..Default::default() }
    }

    #[test]
    fn without_limits_the_program_gets_what_the_display_wants() {
        let display = display();
        let views = ViewSetup::new(&display, &limits(1.0, 1.0, 1.0));
        assert_eq!(views.render_size, [1512, 1680]);
        assert_eq!(views.fov, [display.eyes[0].fov, display.eyes[1].fov]);
        assert_eq!(views.hidden_area(&display, Eye::Left), display.eyes[0].hidden_area);
        // Zeros, as in a block nobody filled, mean no limits.
        assert_eq!(ViewSetup::new(&display, &SharedLimits::default()), views);
    }

    #[test]
    fn a_narrower_view_is_drawn_smaller_but_as_sharp() {
        let display = display();
        let views = ViewSetup::new(&display, &limits(1.0, 0.8, 1.0));
        let density = |fov: Fov, width: u32| width as f32 / fov.width();
        let (full, narrow) = (density(display.eyes[0].fov, 1512), density(views.fov[0], views.render_size[0]));
        assert!((full / narrow - 1.0).abs() < 0.01, "{full} vs {narrow}");
        assert!(views.render_size[0] < 1200 && views.render_size[1] < 1300, "{:?}", views.render_size);
        // Straight ahead is the same direction in both images.
        let ahead = display.eyes[0].fov.project(Vec3::NEG_Z).unwrap();
        let narrowed = views.fov[0].project(Vec3::NEG_Z).unwrap();
        let mapped = views.narrow_point(Eye::Left, ahead);
        assert!((mapped[0] - narrowed[0]).abs() < 1e-5 && (mapped[1] - narrowed[1]).abs() < 1e-5);
        // The corner of the lens isn't drawn any more, nor is what it hides.
        assert!(views.narrow_point(Eye::Left, [0.0, 0.0])[0] < 0.0);
        assert!(views.hidden_area(&display, Eye::Left).is_empty());
        assert!(views.visible_outline(&display, Eye::Left).is_empty());
    }

    /// As the Valve Index: panels turned outwards, programs that shall not
    /// notice.
    #[test]
    fn programs_draw_straight_ahead_for_turned_panels() {
        let mut display = display();
        for (eye, side) in display.eyes.iter_mut().zip([1.0, -1.0]) {
            let place = Placement::from_rows(&eye.eye_to_head);
            eye.eye_to_head = Placement::new(place.translation(), Quat::from_rotation_y(side * 5f32.to_radians())).rows();
        }
        let turned = ViewSetup::new(&display, &limits(1.0, 1.0, 1.0));
        assert_eq!(turned.eye_to_head[0], Placement::from_rows(&display.eyes[0].eye_to_head), "only if the headset wants it");
        assert_eq!(turned.lens_point(&display, Eye::Left, [0.2, 0.3]), [0.2, 0.3]);

        display.straight_cameras = true;
        let views = ViewSetup::new(&display, &limits(1.0, 1.0, 1.0));
        for eye in Eye::BOTH {
            let seen = views.eye_to_head_seen(eye);
            assert_eq!(seen.rotation(), Quat::IDENTITY);
            let real = Placement::from_rows(&display.eyes[eye.index()].eye_to_head);
            assert!(seen.translation().abs_diff_eq(real.translation(), 1e-6));
            // Something straight ahead of the head is off the middle of the
            // panel, and the lens finds it there in the program's image.
            let fov = display.eyes[eye.index()].fov;
            let on_panel = fov.project(real.rotation().inverse() * Vec3::NEG_Z).unwrap();
            let drawn = views.fov[eye.index()].project(Vec3::NEG_Z).unwrap();
            let found = views.lens_point(&display, eye, on_panel);
            assert!((found[0] - drawn[0]).abs() < 1e-5 && (found[1] - drawn[1]).abs() < 1e-5, "{found:?} instead of {drawn:?}");
            // The edges of the panel's view are at those of the image.
            let level = fov.up / fov.height();
            assert!(views.lens_point(&display, eye, [0.0, level])[0].abs() < 1e-5);
            assert!((views.lens_point(&display, eye, [1.0, level])[0] - 1.0).abs() < 1e-5);
        }
        assert!(views.fov[0].left < -1.4 && views.fov[1].right > 1.4, "{:?}", views.fov);
    }

    #[test]
    fn half_the_resolution_is_half_of_each_side() {
        assert_eq!(ViewSetup::new(&display(), &limits(0.5, 1.0, 1.0)).render_size, [756, 840]);
        assert_eq!(ViewSetup::new(&display(), &limits(f32::INFINITY, 1.0, 1.0)).render_size, [1512, 1680]);
    }

    #[test]
    fn eyes_are_reprojected_from_where_they_really_are() {
        // A world a quarter as large: the eyes are four times as far apart.
        let views = ViewSetup::new(&display(), &limits(1.0, 1.0, 0.25));
        let seen = views.eye_to_head_seen(Eye::Right);
        assert!((seen.position[0] - 0.128).abs() < 1e-6);
        // What the program computes from the poses it is given, converted
        // back, is the real eye.
        let room = openvrx_ipc::shared::RoomOrigins {
            standing: Placement::new(Vec3::new(0.5, 0.1, -0.2), Quat::from_rotation_y(0.3)),
            ..Default::default()
        };
        let tracking = TrackingSpace::new(&room, views.world_scale);
        let head = Placement::new(Vec3::new(0.2, 1.6, 0.4), Quat::from_rotation_y(1.0));
        let drawn = tracking.to_app(Space::Standing, &head).then(&seen);
        let real = submitted_eye_pose(&tracking, Space::Standing, &drawn);
        let expected = views.eye_pose(Eye::Right, &head);
        assert!(real.translation().abs_diff_eq(expected.translation(), 1e-4), "{real:?} vs {expected:?}");
    }

    #[test]
    fn the_projection_layer_describes_both_eyes() {
        let views = ViewSetup::new(&display(), &limits(1.0, 1.0, 1.0));
        let image = |slice| ImageRef { swapchain: 4, image: 1, slice, reserved: 0 };
        let head = Placement::new(Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
        let layer = views.projection_layer([image(0), image(1)], [[0.0, 0.0, 1.0, 1.0]; 2], &head, 0);
        assert_eq!(layer.kind, LAYER_PROJECTION);
        assert_eq!(layer.views[1].image.slice, 1);
        assert!((layer.views[0].pose.position[0] + 0.032).abs() < 1e-6);
        assert_eq!(layer.views[0].fov, [-1.4, 1.2, 1.5, -1.5]);
    }
}
