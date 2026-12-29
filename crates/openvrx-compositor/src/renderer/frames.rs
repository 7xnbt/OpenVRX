//! Frames of programs.
//!
//! A program writes its frames into memory it shares with the compositor, so
//! every number in them may be wrong, by mistake or on purpose.  They are
//! checked once, when a frame is taken over; what remains can be drawn at
//! every refresh without another look.  A layer that makes no sense is left
//! out, the others are still shown.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_core::display::{DisplayGeometry, Fov};
use openvrx_ipc::shared::{
    FrameSubmission, ImageRef, Layer, LayerView, Placement, LAYER_BLEND, LAYER_CUBE, LAYER_CYLINDER, LAYER_EQUIRECT, LAYER_FLIPPED, LAYER_GAMMA,
    LAYER_HEAD_LOCKED, LAYER_PROJECTION, LAYER_QUAD, LAYER_UNPREMULTIPLIED,
};

use super::images::Views;
use super::picture::{Drawn, Look, Sampled, Shape};

/// Positions and sizes beyond this many metres are mistakes.
const FARTHEST: f32 = 1e6;
/// A cylinder without a radius is this far away, around the viewer.
const FAR_CYLINDER: f32 = 500.0;

/// What a layer's placement is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Base {
    /// The tracking space.
    Room,
    /// The head.
    Head,
    /// The tracking space, but it moves along with the head.
    AroundHead,
}

/// A layer that can be drawn.
#[derive(Clone)]
struct Placed {
    eye: Option<usize>,
    base: Base,
    image: Sampled,
    look: Look,
    shape: Shape,
}

/// A frame whose numbers have been checked.
#[derive(Clone, Default)]
pub struct Frame {
    layers: Vec<Placed>,
    /// Size of one eye's image, 0 without a projection layer.
    pub size: [u32; 2],
}

/// Why a layer isn't shown.
pub type Complaint = &'static str;

fn all_finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= FARTHEST)
}

fn look(layer: &Layer, view: &LayerView) -> Result<Look, Complaint> {
    if !all_finite(&view.bounds) || !all_finite(&layer.color_scale) || !all_finite(&layer.color_bias) {
        return Err("a layer has colours or image coordinates that aren't numbers");
    }
    let [u0, v0, u1, v1] = view.bounds;
    Ok(Look {
        bounds: if layer.flags & LAYER_FLIPPED != 0 { [u0, v1, u1, v0] } else { [u0, v0, u1, v1] },
        scale: layer.color_scale,
        bias: layer.color_bias,
        opaque: layer.flags & LAYER_BLEND == 0,
        straight: layer.flags & LAYER_UNPREMULTIPLIED != 0,
        ..Look::default()
    })
}

fn placement(placement: &Placement) -> Result<Placement, Complaint> {
    if placement.is_finite() && all_finite(&placement.position) {
        Ok(*placement)
    } else {
        Err("a layer has a pose that isn't one")
    }
}

/// A radius; 0 and infinity both mean infinitely far away.
fn radius(value: f32) -> Result<f32, Complaint> {
    match value {
        r if r == 0.0 || r == f32::INFINITY => Ok(0.0),
        r if r > 0.0 && r <= FARTHEST => Ok(r),
        _ => Err("a layer has an impossible radius"),
    }
}

impl Frame {
    /// Check a submission.  `chains` finds a swapchain of the program by its
    /// number.  Every layer that can't be shown is reported to `complain`.
    pub fn check(submission: &FrameSubmission, chains: impl Fn(u32) -> Option<Arc<Views>>, mut complain: impl FnMut(Complaint)) -> Self {
        let mut frame = Self::default();
        for layer in submission.layers() {
            if let Err(why) = frame.add(layer, &chains) {
                complain(why);
            }
        }
        frame
    }

    fn add(&mut self, layer: &Layer, chains: &impl Fn(u32) -> Option<Arc<Views>>) -> Result<(), Complaint> {
        let image = |image: &ImageRef| {
            chains(image.swapchain)
                .and_then(|views| views.get(image.image, image.slice, layer.flags & LAYER_GAMMA != 0).cloned())
                .ok_or("a layer names an image that doesn't exist")
        };
        let eye = match layer.eye {
            0 => None,
            1 => Some(0),
            2 => Some(1),
            _ => return Err("a layer is for an eye nobody has"),
        };
        let base = if layer.flags & LAYER_HEAD_LOCKED != 0 { Base::Head } else { Base::Room };
        let view = &layer.views[0];
        let (shape, base) = match layer.kind {
            LAYER_PROJECTION => return self.add_projection(layer, eye, base, image),
            LAYER_QUAD => {
                if !all_finite(&layer.size) || layer.size.iter().any(|s| *s <= 0.0) {
                    return Err("a rectangle has no size");
                }
                (Shape::Panel { placement: placement(&layer.placement)?, size: layer.size, bend: 0.0, tilt: 0.0 }, base)
            }
            LAYER_CYLINDER => cylinder(layer, base)?,
            LAYER_EQUIRECT => {
                let [r, across, upper, lower] = layer.shape;
                if !all_finite(&[across, upper, lower]) || across <= 0.0 || upper <= lower {
                    return Err("a sphere's picture has no size");
                }
                let (upper, lower) = (upper.min(PI / 2.0), lower.max(-PI / 2.0));
                if upper <= lower {
                    return Err("a sphere's picture has no size");
                }
                (Shape::Sphere { placement: placement(&layer.placement)?, radius: radius(r)?, across: across.min(TAU), upper, lower }, base)
            }
            LAYER_CUBE => return Err("cube map layers can't be shared between programs with Direct3D 11; they are not shown"),
            _ => return Err("a layer has a kind this version doesn't know"),
        };
        self.layers.push(Placed { eye, base, image: image(&view.image)?, look: look(layer, view)?, shape });
        Ok(())
    }

    fn add_projection(
        &mut self,
        layer: &Layer,
        only: Option<usize>,
        base: Base,
        image: impl Fn(&ImageRef) -> Result<Sampled, Complaint>,
    ) -> Result<(), Complaint> {
        let mut both = Vec::with_capacity(2);
        for (eye, view) in layer.views.iter().enumerate().filter(|(eye, _)| only.is_none_or(|o| o == *eye)) {
            let [left, right, up, down] = view.fov;
            let fov = Fov { left, right, up, down };
            if !fov.is_valid() || !all_finite(&view.fov) {
                return Err("an eye's view has no area");
            }
            let image = image(&view.image)?;
            let look = look(layer, view)?;
            let [u0, v0, u1, v1] = look.bounds;
            let part = [(u1 - u0).abs(), (v1 - v0).abs()];
            self.size = [0, 1].map(|i| (image.size[i] as f32 * part[i]).round() as u32);
            both.push(Placed { eye: Some(eye), base, image, look, shape: Shape::View { fov, drawn_for: placement(&view.pose)? } });
        }
        // Both or none: one eye alone is unpleasant.
        self.layers.append(&mut both);
        Ok(())
    }

    /// Where the head was in what the program drew, if it drew what both eyes
    /// see of the room.
    pub fn head(&self, geometry: &DisplayGeometry) -> Option<Placement> {
        let head = |eye: usize| {
            self.layers.iter().find_map(|layer| match layer.shape {
                Shape::View { drawn_for, .. } if layer.base == Base::Room && layer.eye == Some(eye) => {
                    Some(drawn_for.then(&Placement::from_rows(&geometry.camera(eye).eye_to_head).inverse()))
                }
                _ => None,
            })
        };
        let (left, right) = (head(0)?, head(1)?);
        // They only differ when the program took another distance between the
        // eyes than the headset's.
        let head = Placement::new((left.translation() + right.translation()) / 2.0, left.rotation());
        head.is_finite().then_some(head)
    }

    /// The poses both eyes' views were drawn for, if motion smoothing can do
    /// something with them: what is seen of the room is below everything else.
    pub fn moves_on(&self) -> Option<[Placement; 2]> {
        let view = |eye: usize| {
            let layer = self.layers.iter().find(|layer| layer.eye.is_none_or(|e| e == eye))?;
            match layer.shape {
                Shape::View { drawn_for, .. } if layer.base == Base::Room && layer.look.opaque => Some(drawn_for),
                _ => None,
            }
        };
        Some([view(0)?, view(1)?])
    }

    /// Write down what the eyes see of it now.  Without `turned`, images of
    /// whole views are shown as they were drawn, whatever the head has done
    /// since.  `cameras`: where programs would draw the eyes' views from now,
    /// which isn't how the eyes are turned in every headset
    /// ([`DisplayGeometry::camera`]).
    pub fn place(&self, head: &Placement, cameras: &[Placement; 2], turned: bool, into: &mut Vec<Drawn>) {
        into.extend(self.layers.iter().map(|layer| {
            let at = |placement: Placement| match layer.base {
                Base::Room => placement,
                Base::Head => head.then(&placement),
                Base::AroundHead => Placement::new(head.translation() + placement.translation(), placement.rotation()),
            };
            let shape = match layer.shape {
                Shape::View { fov, drawn_for } => {
                    let eye = layer.eye.unwrap_or(0).min(1);
                    Shape::View { fov, drawn_for: if turned { at(drawn_for) } else { cameras[eye] } }
                }
                Shape::Panel { placement, size, bend, tilt } => Shape::Panel { placement: at(placement), size, bend, tilt },
                Shape::Sphere { placement, radius, across, upper, lower } => {
                    Shape::Sphere { placement: at(placement), radius, across, upper, lower }
                }
            };
            Drawn { eye: layer.eye, image: layer.image.clone(), look: layer.look, shape }
        }));
    }
}

/// A part of a cylinder is a bent panel: its middle is straight ahead of the
/// cylinder's centre.
fn cylinder(layer: &Layer, base: Base) -> Result<(Shape, Base), Complaint> {
    let [r, angle, aspect, _] = layer.shape;
    if !all_finite(&[angle, aspect]) || angle <= 0.0 || aspect <= 0.0 {
        return Err("a cylinder's picture has no size");
    }
    let (r, base) = match (radius(r)?, base) {
        // Infinitely far away: wherever the head goes, it stays around it.
        (0.0, Base::Room) => (FAR_CYLINDER, Base::AroundHead),
        (0.0, base) => (FAR_CYLINDER, base),
        (r, base) => (r, base),
    };
    let center = placement(&layer.placement)?;
    let center = if base == Base::AroundHead { Placement::new(Vec3::ZERO, center.rotation()) } else { center };
    let width = r * angle.min(TAU);
    let middle = center.then(&Placement::new(Vec3::new(0.0, 0.0, -r), Quat::IDENTITY));
    Ok((Shape::Panel { placement: middle, size: [width, width / aspect], bend: 1.0 / r, tilt: 0.0 }, base))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{AdapterChoice, Gpu};
    use crate::renderer::images::Chain;
    use openvrx_ipc::session::SwapchainRequest;
    use crate::renderer::paint::tests::bench::display;

    const FOV: [f32; 4] = [-1.0, 1.0, 1.0, -1.0];

    fn views() -> Arc<Views> {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere");
        let chain = Chain::new(&gpu, &SwapchainRequest::new(100, 60, 2, openvrx_ipc::formats::RGBA8_SRGB)).expect("a swapchain");
        chain.views.expect("views")
    }

    fn view(slice: u32) -> LayerView {
        LayerView { image: ImageRef { swapchain: 7, image: 0, slice, reserved: 0 }, bounds: [0.0, 0.0, 1.0, 1.0], fov: FOV, ..Default::default() }
    }

    fn layer(kind: u32) -> Layer {
        Layer { kind, views: [view(0), view(1)], size: [1.0, 0.5], color_scale: [1.0; 4], shape: [2.0, 1.0, 2.0, -0.5], ..Default::default() }
    }

    fn check(views: &Arc<Views>, layers: &[Layer]) -> (Frame, Vec<Complaint>) {
        let mut submission = FrameSubmission::default();
        for layer in layers {
            submission.push(*layer);
        }
        let mut complaints = Vec::new();
        let frame = Frame::check(&submission, |chain| (chain == 7).then(|| Arc::clone(views)), |c| complaints.push(c));
        (frame, complaints)
    }

    fn place(frame: &Frame, head: Placement, turned: bool) -> Vec<Drawn> {
        let mut drawn = Vec::new();
        frame.place(&head, &[head; 2], turned, &mut drawn);
        drawn
    }

    #[test]
    fn good_layers_come_through_in_their_order() {
        let views = views();
        let (frame, complaints) = check(&views, &[layer(LAYER_PROJECTION), layer(LAYER_QUAD), layer(LAYER_CYLINDER)]);
        assert!(complaints.is_empty(), "{complaints:?}");
        assert_eq!(frame.size, [100, 60]);
        let drawn = place(&frame, Placement::default(), true);
        assert_eq!(drawn.iter().map(|d| d.eye).collect::<Vec<_>>(), [Some(0), Some(1), None, None]);
        assert!(matches!(drawn[2].shape, Shape::Panel { bend, .. } if bend == 0.0));
        // Radius 2, one radian: two metres along the surface, half as high.
        let Shape::Panel { placement, size, bend, .. } = drawn[3].shape else { panic!("a cylinder is a bent panel") };
        assert_eq!((placement.position, size, bend), ([0.0, 0.0, -2.0], [2.0, 1.0], 0.5));
        assert!(drawn.iter().all(|d| d.look.opaque), "nobody asked for blending");
    }

    #[test]
    fn nonsense_is_left_out_and_the_rest_stays() {
        let views = views();
        let quad = layer(LAYER_QUAD);
        let broken = [
            Layer { kind: 99, ..quad },
            Layer { kind: LAYER_CUBE, ..quad },
            Layer { eye: 3, ..quad },
            Layer { size: [0.0, 1.0], ..quad },
            Layer { size: [f32::NAN, 1.0], ..quad },
            Layer { color_scale: [f32::INFINITY; 4], ..quad },
            Layer { placement: Placement { position: [f32::NAN; 3], ..Default::default() }, ..quad },
            Layer { placement: Placement { position: [1e30, 0.0, 0.0], ..Default::default() }, ..quad },
            Layer { views: [LayerView { image: ImageRef { swapchain: 8, ..Default::default() }, ..view(0) }, view(1)], ..quad },
            Layer { views: [LayerView { image: ImageRef { swapchain: 7, image: 200, slice: 0, reserved: 0 }, ..view(0) }, view(1)], ..quad },
            Layer { views: [view(2), view(1)], ..quad },
            Layer { views: [view(0), LayerView { fov: [1.0, -1.0, 0.0, 0.0], ..view(1) }], ..layer(LAYER_PROJECTION) },
            Layer { shape: [-1.0, 1.0, 1.0, 0.0], ..layer(LAYER_CYLINDER) },
            Layer { shape: [1.0, f32::NAN, 1.0, 0.0], ..layer(LAYER_CYLINDER) },
            Layer { shape: [1.0, 1.0, -1.0, 1.0], ..layer(LAYER_EQUIRECT) },
        ];
        for nonsense in broken {
            let (frame, complaints) = check(&views, &[nonsense, quad]);
            assert_eq!((frame.layers.len(), complaints.len()), (1, 1), "{:?}", complaints);
        }
        // A layer count beyond the array's end.
        let mut submission = FrameSubmission { layer_count: u32::MAX, ..Default::default() };
        submission.layers = [quad; 16];
        assert_eq!(Frame::check(&submission, |_| Some(Arc::clone(&views)), |_| ()).layers.len(), 16);
    }

    #[test]
    fn layers_on_the_head_move_with_it_and_those_in_the_room_do_not() {
        let views = views();
        let quad = Layer { placement: Placement::new(Vec3::new(0.0, 0.0, -1.0), Quat::IDENTITY), ..layer(LAYER_QUAD) };
        let endless = Layer { shape: [0.0, 1.0, 1.0, 0.0], placement: quad.placement, ..layer(LAYER_CYLINDER) };
        let (frame, _) = check(&views, &[quad, Layer { flags: LAYER_HEAD_LOCKED, ..quad }, endless]);
        let head = Placement::new(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let at = place(&frame, head, true)
            .into_iter()
            .map(|d| match d.shape {
                Shape::Panel { placement, .. } => placement.translation(),
                _ => panic!("a panel"),
            })
            .collect::<Vec<_>>();
        assert_eq!(at[0], Vec3::new(0.0, 0.0, -1.0));
        // A quarter turn to the left: ahead is now -x.
        assert!(at[1].abs_diff_eq(Vec3::new(0.0, 2.0, 3.0), 1e-5), "{}", at[1]);
        assert!(at[2].abs_diff_eq(Vec3::new(1.0, 2.0, 3.0 - FAR_CYLINDER), 1e-2), "{}", at[2]);
    }

    #[test]
    fn without_reprojection_a_view_is_shown_as_it_was_drawn() {
        let views = views();
        let (frame, _) = check(&views, &[layer(LAYER_PROJECTION)]);
        let head = Placement::new(Vec3::ZERO, Quat::from_rotation_y(0.3));
        let drawn_for = |turned| match place(&frame, head, turned)[0].shape {
            Shape::View { drawn_for, .. } => drawn_for,
            _ => panic!("a view"),
        };
        assert_eq!(drawn_for(true), Placement::default());
        assert_eq!(drawn_for(false), head);
    }

    #[test]
    fn a_frame_tells_where_the_head_was() {
        let views = views();
        let mut geometry = display();
        for (eye, side) in geometry.eyes.iter_mut().zip([-1.0, 1.0]) {
            eye.eye_to_head = Placement::new(Vec3::new(side * 0.032, 0.0, 0.015), Quat::from_rotation_y(side * -0.09)).rows();
        }
        let head = Placement::new(Vec3::new(0.3, 1.6, -0.2), Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.2));
        for straight_cameras in [false, true] {
            geometry.straight_cameras = straight_cameras;
            let mut both = layer(LAYER_PROJECTION);
            for (eye, view) in both.views.iter_mut().enumerate() {
                view.pose = head.then(&Placement::from_rows(&geometry.camera(eye).eye_to_head));
            }
            let (frame, _) = check(&views, &[layer(LAYER_QUAD), both]);
            let found = frame.head(&geometry).expect("both eyes were drawn");
            assert!(found.translation().abs_diff_eq(head.translation(), 1e-5), "{found:?}");
            assert!(found.rotation().angle_between(head.rotation()) < 1e-3, "{found:?}");
            // What moves with the head says nothing about where it was.
            let (locked, _) = check(&views, &[Layer { flags: LAYER_HEAD_LOCKED, ..both }]);
            assert_eq!(locked.head(&geometry), None);
        }
        let (panels, _) = check(&views, &[layer(LAYER_QUAD)]);
        assert_eq!(panels.head(&geometry), None);
    }

    #[test]
    fn flags_say_how_the_image_is_read() {
        let views = views();
        let flags = LAYER_BLEND | LAYER_UNPREMULTIPLIED | LAYER_FLIPPED;
        let (frame, _) = check(&views, &[Layer { flags, ..layer(LAYER_QUAD) }]);
        let look = place(&frame, Placement::default(), true)[0].look;
        assert_eq!((look.opaque, look.straight, look.bounds), (false, true, [0.0, 1.0, 1.0, 0.0]));
    }
}
