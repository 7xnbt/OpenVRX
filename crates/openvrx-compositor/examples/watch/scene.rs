//! A small VR program with something to look at: a chequered floor, coloured
//! posts at different distances, and two cubes that move.  It draws as `system`
//! can, and otherwise like any other program.

use std::time::{Duration, Instant};

use glam::{Mat4, Quat, Vec3};
use openvrx_client::graphics::OpenSwapchain;
use openvrx_client::ClientError;
use openvrx_core::display::Eye;
use openvrx_ipc::session::SwapchainRequest;
use openvrx_ipc::shared::FrameSubmission;

use crate::common::{Program, RGBA8_SRGB, SECOND, WHOLE};
use crate::system::Brush;

/// What is behind everything, as linear light.
pub const SKY: [f32; 4] = [0.05, 0.07, 0.12, 1.0];

/// A box: a unit cube, placed and stretched.
pub struct Object {
    pub placement: Mat4,
    /// Its fourth number is the side of the squares of a pattern in metres, 0 for
    /// none.
    pub color: [f32; 4],
}

impl Object {
    fn new(size: Vec3, turned: Quat, at: Vec3, [r, g, b]: [f32; 3]) -> Self {
        Self { placement: Mat4::from_scale_rotation_translation(size, turned, at), color: [r, g, b, 0.0] }
    }
}

/// What is there after some seconds.
fn objects(seconds: f32) -> Vec<Object> {
    const COLORS: [[f32; 3]; 6] = [[0.9, 0.12, 0.08], [0.95, 0.5, 0.05], [0.9, 0.8, 0.12], [0.1, 0.6, 0.2], [0.1, 0.35, 0.9], [0.5, 0.15, 0.75]];
    let mut floor = Object::new(Vec3::new(40.0, 0.02, 40.0), Quat::IDENTITY, Vec3::new(0.0, -0.01, 0.0), [0.32, 0.42, 0.5]);
    floor.color[3] = 0.5;
    let mut objects = vec![floor];
    for i in 0..18 {
        let angle = i as f32 * std::f32::consts::TAU / 18.0;
        let far = 3.0 + (i % 3) as f32 * 2.5;
        let at = Vec3::new(angle.sin() * far, 0.6, -angle.cos() * far);
        objects.push(Object::new(Vec3::new(0.25, 1.2, 0.25), Quat::IDENTITY, at, COLORS[i % 6]));
    }
    let middle = Vec3::new(0.0, 1.45, -1.6);
    let turned = Quat::from_rotation_y(seconds) * Quat::from_rotation_x(0.6);
    objects.push(Object::new(Vec3::splat(0.35), turned, middle, COLORS[0]));
    let orbit = Vec3::new((seconds * 1.7).cos(), 0.25 * (seconds * 2.3).sin(), (seconds * 1.7).sin()) * 0.7;
    objects.push(Object::new(Vec3::splat(0.12), Quat::from_rotation_z(seconds * 2.0), middle + orbit, COLORS[2]));
    objects
}

/// Draw one frame after the other until `keep_going` says no or the runtime
/// asks the program to quit.  Returns when each ticket was issued.
pub fn run(program: &Program, keep_going: impl Fn() -> bool) -> std::result::Result<Vec<u64>, ClientError> {
    let views = program.views();
    let [width, height] = Brush::size(views.render_size);
    let chain: OpenSwapchain = program.open(SwapchainRequest { width, height, ..views.swapchain(RGBA8_SRGB) });
    let brush = Brush::new(program, [width, height]);
    let (start, mut issued) = (Instant::now(), Vec::new());
    while keep_going() && !program.session.should_quit() {
        let ticket = program.session.wait_frame(2 * SECOND)?;
        program.session.begin_frame(ticket.index);
        issued.push(ticket.issued_ns);
        let mut submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, ..Default::default() };
        if ticket.should_render != 0 {
            let head = program.head(&ticket);
            let objects = objects(start.elapsed().as_secs_f32());
            let image = chain.swapchain.next_image(Duration::from_secs(2))?;
            for eye in Eye::BOTH {
                let clip_from_room = views.fov[eye.index()].projection(0.05, 100.0) * views.eye_pose(eye, &head).matrix().inverse();
                brush.draw(program, &chain, image, eye.index() as u32, clip_from_room, &objects);
            }
            submission.fence_value = program.session.signal(&program.graphics)?;
            let images = [chain.swapchain.image_ref(image, 0), chain.swapchain.image_ref(image, 1)];
            submission.push(views.projection_layer(images, [WHOLE; 2], &head, 0));
        }
        program.session.submit(submission);
    }
    Ok(issued)
}
