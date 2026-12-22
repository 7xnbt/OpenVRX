//! Layers: what a frame consists of, translated for the compositor.
//!
//! * What a program places in its world goes back to where it really is
//!   (see [`openvrx_client::space`]).
//! * `bounds` of a layer's image name the corner that is shown at the upper
//!   left first.  A picture that is stored upside down, as OpenGL does it,
//!   is therefore one whose second bound is larger than its fourth.
//! * OpenXR takes the numbers of images without `_SRGB` in their format for
//!   linear light.  That is how the compositor samples them, so no layer has
//!   [`openvrx_ipc::shared::LAYER_GAMMA`].

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::Quat;
use openvrx_client::foveation::EyeArea;
use openvrx_client::space::Space as Origin;
use openvrx_client::views::edges;
use openvrx_core::display::Fov;
use openvrx_ipc::shared::{
    FrameSubmission, ImageRef, Layer, LayerView, Placement, LAYER_BLEND, LAYER_CYLINDER, LAYER_DEPTH, LAYER_EQUIRECT, LAYER_HEAD_LOCKED,
    LAYER_PROJECTION, LAYER_QUAD, LAYER_UNPREMULTIPLIED, MAX_LAYERS,
};

use crate::border::{find, input, list};
use crate::error::{advise, Failure, Outcome};
use crate::extensions::Extension;
use crate::session::Session;
use crate::space::{from_xr, space_of, Moment, Space};
use crate::sys::*;

/// What a radius of 0 or infinity becomes, in metres: at this distance nobody
/// notices that they move.
const FAR_AWAY: f32 = 1000.0;

fn invalid_layer(text: impl Into<std::borrow::Cow<'static, str>>) -> Failure {
    Failure::new(XrResult::ERROR_LAYER_INVALID, text)
}

/// Translate the layers of a frame.
///
/// # Safety
/// The pointers in `info` must be as the specification says.
pub unsafe fn submission(session: &Session, info: &XrFrameEndInfo) -> Outcome<FrameSubmission> {
    let mut submission = FrameSubmission::default();
    if info.layer_count as usize > MAX_LAYERS {
        let text = format!("the frame has {} layers; {MAX_LAYERS} is the limit", info.layer_count);
        return Err(Failure::new(XrResult::ERROR_LAYER_LIMIT_EXCEEDED, text));
    }
    let translator = Translator { session, moment: Moment::new(session, info.display_time)? };
    // SAFETY: passed on to the caller.
    for layer in unsafe { list(info.layers, info.layer_count, "layers") }? {
        // SAFETY: every layer starts like this.
        let header = unsafe { layer.as_ref() }.ok_or_else(|| invalid_layer("a layer is null"))?;
        // SAFETY: passed on to the caller.
        if let Some(layer) = unsafe { translator.layer(header) }? {
            // There is room for as many as were allowed above.
            submission.push(layer);
        }
    }
    Ok(submission)
}

/// Where the views of the frame's first projection layer are in their
/// swapchains' images, for fixed foveated rendering.  Empty without one.
///
/// # Safety
/// As for [`submission`], which has checked the layers already.
pub unsafe fn eye_areas(info: &XrFrameEndInfo) -> Vec<EyeArea> {
    // SAFETY: passed on to the caller.
    let Ok(layers) = (unsafe { list(info.layers, info.layer_count, "layers") }) else { return Vec::new() };
    // SAFETY: as above; the type says which structure a layer is.
    let projection = layers.iter().filter_map(|layer| unsafe { layer.as_ref() }).find(|header| header.ty == XrStructureType::COMPOSITION_LAYER_PROJECTION);
    let Some(header) = projection else { return Vec::new() };
    // SAFETY: as above.
    let layer = unsafe { &*(header as *const XrCompositionLayerBaseHeader).cast::<XrCompositionLayerProjection>() };
    // SAFETY: as above.
    let Ok(views) = (unsafe { list(layer.views, layer.view_count, "a layer's views") }) else { return Vec::new() };
    let area = |eye: usize, view: &XrCompositionLayerProjectionView| {
        // SAFETY: as above.
        let view = unsafe { input::<XrCompositionLayerProjectionView>(view, "a layer's view") }.ok()?;
        let swapchain = view.sub_image.swapchain.get().ok()?;
        let size = [swapchain.width, swapchain.height];
        let (fov, bounds) = drawn_view(&view.fov, bounds(&view.sub_image.image_rect, size).ok()?).ok()??;
        Some(EyeArea::new(eye, size, bounds, &fov))
    };
    views.iter().take(2).enumerate().filter_map(|(eye, view)| area(eye, view)).collect()
}

/// Translates layers for one moment.
struct Translator<'a> {
    session: &'a Session,
    moment: Moment<'a>,
}

/// What layers of a space are placed relative to.
enum Base {
    /// The head, wherever it is when the frame is shown, with the space's
    /// place on it.
    Head(Placement),
    /// The program's world, with the space's place in it.
    World(Placement),
}

impl Base {
    /// The flag of layers that are placed relative to it.
    fn flag(&self) -> u32 {
        match self {
            Self::Head(_) => LAYER_HEAD_LOCKED,
            Self::World(_) => 0,
        }
    }
}

impl Translator<'_> {
    /// Translate a layer; `None` when nothing of it can be seen.
    ///
    /// # Safety
    /// The layer must be what its type says.
    unsafe fn layer(&self, header: &XrCompositionLayerBaseHeader) -> Outcome<Option<Layer>> {
        let has = |extension| self.session.instance.enabled.has(extension);
        let layer: *const XrCompositionLayerBaseHeader = header;
        // SAFETY: the type says which structure it is, and the caller vouches
        // for that.
        let translated = unsafe {
            match header.ty {
                XrStructureType::COMPOSITION_LAYER_PROJECTION => self.projection(&*layer.cast())?,
                XrStructureType::COMPOSITION_LAYER_QUAD => self.quad(&*layer.cast())?,
                XrStructureType::COMPOSITION_LAYER_CYLINDER_KHR if has(Extension::LayerCylinder) => self.cylinder(&*layer.cast())?,
                XrStructureType::COMPOSITION_LAYER_EQUIRECT_KHR if has(Extension::LayerEquirect) => self.equirect(&*layer.cast())?,
                XrStructureType::COMPOSITION_LAYER_EQUIRECT2_KHR if has(Extension::LayerEquirect2) => self.equirect2(&*layer.cast())?,
                other => return Err(invalid_layer(format!("the program can't use layers of type {other}"))),
            }
        };
        let Some(mut translated) = translated else { return Ok(None) };
        if header.layer_flags & XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT != 0 {
            translated.flags |= LAYER_BLEND;
            if header.layer_flags & XR_COMPOSITION_LAYER_UNPREMULTIPLIED_ALPHA_BIT != 0 {
                translated.flags |= LAYER_UNPREMULTIPLIED;
            }
        }
        translated.color_scale = [1.0; 4];
        if has(Extension::LayerColorScaleBias) {
            // SAFETY: as above.
            if let Some(tint) = unsafe { find::<XrCompositionLayerColorScaleBiasKHR>(header.next) } {
                let numbers = |c: &XrColor4f| [c.r, c.g, c.b, c.a];
                (translated.color_scale, translated.color_bias) = (numbers(&tint.color_scale), numbers(&tint.color_bias));
                if !translated.color_scale.iter().chain(&translated.color_bias).all(|v| v.is_finite()) {
                    return Err(Failure::invalid("a colour's scale or bias isn't a number"));
                }
            }
        }
        Ok(Some(translated))
    }

    /// Whether a layer's pictures are stored with the lowest row first.
    ///
    /// # Safety
    /// `next` must be the layer's.
    unsafe fn is_bottom_up(&self, next: *const std::ffi::c_void) -> bool {
        let api = self.session.graphics.as_ref().is_some_and(|graphics| graphics.device.is_bottom_up());
        if !self.session.instance.enabled.has(Extension::LayerImageLayout) {
            return api;
        }
        // SAFETY: passed on to the caller.
        let layout = unsafe { find::<XrCompositionLayerImageLayoutFB>(next) };
        api != layout.is_some_and(|layout| layout.flags & XR_COMPOSITION_LAYER_IMAGE_LAYOUT_VERTICAL_FLIP_BIT_FB != 0)
    }

    /// The image a layer shows, and the part of it.
    fn image(&self, image: &XrSwapchainSubImage, depth: bool) -> Outcome<(ImageRef, [f32; 4])> {
        let swapchain = image.swapchain.get()?;
        if swapchain.session.handle != self.session.handle {
            return Err(Failure::invalid("a layer's swapchain belongs to another session"));
        }
        if swapchain.depth != depth {
            let (has, needs) = if depth { ("colour", "depth") } else { ("depth", "colour") };
            return Err(invalid_layer(format!("a swapchain with {has} is used where {needs} is needed")));
        }
        if image.image_array_index >= swapchain.slices {
            let text = format!("imageArrayIndex is {}, the swapchain has {} slices", image.image_array_index, swapchain.slices);
            return Err(Failure::invalid(text));
        }
        let bounds = bounds(&image.image_rect, [swapchain.width, swapchain.height])?;
        let shown = swapchain.open.swapchain.latest().ok_or_else(|| invalid_layer("no image of a layer's swapchain was released yet"))?;
        Ok((swapchain.open.swapchain.image_ref(shown, image.image_array_index), bounds))
    }

    /// Where the things in a space are; `None` when it can't be located.
    fn base(&self, space: &Space) -> Option<Base> {
        if space.is_head() {
            return Some(Base::Head(*space.offset()));
        }
        let motion = self.moment.space(space);
        motion.is_valid().then_some(Base::World(motion.placement))
    }

    /// Where something really is that the program placed relative to `base`.
    fn real(&self, base: &Base, pose: &Placement) -> Placement {
        let tracking = self.moment.tracking();
        match base {
            Base::Head(space) => {
                let seen = space.then(pose);
                Placement::new(seen.translation() / tracking.scale(), seen.rotation())
            }
            Base::World(space) => tracking.from_app(Origin::Tracking, &space.then(pose)),
        }
    }

    /// # Safety
    /// As for [`Translator::layer`].
    unsafe fn projection(&self, layer: &XrCompositionLayerProjection) -> Outcome<Option<Layer>> {
        if layer.view_count != 2 {
            return Err(Failure::invalid(format!("a projection layer has {} views; the view configuration has 2", layer.view_count)));
        }
        let base = self.base(&*space_of(self.session, layer.space, "a layer's space")?);
        // SAFETY: passed on to the caller.
        let (views, flip) = unsafe { (list(layer.views, layer.view_count, "a layer's views")?, self.is_bottom_up(layer.next)) };
        let flags = base.as_ref().map_or(0, Base::flag);
        let mut translated = Layer { kind: LAYER_PROJECTION, flags, ..Layer::default() };
        // What can't be shown is checked all the same.
        let mut seen = base.is_some();
        let mut depth = [None; 2];
        for (i, view) in views.iter().enumerate() {
            // SAFETY: passed on to the caller.
            let view = unsafe { input::<XrCompositionLayerProjectionView>(view, "a layer's view") }?;
            let (image, bounds) = self.image(&view.sub_image, false)?;
            let pose = from_xr(&view.pose, "a view's pose")?;
            let Some((fov, bounds)) = drawn_view(&view.fov, bounds)? else {
                advise("xrEndFrame", "fov", "a view with a field of view of 0 isn't shown");
                seen = false;
                continue;
            };
            // SAFETY: passed on to the caller.
            depth[i] = unsafe { self.depth(view, &view.sub_image) }?;
            translated.views[i] = LayerView {
                image,
                bounds: oriented(bounds, flip),
                fov: edges(fov),
                // What was drawn for one direction is turned when the head
                // has moved on, unless it belongs to the head.
                pose: base.as_ref().map(|base| self.real(base, &pose)).unwrap_or_default(),
                ..LayerView::default()
            };
        }
        if let [Some(left), Some(right)] = depth {
            for (view, (image, [near, far])) in translated.views.iter_mut().zip([left, right]) {
                (view.depth, view.depth_near, view.depth_far) = (image, near, far);
            }
            translated.flags |= LAYER_DEPTH;
        }
        Ok(seen.then_some(translated))
    }

    /// The depth of a view: the image, and the distances of the values 0
    /// and 1.  `None` when there is none that the compositor can use.
    ///
    /// # Safety
    /// As for [`Translator::layer`].
    unsafe fn depth(&self, view: &XrCompositionLayerProjectionView, colour: &XrSwapchainSubImage) -> Outcome<Option<(ImageRef, [f32; 2])>> {
        if !self.session.instance.enabled.has(Extension::LayerDepth) {
            return Ok(None);
        }
        // SAFETY: passed on to the caller.
        let Some(info) = (unsafe { find::<XrCompositionLayerDepthInfoKHR>(view.next) }) else { return Ok(None) };
        let (image, depth_bounds) = self.image(&info.sub_image, true)?;
        let range = depth_range(info)?.map(|distance| self.moment.tracking().length_from_app(distance));
        let (_, colour_bounds) = self.image(colour, false)?;
        if depth_bounds.iter().zip(&colour_bounds).any(|(a, b)| (a - b).abs() > 1e-3) {
            advise("xrEndFrame", "depth", "depth that covers another part of its image than the colour isn't used");
            return Ok(None);
        }
        Ok(Some((image, range)))
    }

    /// What quads, cylinders and spheres have in common.
    ///
    /// # Safety
    /// `next` must be the layer's.
    unsafe fn surface(
        &self,
        kind: u32,
        (next, space, eyes): (*const std::ffi::c_void, XrSpace, XrEyeVisibility),
        image: &XrSwapchainSubImage,
        pose: &XrPosef,
    ) -> Outcome<Option<Layer>> {
        let space = space_of(self.session, space, "a layer's space")?;
        let eye = match eyes {
            XR_EYE_VISIBILITY_BOTH => 0,
            XR_EYE_VISIBILITY_LEFT => 1,
            XR_EYE_VISIBILITY_RIGHT => 2,
            other => return Err(Failure::invalid(format!("there is no eye visibility {other}"))),
        };
        let (image, bounds) = self.image(image, false)?;
        let pose = from_xr(pose, "a layer's pose")?;
        let Some(base) = self.base(&space) else { return Ok(None) };
        // SAFETY: passed on to the caller.
        let bounds = oriented(bounds, unsafe { self.is_bottom_up(next) });
        let view = LayerView { image, bounds, ..LayerView::default() };
        let (flags, placement) = (base.flag(), self.real(&base, &pose));
        Ok(Some(Layer { kind, flags, eye, views: [view, LayerView::default()], placement, ..Layer::default() }))
    }

    /// # Safety
    /// As for [`Translator::layer`].
    unsafe fn quad(&self, layer: &XrCompositionLayerQuad) -> Outcome<Option<Layer>> {
        let size = [layer.size.width, layer.size.height];
        if !size.iter().all(|side| side.is_finite()) {
            return Err(Failure::invalid("the size of a quad isn't a number"));
        }
        // SAFETY: passed on to the caller.
        let translated = unsafe { self.surface(LAYER_QUAD, (layer.next, layer.space, layer.eye_visibility), &layer.sub_image, &layer.pose) }?;
        Ok(translated.filter(|_| size.iter().all(|side| *side > 0.0)).map(|mut translated| {
            translated.size = size.map(|side| self.moment.tracking().length_from_app(side));
            translated
        }))
    }

    /// A radius in real metres.
    fn radius(&self, seen: f32) -> Outcome<f32> {
        if seen.is_nan() || seen < 0.0 {
            return Err(Failure::invalid(format!("a layer's radius is {seen}")));
        }
        // Both mean "at infinity".
        Ok(if seen == 0.0 || seen.is_infinite() { FAR_AWAY } else { self.moment.tracking().length_from_app(seen) })
    }

    /// # Safety
    /// As for [`Translator::layer`].
    unsafe fn cylinder(&self, layer: &XrCompositionLayerCylinderKHR) -> Outcome<Option<Layer>> {
        let radius = self.radius(layer.radius)?;
        let (angle, aspect) = (layer.central_angle, layer.aspect_ratio);
        if !(0.0..=TAU + 1e-4).contains(&angle) || !aspect.is_finite() || aspect < 0.0 {
            return Err(Failure::invalid(format!("a cylinder with a central angle of {angle} and an aspect ratio of {aspect}")));
        }
        // SAFETY: passed on to the caller.
        let translated = unsafe { self.surface(LAYER_CYLINDER, (layer.next, layer.space, layer.eye_visibility), &layer.sub_image, &layer.pose) }?;
        Ok(translated.filter(|_| angle > 0.0 && aspect > 0.0).map(|mut translated| {
            translated.shape = [radius, angle, aspect, 0.0];
            translated
        }))
    }

    /// # Safety
    /// As for [`Translator::layer`].
    unsafe fn equirect2(&self, layer: &XrCompositionLayerEquirect2KHR) -> Outcome<Option<Layer>> {
        let radius = self.radius(layer.radius)?;
        let (across, upper, lower) = (layer.central_horizontal_angle, layer.upper_vertical_angle, layer.lower_vertical_angle);
        let vertical = -FRAC_PI_2 - 1e-4..=FRAC_PI_2 + 1e-4;
        if !(0.0..=TAU + 1e-4).contains(&across) || !vertical.contains(&upper) || !vertical.contains(&lower) {
            return Err(Failure::invalid(format!("a sphere that reaches over {across}, up to {upper} and down to {lower}")));
        }
        // SAFETY: passed on to the caller.
        let translated = unsafe { self.surface(LAYER_EQUIRECT, (layer.next, layer.space, layer.eye_visibility), &layer.sub_image, &layer.pose) }?;
        Ok(translated.filter(|_| across > 0.0 && upper > lower).map(|mut translated| {
            translated.shape = [radius, across, upper, lower];
            translated
        }))
    }

    /// # Safety
    /// As for [`Translator::layer`].
    unsafe fn equirect(&self, layer: &XrCompositionLayerEquirectKHR) -> Outcome<Option<Layer>> {
        let radius = self.radius(layer.radius)?;
        let part = Part::new([layer.scale.x, layer.scale.y], [layer.bias.x, layer.bias.y])?;
        // SAFETY: passed on to the caller.
        let translated = unsafe { self.surface(LAYER_EQUIRECT, (layer.next, layer.space, layer.eye_visibility), &layer.sub_image, &layer.pose) }?;
        let (Some(mut translated), Some(part)) = (translated, part) else { return Ok(None) };
        translated.shape = [radius, part.across, part.upper, part.lower];
        let placement = translated.placement;
        translated.placement = placement.then(&Placement::new(Default::default(), Quat::from_rotation_y(part.turn)));
        let [u0, v0, u1, v1] = translated.views[0].bounds;
        let within = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let [s0, t0, s1, t1] = part.bounds;
        translated.views[0].bounds = [within(u0, u1, s0), within(v0, v1, t0), within(u0, u1, s1), within(v0, v1, t1)];
        Ok(Some(translated))
    }
}

/// A part of an image as fractions of its size: left, top, right, bottom of
/// the memory.
fn bounds(rect: &XrRect2Di, size: [u32; 2]) -> Outcome<[f32; 4]> {
    let (x, y) = (i64::from(rect.offset.x), i64::from(rect.offset.y));
    let (width, height) = (i64::from(rect.extent.width), i64::from(rect.extent.height));
    let [whole_width, whole_height] = size.map(i64::from);
    if x < 0 || y < 0 || width <= 0 || height <= 0 || x + width > whole_width || y + height > whole_height {
        let text = format!("the rectangle {width}x{height} at {x}, {y} isn't inside of an image of {whole_width}x{whole_height}");
        return Err(Failure::new(XrResult::ERROR_SWAPCHAIN_RECT_INVALID, text));
    }
    let part = |value: i64, whole: i64| (value as f64 / whole as f64) as f32;
    Ok([part(x, whole_width), part(y, whole_height), part(x + width, whole_width), part(y + height, whole_height)])
}

/// Name the corner first that is shown at the upper left.
fn oriented([u0, v0, u1, v1]: [f32; 4], bottom_up: bool) -> [f32; 4] {
    if bottom_up {
        [u0, v1, u1, v0]
    } else {
        [u0, v0, u1, v1]
    }
}

/// The view a picture was drawn with, as tangents.  A program may name the
/// edges the wrong way round to say that its picture is mirrored; then the
/// image's bounds are swapped instead.  `None` for a view without size.
fn drawn_view(fov: &XrFovf, bounds: [f32; 4]) -> Outcome<Option<(Fov, [f32; 4])>> {
    let angles = [fov.angle_left, fov.angle_right, fov.angle_up, fov.angle_down];
    if !angles.iter().all(|angle| angle.abs() < FRAC_PI_2) {
        return Err(Failure::invalid(format!("a view's field of view has the angles {angles:?}")));
    }
    let [mut left, mut right, mut up, mut down] = angles.map(f32::tan);
    let [mut u0, mut v0, mut u1, mut v1] = bounds;
    if left == right || up == down {
        return Ok(None);
    }
    if left > right {
        (left, right, u0, u1) = (right, left, u1, u0);
    }
    if down > up {
        (up, down, v0, v1) = (down, up, v1, v0);
    }
    Ok(Some((Fov { left, right, up, down }, [u0, v0, u1, v1])))
}

/// The distances of the depth values 0 and 1.
///
/// The program says which distances the values `minDepth` and `maxDepth`
/// have.  Between them the value goes evenly with one over the distance.
fn depth_range(info: &XrCompositionLayerDepthInfoKHR) -> Outcome<[f32; 2]> {
    let (low, high, near, far) = (info.min_depth, info.max_depth, info.near_z, info.far_z);
    let values = 0.0..=1.0;
    if !values.contains(&low) || !values.contains(&high) || low >= high {
        return Err(Failure::invalid(format!("depth goes from {low} to {high}; it has to be a part of 0 to 1")));
    }
    if near.is_nan() || far.is_nan() || near < 0.0 || far < 0.0 || near == far {
        return Err(Failure::invalid(format!("depth has the distances {near} and {far}")));
    }
    // Zero would be in the eye; nothing is there.
    let closeness = |distance: f32| 1.0 / f64::from(distance.max(1e-6));
    let slope = (closeness(far) - closeness(near)) / f64::from(high - low);
    Ok([0.0, 1.0].map(|value: f64| {
        let closeness = closeness(near) + (value - f64::from(low)) * slope;
        if closeness > 1e-9 {
            (1.0 / closeness) as f32
        } else {
            f32::INFINITY
        }
    }))
}

/// The part of a sphere that a picture covers.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Part {
    /// Angle around the vertical axis, in radians.
    across: f32,
    /// Where it begins above the horizon.
    upper: f32,
    /// Where it ends.
    lower: f32,
    /// Where its middle is, to the left of straight ahead.
    turn: f32,
    /// The part of the picture that is on the sphere.
    bounds: [f32; 4],
}

impl Part {
    /// The older equirect layer says with two numbers for each axis where on
    /// the sphere the picture is:
    /// `place in the picture = place on the sphere * scale + bias`, with both
    /// places from 0 to 1.  `None` when nothing of it is on the sphere.
    fn new(scale: [f32; 2], bias: [f32; 2]) -> Outcome<Option<Self>> {
        if !scale.iter().chain(&bias).all(|v| v.is_finite()) || scale.iter().any(|s| *s <= 0.0) {
            return Err(Failure::invalid(format!("a sphere's picture has the scale {scale:?} and the bias {bias:?}")));
        }
        let range = |i: usize| [(-bias[i] / scale[i]).max(0.0), ((1.0 - bias[i]) / scale[i]).min(1.0)];
        let ([s0, s1], [t0, t1]) = (range(0), range(1));
        if s1 <= s0 || t1 <= t0 {
            return Ok(None);
        }
        let in_picture = |place: f32, i: usize| place * scale[i] + bias[i];
        Ok(Some(Self {
            across: (s1 - s0) * TAU,
            upper: FRAC_PI_2 - t0 * PI,
            lower: FRAC_PI_2 - t1 * PI,
            turn: (0.5 - (s0 + s1) / 2.0) * TAU,
            bounds: [in_picture(s0, 0), in_picture(t0, 1), in_picture(s1, 0), in_picture(t1, 1)],
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> XrRect2Di {
        XrRect2Di { offset: XrOffset2Di { x, y }, extent: XrExtent2Di { width, height } }
    }

    #[test]
    fn a_rectangle_is_a_part_of_its_image() {
        assert_eq!(bounds(&rect(0, 0, 200, 100), [200, 100]), Ok([0.0, 0.0, 1.0, 1.0]));
        assert_eq!(bounds(&rect(100, 25, 50, 50), [200, 100]), Ok([0.5, 0.25, 0.75, 0.75]));
        for wrong in [rect(-1, 0, 10, 10), rect(0, 0, 0, 10), rect(0, 0, 10, -1), rect(191, 0, 10, 10), rect(i32::MAX, 0, i32::MAX, 1)] {
            assert_eq!(bounds(&wrong, [200, 100]).unwrap_err().code, XrResult::ERROR_SWAPCHAIN_RECT_INVALID, "{wrong:?}");
        }
        assert_eq!(oriented([0.5, 0.25, 0.75, 0.75], true), [0.5, 0.75, 0.75, 0.25]);
    }

    #[test]
    fn a_mirrored_view_is_a_mirrored_picture() {
        let whole = [0.0, 0.0, 1.0, 1.0];
        let fov = |l, r, u, d| XrFovf { angle_left: l, angle_right: r, angle_up: u, angle_down: d };
        let (view, part) = drawn_view(&fov(-0.5, 0.6, 0.7, -0.8), whole).unwrap().unwrap();
        assert_eq!(part, whole);
        assert!((view.left - (-0.5f32).tan()).abs() < 1e-6 && (view.down - (-0.8f32).tan()).abs() < 1e-6);
        let (upside_down, part) = drawn_view(&fov(-0.5, 0.6, -0.8, 0.7), whole).unwrap().unwrap();
        assert_eq!((upside_down, part), (view, [0.0, 1.0, 1.0, 0.0]));
        let (mirrored, part) = drawn_view(&fov(0.6, -0.5, 0.7, -0.8), whole).unwrap().unwrap();
        assert_eq!((mirrored, part), (view, [1.0, 0.0, 0.0, 1.0]));
        assert!(drawn_view(&fov(0.0, 0.0, 0.0, 0.0), whole).unwrap().is_none());
        assert!(drawn_view(&fov(-1.6, 0.0, 0.5, -0.5), whole).is_err());
        assert!(drawn_view(&fov(f32::NAN, 0.0, 0.5, -0.5), whole).is_err());
    }

    #[test]
    fn depth_is_told_for_the_whole_range_of_values() {
        let info = |min_depth, max_depth, near_z, far_z| XrCompositionLayerDepthInfoKHR { min_depth, max_depth, near_z, far_z, ..Default::default() };
        let close = |a: f32, b: f32| (a / b - 1.0).abs() < 1e-4;
        let [near, far] = depth_range(&info(0.0, 1.0, 0.1, 100.0)).unwrap();
        assert!(close(near, 0.1) && close(far, 100.0), "{near} {far}");
        // Reversed, with the far plane at infinity.
        let [near, far] = depth_range(&info(0.0, 1.0, f32::INFINITY, 0.05)).unwrap();
        assert!(near.is_infinite() && close(far, 0.05), "{near} {far}");
        // The program draws only into the upper half of the values.
        let [near, far] = depth_range(&info(0.5, 1.0, 1.0, 2.0)).unwrap();
        assert!(close(near, 2.0 / 3.0) && close(far, 2.0), "{near} {far}");
        for wrong in [info(0.0, 1.0, 1.0, 1.0), info(0.5, 0.5, 1.0, 2.0), info(-0.1, 1.0, 1.0, 2.0), info(0.0, 1.0, -1.0, 2.0)] {
            assert_eq!(depth_range(&wrong).unwrap_err().code, XrResult::ERROR_VALIDATION_FAILURE, "{wrong:?}");
        }
    }

    #[test]
    fn scale_and_bias_become_angles() {
        let whole = Part::new([1.0, 1.0], [0.0, 0.0]).unwrap().unwrap();
        assert_eq!(whole, Part { across: TAU, upper: FRAC_PI_2, lower: -FRAC_PI_2, turn: 0.0, bounds: [0.0, 0.0, 1.0, 1.0] });
        // Half of the sphere, in front: the picture of a 180 degree video.
        let front = Part::new([2.0, 1.0], [-0.5, 0.0]).unwrap().unwrap();
        assert!((front.across - PI).abs() < 1e-5 && front.turn.abs() < 1e-5, "{front:?}");
        assert_eq!(front.bounds, [0.0, 0.0, 1.0, 1.0]);
        // Without a bias it begins behind the user and ends in front.
        let left = Part::new([2.0, 1.0], [0.0, 0.0]).unwrap().unwrap();
        assert!((left.turn - FRAC_PI_2).abs() < 1e-5, "its middle is on the left");
        // A quarter of a picture stretched over the whole sphere.
        let part = Part::new([0.5, 0.5], [0.25, 0.5]).unwrap().unwrap();
        assert_eq!((part.across, part.bounds), (TAU, [0.25, 0.5, 0.75, 1.0]));
        assert!(Part::new([1.0, 1.0], [2.0, 0.0]).unwrap().is_none());
        assert!(Part::new([0.0, 1.0], [0.0, 0.0]).is_err());
    }
}
