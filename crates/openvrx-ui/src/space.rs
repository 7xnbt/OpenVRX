//! A live 3D view of the tracked space, painted with egui shapes: floor grid,
//! play area, boundary walls, base stations with their field of view, and
//! every tracked device at its current pose.

use egui::{pos2, vec2, Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use glam::{Mat4, Quat, Vec3};
use openvrx_brand::metrics;
use openvrx_brand::theme::{font, mix, palette, with_alpha, Palette};
use openvrx_core::device::DeviceClass;
use openvrx_core::DeviceSnapshot;
use openvrx_room_setup::RoomSetup;

use crate::model::{device_color, display_name};

/// Orbit camera around a target point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Rotation around the vertical axis (radians).
    pub yaw: f32,
    /// Elevation above the floor plane (radians).
    pub pitch: f32,
    /// Distance from the target (m).
    pub distance: f32,
    /// Point the camera looks at.
    pub target: Vec3,
}

impl Camera {
    /// Looking at the whole room, straight down or from the side.  Without
    /// a room, at the middle of the tracked space.
    pub fn around(room: Option<&RoomSetup>, from_above: bool) -> Self {
        let mut corners: Vec<glam::Vec2> = Vec::new();
        if let Some(room) = room.filter(|room| room.has_play_area()) {
            corners.extend(room.play_area_corners());
            corners.extend(&room.chaperone);
        }
        let min = corners.iter().copied().reduce(glam::Vec2::min).unwrap_or(glam::Vec2::splat(-1.2));
        let max = corners.iter().copied().reduce(glam::Vec2::max).unwrap_or(glam::Vec2::splat(1.2));
        let (middle, radius) = ((min + max) / 2.0, (max - min).length() / 2.0);
        let floor = room.and_then(|r| r.floor_height).unwrap_or(0.0);
        let distance = (radius * 2.6 + 0.8).clamp(3.0, 16.0);
        if from_above {
            Camera { yaw: 0.0, pitch: 1.5, distance, target: Vec3::new(middle.x, floor, middle.y) }
        } else {
            Camera { yaw: 0.65, pitch: 0.75, distance: distance + 0.6, target: Vec3::new(middle.x, floor + 0.6, middle.y) }
        }
    }

    fn eye(&self) -> Vec3 {
        self.target + self.distance * Vec3::new(self.pitch.cos() * self.yaw.sin(), self.pitch.sin(), self.pitch.cos() * self.yaw.cos())
    }
}

struct Projector {
    view_proj: Mat4,
    rect: Rect,
}

impl Projector {
    fn project(&self, p: Vec3) -> Option<(Pos2, f32)> {
        let clip = self.view_proj * p.extend(1.0);
        if clip.w <= 0.05 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some((pos2(self.rect.center().x + ndc.x * self.rect.width() * 0.5, self.rect.center().y - ndc.y * self.rect.height() * 0.5), clip.w))
    }

    fn pt(&self, p: Vec3) -> Option<Pos2> {
        self.project(p).map(|(q, _)| q)
    }

    fn line(&self, painter: &Painter, a: Vec3, b: Vec3, stroke: Stroke) {
        if let (Some(a), Some(b)) = (self.pt(a), self.pt(b)) {
            painter.line_segment([a, b], stroke);
        }
    }

    fn polyline(&self, painter: &Painter, pts: &[Vec3], closed: bool, stroke: Stroke) {
        let projected: Option<Vec<Pos2>> = pts.iter().map(|p| self.pt(*p)).collect();
        if let Some(mut v) = projected {
            if closed && !v.is_empty() {
                v.push(v[0]);
            }
            painter.add(Shape::line(v, stroke));
        }
    }

    fn polygon(&self, painter: &Painter, pts: &[Vec3], fill: Color32) {
        let projected: Option<Vec<Pos2>> = pts.iter().map(|p| self.pt(*p)).collect();
        if let Some(v) = projected {
            painter.add(Shape::convex_polygon(v, fill, Stroke::NONE));
        }
    }
}

/// What to draw.
pub struct SpaceView<'a> {
    /// Devices to draw.
    pub devices: &'a [DeviceSnapshot],
    /// Room setup (play area, boundary, floor).
    pub room: Option<&'a RoomSetup>,
    /// Highlighted device.
    pub selected: Option<u32>,
    /// Draw name labels.
    pub labels: bool,
    /// Allow orbit/zoom/select.
    pub interactive: bool,
    /// Boundary being traced (XZ points), drawn on top.
    pub trace: Option<&'a [glam::Vec2]>,
}

/// Result of showing the view.
pub struct SpaceResponse {
    /// Device clicked this frame.
    pub clicked: Option<u32>,
}

impl SpaceView<'_> {
    /// Paint the view into `size` and handle camera input.
    pub fn show(self, ui: &mut Ui, camera: &mut Camera, size: Vec2) -> SpaceResponse {
        let sense = if self.interactive { Sense::click_and_drag() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        let p = palette();

        if self.interactive {
            if response.dragged() {
                let d = response.drag_delta();
                camera.yaw -= d.x * 0.008;
                camera.pitch = (camera.pitch + d.y * 0.006).clamp(0.06, 1.53);
            }
            if response.hovered() {
                // Without Ctrl the wheel scrolls the page, which would get
                // stuck here otherwise.
                let zoom = ui.input(|i| i.zoom_delta());
                if zoom != 1.0 {
                    camera.distance = (camera.distance / zoom).clamp(1.2, 16.0);
                }
            }
            if response.double_clicked() {
                *camera = Camera::around(self.room, camera.pitch > 1.3);
            }
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, metrics::corner(12), p.well);

        let aspect = (rect.width() / rect.height().max(1.0)).max(0.1);
        let view = Mat4::look_at_rh(camera.eye(), camera.target, Vec3::Y);
        let proj = Mat4::perspective_rh_gl(42f32.to_radians(), aspect, 0.05, 100.0);
        let pr = Projector { view_proj: proj * view, rect };
        let floor = self.room.and_then(|r| r.floor_height).unwrap_or(0.0);

        draw_grid(&painter, &pr, &p, Vec3::new(camera.target.x, floor, camera.target.z));
        // The old boundary is in the way of a new line.
        if let Some(room) = self.room.filter(|room| self.trace.is_none() && room.has_play_area()) {
            draw_room(&painter, &pr, &p, room, floor);
        }
        if let Some(trace) = self.trace {
            let pts: Vec<Vec3> = trace.iter().map(|q| Vec3::new(q.x, floor + 0.01, q.y)).collect();
            if pts.len() >= 2 {
                pr.polyline(&painter, &pts, false, Stroke::new(2.5, p.accent_bright));
            }
        }

        // Far devices first so near ones overlap them.
        let mut order: Vec<(&DeviceSnapshot, f32)> =
            self.devices.iter().filter(|d| d.connected).filter_map(|d| pr.project(vec3(d.pose.position)).map(|(_, depth)| (d, depth))).collect();
        order.sort_by(|a, b| b.1.total_cmp(&a.1));

        let mut hits: Vec<(u32, Pos2)> = Vec::new();
        for (dev, _) in &order {
            let id = dev.descriptor.id.0;
            let center = pr.pt(vec3(dev.pose.position));
            draw_device(&painter, &pr, &p, dev, floor, self.selected == Some(id));
            if let Some(c) = center {
                hits.push((id, c));
            }
        }
        if self.labels {
            // Nearest devices pick their label spot first.
            let mut placed: Vec<Rect> = Vec::new();
            for (dev, _) in order.iter().rev() {
                if let Some(c) = pr.pt(vec3(dev.pose.position)) {
                    label(&painter, &p, c, dev, self.selected == Some(dev.descriptor.id.0), rect, &mut placed);
                }
            }
        }

        if self.interactive && response.hovered() {
            painter.text(
                rect.left_bottom() + vec2(12.0, -10.0),
                Align2::LEFT_BOTTOM,
                "Drag to turn · Ctrl and scroll to zoom · double-click to reset",
                font::regular(11.5),
                p.text_faint,
            );
        }
        painter.rect_stroke(rect, metrics::corner(12), Stroke::new(1.0, p.stroke), StrokeKind::Inside);

        let mut clicked = None;
        if self.interactive && response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                clicked =
                    hits.iter().map(|(id, c)| (*id, c.distance(pos))).filter(|(_, d)| *d < 22.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id);
            }
        }
        SpaceResponse { clicked }
    }
}

fn vec3(v: glam::Vec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// Lines every half metre around a place on the floor.
fn draw_grid(painter: &Painter, pr: &Projector, p: &Palette, around: Vec3) {
    let (floor, middle) = (around.y, Vec3::new(around.x.round(), 0.0, around.z.round()));
    let extent = 5.0f32;
    let step = 0.5f32;
    let n = (extent / step) as i32;
    for i in -n..=n {
        let major = i % 2 == 0;
        let v = i as f32 * step;
        for (a, b) in [(Vec3::new(v, floor, -extent), Vec3::new(v, floor, extent)), (Vec3::new(-extent, floor, v), Vec3::new(extent, floor, v))] {
            // Split into segments so lines fade with distance from the origin.
            let segs = 20;
            for s in 0..segs {
                let t0 = s as f32 / segs as f32;
                let t1 = (s + 1) as f32 / segs as f32;
                let mid = a.lerp(b, (t0 + t1) * 0.5);
                let q0 = a.lerp(b, t0) + middle;
                let q1 = a.lerp(b, t1) + middle;
                let fade = (1.0 - Vec3::new(mid.x, 0.0, mid.z).length() / extent).clamp(0.0, 1.0);
                if fade <= 0.0 {
                    continue;
                }
                let alpha = fade * fade * if major { 0.55 } else { 0.28 };
                pr.line(painter, q0, q1, Stroke::new(1.0, with_alpha(p.stroke_hi, alpha)));
            }
        }
    }
    // Origin marker.
    let o = Vec3::new(0.0, floor, 0.0);
    pr.line(painter, o, o + Vec3::new(0.25, 0.0, 0.0), Stroke::new(1.5, with_alpha(p.right, 0.7)));
    pr.line(painter, o, o + Vec3::new(0.0, 0.0, -0.25), Stroke::new(1.5, with_alpha(p.left, 0.7)));
}

fn draw_room(painter: &Painter, pr: &Projector, p: &Palette, room: &RoomSetup, floor: f32) {
    let corners: Vec<Vec3> = room.play_area_corners().iter().map(|c| Vec3::new(c.x, floor, c.y)).collect();
    pr.polygon(painter, &corners, with_alpha(p.accent, 0.07));
    pr.polyline(painter, &corners, true, Stroke::new(1.2, with_alpha(p.accent, 0.7)));
    // An arrow to the front.
    let turn = Quat::from_rotation_y(room.play_area_yaw);
    let middle = Vec3::new(room.play_area_center.x, floor, room.play_area_center.z);
    let at = |x: f32, z: f32| middle + turn * Vec3::new(x, 0.0, z);
    let front = -room.play_area_size.y * 0.5;
    let stroke = Stroke::new(2.0, with_alpha(p.accent, 0.85));
    pr.polyline(painter, &[at(0.0, front + 0.45), at(0.0, front + 0.1)], false, stroke);
    pr.polyline(painter, &[at(-0.12, front + 0.22), at(0.0, front + 0.1), at(0.12, front + 0.22)], false, stroke);

    if room.chaperone.len() >= 3 {
        let height = 2.2;
        let bottom: Vec<Vec3> = room.chaperone.iter().map(|c| Vec3::new(c.x, floor, c.y)).collect();
        let top: Vec<Vec3> = bottom.iter().map(|b| *b + Vec3::Y * height).collect();
        pr.polyline(painter, &bottom, true, Stroke::new(2.6, with_alpha(p.accent_bright, 0.9)));
        pr.polyline(painter, &top, true, Stroke::new(1.0, with_alpha(p.accent_bright, 0.22)));
        for (b, t) in bottom.iter().zip(top.iter()) {
            pr.line(painter, *b, *t, Stroke::new(1.0, with_alpha(p.accent_bright, 0.16)));
        }
        // Mid-height rail, like a chaperone grid.
        let mid: Vec<Vec3> = bottom.iter().map(|b| *b + Vec3::Y * (height * 0.5)).collect();
        pr.polyline(painter, &mid, true, Stroke::new(1.0, with_alpha(p.accent_bright, 0.10)));
    }
}

fn draw_device(painter: &Painter, pr: &Projector, p: &Palette, dev: &DeviceSnapshot, floor: f32, selected: bool) {
    let pos = vec3(dev.pose.position);
    let q = dev.pose.orientation;
    let rot = Quat::from_xyzw(q.x, q.y, q.z, q.w);
    let valid = dev.pose.result.is_valid();
    let base = device_color(p, dev);
    let color = if valid { base } else { mix(base, p.text_faint, 0.7) };
    let at = |local: Vec3| pos + rot * local;
    let stroke = Stroke::new(1.7, color);
    let class = dev.descriptor.class;

    // Contact shadow and drop line (not for base stations up on stands).
    if class != DeviceClass::TrackingReference {
        let ground = Vec3::new(pos.x, floor, pos.z);
        let height = (pos.y - floor).max(0.0);
        let r = 0.07 + 0.03 * (1.0 - (height / 2.0).clamp(0.0, 1.0));
        let ring: Vec<Vec3> = (0..20)
            .map(|i| {
                let a = i as f32 / 20.0 * std::f32::consts::TAU;
                ground + Vec3::new(a.cos() * r, 0.0, a.sin() * r)
            })
            .collect();
        pr.polygon(painter, &ring, Color32::from_black_alpha(70));
        pr.line(painter, ground, pos, Stroke::new(1.0, with_alpha(color, 0.18)));
    }

    match class {
        DeviceClass::HeadMountedDisplay => {
            let (w, h, d) = (0.095, 0.055, 0.06);
            let corners = |z: f32| [Vec3::new(-w, -h, z), Vec3::new(w, -h, z), Vec3::new(w, h, z), Vec3::new(-w, h, z)];
            let front: Vec<Vec3> = corners(-d).iter().map(|c| at(*c)).collect();
            let back: Vec<Vec3> = corners(d).iter().map(|c| at(*c)).collect();
            pr.polygon(painter, &front, with_alpha(color, 0.22));
            pr.polyline(painter, &front, true, stroke);
            pr.polyline(painter, &back, true, Stroke::new(1.2, with_alpha(color, 0.6)));
            for (f, b) in front.iter().zip(back.iter()) {
                pr.line(painter, *f, *b, Stroke::new(1.2, with_alpha(color, 0.6)));
            }
            // Strap hint and gaze ray.
            pr.line(painter, at(Vec3::new(-w, 0.0, d)), at(Vec3::new(-w * 0.8, 0.0, d + 0.09)), Stroke::new(1.2, with_alpha(color, 0.4)));
            pr.line(painter, at(Vec3::new(w, 0.0, d)), at(Vec3::new(w * 0.8, 0.0, d + 0.09)), Stroke::new(1.2, with_alpha(color, 0.4)));
            let steps = 6;
            for i in 0..steps {
                let z0 = -d - 0.05 * i as f32;
                let z1 = z0 - 0.04;
                pr.line(
                    painter,
                    at(Vec3::new(0.0, 0.0, z0)),
                    at(Vec3::new(0.0, 0.0, z1)),
                    Stroke::new(1.2, with_alpha(p.accent, 0.5 * (1.0 - i as f32 / steps as f32))),
                );
            }
        }
        DeviceClass::Controller => {
            let grip = at(Vec3::new(0.0, -0.035, 0.07));
            let neck = at(Vec3::new(0.0, 0.0, -0.03));
            pr.line(painter, grip, neck, Stroke::new(3.0, color));
            let ring_c = Vec3::new(0.0, 0.01, -0.075);
            let ring: Vec<Vec3> = (0..18)
                .map(|i| {
                    let a = i as f32 / 18.0 * std::f32::consts::TAU;
                    at(ring_c + Vec3::new(a.cos() * 0.045, a.sin() * 0.015, a.sin() * 0.04))
                })
                .collect();
            pr.polyline(painter, &ring, true, stroke);
            pr.line(painter, at(Vec3::new(0.0, 0.0, -0.08)), at(Vec3::new(0.0, 0.0, -0.32)), Stroke::new(1.0, with_alpha(color, 0.35)));
        }
        DeviceClass::GenericTracker => {
            let disc: Vec<Vec3> = (0..16)
                .map(|i| {
                    let a = i as f32 / 16.0 * std::f32::consts::TAU;
                    at(Vec3::new(a.cos() * 0.045, 0.0, a.sin() * 0.045))
                })
                .collect();
            pr.polygon(painter, &disc, with_alpha(color, 0.25));
            pr.polyline(painter, &disc, true, stroke);
            pr.line(painter, at(Vec3::ZERO), at(Vec3::new(0.0, 0.05, 0.0)), stroke);
        }
        DeviceClass::TrackingReference => {
            let s = 0.05;
            let face = |z: f32| [Vec3::new(-s, -s, z), Vec3::new(s, -s, z), Vec3::new(s, s, z), Vec3::new(-s, s, z)];
            let front: Vec<Vec3> = face(-s).iter().map(|c| at(*c)).collect();
            let back: Vec<Vec3> = face(s).iter().map(|c| at(*c)).collect();
            pr.polygon(painter, &front, with_alpha(color, 0.3));
            pr.polyline(painter, &front, true, stroke);
            pr.polyline(painter, &back, true, Stroke::new(1.0, with_alpha(color, 0.5)));
            for (f, b) in front.iter().zip(back.iter()) {
                pr.line(painter, *f, *b, Stroke::new(1.0, with_alpha(color, 0.5)));
            }
            // Field of view (Lighthouse 2.0: about 160° x 115°), faded.
            let reach = 1.4;
            let (hx, hy) = ((80f32).to_radians().tan(), (57.5f32).to_radians().tan());
            let dirs = [Vec3::new(-hx, -hy, -1.0), Vec3::new(hx, -hy, -1.0), Vec3::new(hx, hy, -1.0), Vec3::new(-hx, hy, -1.0)];
            let tips: Vec<Vec3> = dirs.iter().map(|d| at(d.normalize() * reach)).collect();
            for t in &tips {
                pr.line(painter, at(Vec3::ZERO), *t, Stroke::new(1.0, with_alpha(color, 0.16)));
            }
            pr.polyline(painter, &tips, true, Stroke::new(1.0, with_alpha(color, 0.10)));
        }
        _ => {
            if let Some(c) = pr.pt(pos) {
                painter.circle_stroke(c, 5.0, stroke);
            }
        }
    }

    if selected {
        if let Some(c) = pr.pt(pos) {
            painter.circle_stroke(c, 17.0, Stroke::new(1.5, with_alpha(p.accent, 0.9)));
            painter.circle_stroke(c, 22.0, Stroke::new(1.0, with_alpha(p.accent, 0.3)));
        }
    }
}

/// Paint a device's name tag next to `at`, in the first nearby spot that
/// doesn't cover a tag already placed, with a leader line when it had to
/// move away from the device.
fn label(painter: &Painter, p: &Palette, at: Pos2, dev: &DeviceSnapshot, selected: bool, bounds: Rect, placed: &mut Vec<Rect>) {
    let text = display_name(dev);
    let galley = painter.layout_no_wrap(text, font::semibold(11.5), if selected { p.text_strong } else { p.text });
    let size = galley.size() + vec2(14.0, 6.0);
    let candidates = [
        vec2(14.0, -24.0),
        vec2(-14.0 - size.x, -24.0),
        vec2(14.0, 8.0),
        vec2(-14.0 - size.x, 8.0),
        vec2(14.0, -24.0 - (size.y + 4.0)),
        vec2(-14.0 - size.x, -24.0 - (size.y + 4.0)),
        vec2(14.0, 8.0 + size.y + 4.0),
        vec2(-14.0 - size.x, 8.0 + size.y + 4.0),
        vec2(14.0, -24.0 - 2.0 * (size.y + 4.0)),
        vec2(14.0, 8.0 + 2.0 * (size.y + 4.0)),
    ];
    let inside = bounds.shrink(4.0);
    if !inside.contains(at) {
        // The device is out of view: no tag hanging in from the edge.
        return;
    }
    let fits = |r: &Rect| inside.contains_rect(*r) && !placed.iter().any(|o| o.expand(2.0).intersects(*r));
    let (index, rect) =
        candidates.iter().enumerate().map(|(i, off)| (i, Rect::from_min_size(at + *off, size))).find(|(_, r)| fits(r)).unwrap_or_else(|| {
            // Crowded: keep the first spot, pulled inside the view.
            let r = Rect::from_min_size(at + candidates[0], size);
            let dx = (inside.left() - r.left()).max(0.0) + (inside.right() - r.right()).min(0.0);
            let dy = (inside.top() - r.top()).max(0.0) + (inside.bottom() - r.bottom()).min(0.0);
            (0, r.translate(vec2(dx, dy)))
        });
    placed.push(rect);
    if index >= 4 {
        let anchor = pos2(at.x.clamp(rect.left(), rect.right()), at.y.clamp(rect.top(), rect.bottom()));
        painter.line_segment([at, anchor], Stroke::new(1.0, with_alpha(p.text_faint, 0.8)));
    }
    painter.rect_filled(rect, metrics::corner(6), with_alpha(p.surface, 0.92));
    painter.rect_stroke(rect, metrics::corner(6), Stroke::new(1.0, if selected { with_alpha(p.accent, 0.8) } else { p.stroke }), StrokeKind::Inside);
    painter.galley(rect.min + vec2(7.0, 3.0), galley, p.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_looks_at_the_whole_room_wherever_it_is() {
        let nothing = Camera::around(Some(&RoomSetup::default()), false);
        assert_eq!(nothing.target, Vec3::new(0.0, 0.6, 0.0));
        let mut room = RoomSetup { floor_height: Some(0.5), ..RoomSetup::default() };
        room.play_area_center = Vec3::new(4.0, 0.0, -3.0);
        room.play_area_size = glam::Vec2::new(5.0, 4.0);
        for from_above in [false, true] {
            let camera = Camera::around(Some(&room), from_above);
            assert_eq!((camera.target.x, camera.target.z), (4.0, -3.0));
            let view = Mat4::look_at_rh(camera.eye(), camera.target, Vec3::Y);
            let see = Projector { view_proj: Mat4::perspective_rh_gl(42f32.to_radians(), 1.5, 0.05, 100.0) * view, rect: Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0)) };
            for corner in room.play_area_corners() {
                let at = see.pt(Vec3::new(corner.x, 0.5, corner.y)).expect("before the camera");
                assert!(see.rect.contains(at), "{at:?}");
            }
        }
    }
}
