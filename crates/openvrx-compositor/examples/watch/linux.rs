//! With the processor: there are no shaders of Vulkan for a test program.

use std::time::Duration;

use glam::{Mat4, Vec2, Vec3};
use openvrx_client::graphics::OpenSwapchain;

use crate::common::Program;
use crate::scene::{Object, SKY};

/// Time the processor has spent on this program so far.
pub fn processor_time() -> Duration {
    // SAFETY: plain call for this process that fills in one structure of numbers.
    let used = unsafe {
        let mut used = std::mem::zeroed::<libc::rusage>();
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, &mut used), 0, "every process may ask that");
        used
    };
    let time = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    time(used.ru_utime) + time(used.ru_stime)
}

/// The images are this much smaller than the headset wants them, both ways.
const COARSE: u32 = 4;
/// Where the light comes from.
const LIGHT: Vec3 = Vec3::new(0.4, 0.8, 0.45);

/// What the program draws with.
pub struct Brush {
    size: [u32; 2],
    threads: usize,
    /// Linear light in 4096 steps, as an image keeps it.
    encoded: Vec<u8>,
}

/// A box and the way into it.
struct Hit<'a> {
    object: &'a Object,
    inside: Mat4,
}

impl Hit<'_> {
    /// How far away the box is on a line, and the side that is seen there.
    fn along(&self, from: Vec3, way: Vec3) -> Option<(f32, Vec3)> {
        let (from, way) = (self.inside.transform_point3(from), self.inside.transform_vector3(way));
        let (a, b) = ((Vec3::splat(-0.5) - from) / way, (Vec3::splat(0.5) - from) / way);
        let (near, far) = (a.min(b), a.max(b));
        let first = near.max_element();
        if first <= 0.0 || first > far.min_element() {
            return None;
        }
        let side = if near.x == first { Vec3::X } else if near.y == first { Vec3::Y } else { Vec3::Z };
        Some((first, -side * way.signum()))
    }
}

impl Brush {
    /// How large its images are for a headset that wants them like this.
    pub fn size(wanted: [u32; 2]) -> [u32; 2] {
        wanted.map(|side| (side / COARSE).max(1))
    }

    /// For images of this size.
    pub fn new(_: &Program, size: [u32; 2]) -> Self {
        let gamma = |c: f32| if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).div_ceil(2);
        Self { size, threads, encoded: (0..4096).map(|i| (gamma(i as f32 / 4095.0) * 255.0).round() as u8).collect() }
    }

    /// The colour on a line.
    fn color(&self, hits: &[Hit], from: Vec3, way: Vec3) -> [u8; 4] {
        let seen = hits.iter().filter_map(|hit| hit.along(from, way).map(|(far, side)| (far, side, hit.object)));
        let color = match seen.min_by(|a, b| a.0.total_cmp(&b.0)) {
            None => Vec3::from_slice(&SKY),
            Some((far, side, object)) => {
                let [r, g, b, squares] = object.color;
                let light = 0.25 + 0.75 * object.placement.transform_vector3(side).normalize().dot(LIGHT.normalize()).max(0.0);
                let at = from + way * far;
                let dark = squares > 0.0 && ((at.x / squares).floor() + (at.z / squares).floor()).rem_euclid(2.0) >= 1.0;
                Vec3::new(r, g, b) * light * if dark { 0.45 } else { 1.0 }
            }
        };
        let [r, g, b] = color.to_array().map(|c| self.encoded[(c.clamp(0.0, 1.0) * 4095.0) as usize]);
        [r, g, b, 255]
    }

    /// Draw an eye's image.
    pub fn draw(&self, program: &Program, chain: &OpenSwapchain, image: u32, slice: u32, clip_from_room: Mat4, objects: &[Object]) {
        let hits: Vec<_> = objects.iter().map(|object| Hit { object, inside: object.placement.inverse() }).collect();
        let room_from_clip = clip_from_room.inverse();
        let size = Vec2::new(self.size[0] as f32, self.size[1] as f32);
        let mut pixels = vec![0; self.size[0] as usize * self.size[1] as usize * 4];
        let row_bytes = self.size[0] as usize * 4;
        let rows = (self.size[1] as usize).div_ceil(self.threads);
        std::thread::scope(|threads| {
            for (part, pixels) in pixels.chunks_mut(rows * row_bytes).enumerate() {
                let hits = &hits;
                threads.spawn(move || {
                    for (row, pixels) in pixels.chunks_exact_mut(row_bytes).enumerate() {
                        for (column, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            let at = Vec2::new(column as f32 + 0.5, (part * rows + row) as f32 + 0.5) / size * 2.0 - 1.0;
                            let [near, far] = [0.0, 1.0].map(|depth| room_from_clip.project_point3(Vec3::new(at.x, -at.y, depth)));
                            *pixel = self.color(hits, near, (far - near).normalize());
                        }
                    }
                });
            }
        });
        program.card.put(chain, image, slice, &pixels);
    }
}
