//! Overlays: which picture each one shows, and where.

use std::f32::consts::TAU;

use glam::Vec3;
use openvrx_ipc::session::{OverlayAnchor, OverlayState, OverlayStereo};
use openvrx_ipc::shared::{Placement, RoomOrigins};

use super::picture::{Drawn, Look, Sampled, Shape};
use crate::api::{OverlayLayer, OverlaySetup};
use crate::gpu::{FenceState, SharedFence};

/// A picture that is still being drawn.
struct Waiting {
    image: Sampled,
    fence_value: u64,
}

/// An overlay.
pub struct Overlay {
    /// Its number.
    pub id: u32,
    /// Session it belongs to.
    pub session: u32,
    /// Where it belongs in the picture.
    pub layer: OverlayLayer,
    state: OverlayState,
    shown: Option<Sampled>,
    waiting: Option<Waiting>,
}

impl Overlay {
    /// A new one, without a picture and invisible.
    pub fn new(setup: &OverlaySetup) -> Self {
        Self { id: setup.id, session: setup.session, layer: setup.layer, state: OverlayState::default(), shown: None, waiting: None }
    }

    /// Change how it looks.
    pub fn set_state(&mut self, state: OverlayState) {
        self.state = state;
    }

    /// Show another picture as soon as it is drawn.
    pub fn set_image(&mut self, image: Sampled, fence_value: u64) {
        self.waiting = Some(Waiting { image, fence_value });
    }

    /// Take over the picture that was asked for last if it is drawn.
    /// Returns whether it was.
    pub fn take(&mut self, fence: &SharedFence) -> bool {
        if self.waiting.as_ref().is_none_or(|w| fence.state(w.fence_value) != FenceState::Reached) {
            return false;
        }
        self.shown = self.waiting.take().map(|w| w.image);
        true
    }

    /// Where it is, how large, and how far from the head; `None` while
    /// nothing of it can be seen.  `device` finds the pose of a device.
    fn panel(&self, room: &RoomOrigins, device: &impl Fn(u32) -> Option<Placement>) -> Option<(Placement, [f32; 2], &Sampled)> {
        let state = &self.state;
        let image = self.shown.as_ref().filter(|_| state.visible && state.color[3] > 0.0)?;
        let (base, transform) = match state.anchor {
            OverlayAnchor::Room { transform, seated } => (if seated { room.seated } else { room.standing }, transform),
            OverlayAnchor::Device { index, transform } => (device(index)?, transform),
        };
        // Some programs scale their overlays with the matrix.
        let length = |column: usize| Vec3::new(transform[0][column], transform[1][column], transform[2][column]).length();
        let size = [state.width_m * length(0), state.width_m * state.aspect(image.size)? * length(1)];
        size.iter().all(|s| s.is_finite() && *s > 0.0).then(|| (base.then(&Placement::from_rows(&transform)), size, image))
    }
}

/// Write down what is seen of the overlays of one layer, in the order they
/// are drawn: by their sort order, and those with the same from the farthest
/// to the nearest.
pub fn place<'a>(
    overlays: impl Iterator<Item = &'a Overlay>,
    layer: OverlayLayer,
    head: &Placement,
    room: &RoomOrigins,
    device: impl Fn(u32) -> Option<Placement>,
    into: &mut Vec<Drawn>,
) {
    let mut panels: Vec<_> = overlays
        .filter(|o| o.layer == layer)
        .filter_map(|o| {
            let (placement, size, image) = o.panel(room, &device)?;
            let far = placement.translation().distance(head.translation());
            Some((o.state.sort_order, far, o.id, placement, size, image, &o.state))
        })
        .collect();
    panels.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    for (_, _, _, placement, size, image, state) in panels {
        // A closed cylinder has a curvature of 1: its width is the length
        // once around.
        let bend = state.curvature.clamp(0.0, 1.0) * TAU / size[0];
        let shape = Shape::Panel { placement, size, bend, tilt: state.pre_curve_pitch };
        let [red, green, blue, opacity] = state.color;
        let look = Look {
            bounds: state.bounds,
            scale: [red, green, blue, 1.0],
            opacity,
            opaque: state.ignore_alpha,
            straight: !state.premultiplied,
            ..Look::default()
        };
        let [u0, v0, u1, v1] = state.bounds;
        let middle = (u0 + u1) / 2.0;
        let halves = [[u0, v0, middle, v1], [middle, v0, u1, v1]];
        let whole = |eye| Drawn { eye, image: image.clone(), look, shape };
        let eyes = match state.stereo {
            OverlayStereo::Mono => {
                into.push(whole(None));
                continue;
            }
            OverlayStereo::LeftEye => {
                into.push(whole(Some(0)));
                continue;
            }
            OverlayStereo::RightEye => {
                into.push(whole(Some(1)));
                continue;
            }
            OverlayStereo::SideBySide => [0, 1],
            OverlayStereo::SideBySideCrossed => [1, 0],
        };
        for (eye, half) in eyes.into_iter().enumerate() {
            into.push(Drawn { eye: Some(eye), image: image.clone(), look: Look { bounds: halves[half], ..look }, shape });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use crate::renderer::images::Chain;
    use glam::Quat;
    use openvrx_ipc::session::SwapchainRequest;

    struct Desk {
        gpu: Gpu,
        fence: SharedFence,
        image: Sampled,
    }

    impl Desk {
        fn new() -> Self {
            let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
            let chain = Chain::new(&gpu, &SwapchainRequest::new(200, 100, 1, openvrx_ipc::formats::RGBA8_SRGB)).expect("a swapchain");
            let image = chain.views.expect("views").get(0, 0, false).expect("an image").clone();
            Self { fence: gpu.create_shared_fence().expect("a fence"), gpu, image }
        }

        fn overlay(&self, id: u32, state: OverlayState) -> Overlay {
            let setup = OverlaySetup { id, session: 1, key: String::new(), name: String::new(), layer: OverlayLayer::Application };
            let mut overlay = Overlay::new(&setup);
            overlay.set_state(OverlayState { visible: true, ..state });
            overlay.set_image(self.image.clone(), 0);
            assert!(overlay.take(&self.fence));
            overlay
        }
    }

    fn at(x: f32, y: f32, z: f32) -> [[f32; 4]; 3] {
        [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]]
    }

    fn in_room(x: f32, y: f32, z: f32) -> OverlayState {
        OverlayState { anchor: OverlayAnchor::Room { transform: at(x, y, z), seated: false }, ..OverlayState::default() }
    }

    fn shown(overlays: &[Overlay], room: &RoomOrigins) -> Vec<Drawn> {
        let mut drawn = Vec::new();
        let device = |index| (index == 4).then(|| Placement::new(Vec3::new(1.0, 1.0, 1.0), Quat::IDENTITY));
        place(overlays.iter(), OverlayLayer::Application, &Placement::default(), room, device, &mut drawn);
        drawn
    }

    fn position(drawn: &Drawn) -> Vec3 {
        match drawn.shape {
            Shape::Panel { placement, .. } => placement.translation(),
            _ => panic!("overlays are panels"),
        }
    }

    #[test]
    fn low_numbers_are_drawn_first_and_then_what_is_far() {
        let desk = Desk::new();
        let overlays = [
            desk.overlay(1, in_room(0.0, 0.0, -1.0)),
            desk.overlay(2, OverlayState { sort_order: 5, ..in_room(0.0, 0.0, -9.0) }),
            desk.overlay(3, in_room(0.0, 0.0, -3.0)),
        ];
        let order: Vec<f32> = shown(&overlays, &RoomOrigins::default()).iter().map(|d| position(d).z).collect();
        assert_eq!(order, [-3.0, -1.0, -9.0]);
    }

    #[test]
    fn places_count_from_the_room_or_a_device() {
        let desk = Desk::new();
        let room = RoomOrigins {
            standing: Placement::new(Vec3::new(0.0, -1.0, 0.0), Quat::IDENTITY),
            seated: Placement::new(Vec3::new(0.0, 0.5, 2.0), Quat::IDENTITY),
            ..Default::default()
        };
        let seated = OverlayState { anchor: OverlayAnchor::Room { transform: at(0.0, 0.0, -1.0), seated: true }, ..Default::default() };
        let device = |index| OverlayState { anchor: OverlayAnchor::Device { index, transform: at(0.0, 0.25, 0.0) }, ..Default::default() };
        let one = |state| shown(&[desk.overlay(1, state)], &room).first().map(position);
        assert_eq!(one(in_room(0.0, 1.0, -1.0)), Some(Vec3::new(0.0, 0.0, -1.0)));
        assert_eq!(one(seated), Some(Vec3::new(0.0, 0.5, 1.0)));
        assert_eq!(one(device(4)), Some(Vec3::new(1.0, 1.25, 1.0)));
        assert_eq!(one(device(5)), None, "a device that isn't tracked has no overlay");
    }

    #[test]
    fn the_height_follows_from_the_picture_and_the_scale_from_the_matrix() {
        let desk = Desk::new();
        let size = |state| match shown(&[desk.overlay(1, state)], &RoomOrigins::default())[0].shape {
            Shape::Panel { size, bend, .. } => (size, bend),
            _ => panic!("overlays are panels"),
        };
        assert_eq!(size(OverlayState { width_m: 2.0, ..in_room(0.0, 0.0, -1.0) }), ([2.0, 1.0], 0.0));
        let twice = [[2.0, 0.0, 0.0, 0.0], [0.0, 2.0, 0.0, 0.0], [0.0, 0.0, 2.0, -1.0]];
        let state = OverlayState { curvature: 1.0, anchor: OverlayAnchor::Room { transform: twice, seated: false }, ..Default::default() };
        let (size, bend) = size(state);
        assert_eq!(size, [2.0, 1.0]);
        // Closed: two metres are once around.
        assert!((bend - TAU / 2.0).abs() < 1e-5);
    }

    #[test]
    fn each_eye_gets_its_half_of_a_stereo_picture() {
        let desk = Desk::new();
        let halves = |stereo| {
            let state = OverlayState { stereo, bounds: [0.2, 0.0, 1.0, 1.0], ..in_room(0.0, 0.0, -1.0) };
            shown(&[desk.overlay(1, state)], &RoomOrigins::default()).iter().map(|d| (d.eye, d.look.bounds[0], d.look.bounds[2])).collect::<Vec<_>>()
        };
        assert_eq!(halves(OverlayStereo::Mono), [(None, 0.2, 1.0)]);
        assert_eq!(halves(OverlayStereo::SideBySide), [(Some(0), 0.2, 0.6), (Some(1), 0.6, 1.0)]);
        assert_eq!(halves(OverlayStereo::SideBySideCrossed), [(Some(0), 0.6, 1.0), (Some(1), 0.2, 0.6)]);
        assert_eq!(halves(OverlayStereo::LeftEye), [(Some(0), 0.2, 1.0)]);
        assert_eq!(halves(OverlayStereo::RightEye), [(Some(1), 0.2, 1.0)]);
    }

    #[test]
    fn a_picture_is_shown_once_it_is_drawn_and_the_old_one_until_then() {
        let desk = Desk::new();
        let mut overlay = desk.overlay(1, in_room(0.0, 0.0, -1.0));
        overlay.set_image(desk.image.clone(), 3);
        assert!(!overlay.take(&desk.fence), "it isn't drawn yet");
        assert_eq!(shown(std::slice::from_ref(&overlay), &RoomOrigins::default()).len(), 1);
        // SAFETY: plain COM call on this thread's context.
        unsafe { desk.gpu.context.Signal(&desk.fence.fence, 3).expect("signalling works") };
        // SAFETY: as above.
        unsafe { desk.gpu.context.Flush() };
        let start = std::time::Instant::now();
        while !overlay.take(&desk.fence) {
            assert!(start.elapsed().as_secs() < 5, "the fence never got there");
            std::thread::yield_now();
        }
        assert!(!overlay.take(&desk.fence), "once is enough");
    }

    #[test]
    fn what_cannot_be_seen_is_not_drawn() {
        let desk = Desk::new();
        let mut hidden = desk.overlay(1, in_room(0.0, 0.0, -1.0));
        hidden.set_state(in_room(0.0, 0.0, -1.0));
        let transparent = desk.overlay(2, OverlayState { color: [1.0, 1.0, 1.0, 0.0], ..in_room(0.0, 0.0, -1.0) });
        let nothing = desk.overlay(3, OverlayState { bounds: [0.5, 0.0, 0.5, 1.0], ..in_room(0.0, 0.0, -1.0) });
        assert!(shown(&[hidden, transparent, nothing], &RoomOrigins::default()).is_empty());
    }
}
