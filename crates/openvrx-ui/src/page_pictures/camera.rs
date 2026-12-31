//! Pictures of the window with the headset's camera, and of the Camera page.

use glam::Vec3;
use openvrx_config::CameraEyes;
use openvrx_core::camera::{Bend, Lens};
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::protocol::{CameraPart, CameraStatus};
use openvrx_ipc::shared::{camera_block_name, MirrorBlock, SharedBlock};

use super::*;
use crate::windows::camera::CameraWindow;

/// A lens like those of the Index.
fn lens() -> Lens {
    Lens::from_pixels([415.0; 2], [476.0, 484.0], [960; 2], Bend::Fisheye([0.19, 0.03, -0.2, 0.08])).unwrap()
}

/// What two such cameras see of a wall of square tiles.
fn tiles(lens: &Lens) -> Vec<u8> {
    let mut one = Vec::with_capacity(960 * 960);
    // From the radius to the angle.
    let steps: Vec<f32> = (0..=2000).map(|i| lens.radius(i as f32 / 2000.0 * lens.limit())).collect();
    for y in 0..960 {
        for x in 0..960 {
            let across = ((x as f32 + 0.5) / 960.0 - lens.center[0]) / lens.focal[0];
            let up = (lens.center[1] - (y as f32 + 0.5) / 960.0) / lens.focal[1];
            let radius = across.hypot(up).max(1e-6);
            let angle = steps.partition_point(|r| *r < radius) as f32 / 2000.0 * lens.limit();
            let d = Vec3::new(across / radius * angle.sin(), up / radius * angle.sin(), -angle.cos());
            let (x, y) = (d.x / -d.z, d.y / -d.z);
            let joint = [x, y].iter().any(|v| (v * 4.0 - (v * 4.0).round()).abs() < 0.06);
            let light = 1.0 / (1.0 + 0.25 * radius * radius);
            one.push(if joint { [225.0 * light; 3] } else { [96.0 * light, 122.0 * light, 118.0 * light] }.map(|v| v as u8));
        }
    }
    one.chunks_exact(960).flat_map(|row| row.iter().chain(row)).flat_map(|p| [p[0], p[1], p[2], 255]).collect()
}

/// Run it with `OPENVRX_INSTANCE` set to a name of its own.
#[test]
#[ignore = "only makes pictures"]
fn camera_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    assert!(!openvrx_ipc::protocol::instance_suffix().is_empty(), "set OPENVRX_INSTANCE: this must not stand in for the real runtime");
    let gpu = Gpu::new(Adapter::Software).unwrap();
    // The window is a new one for each frame here.
    let window = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ui.spacing_mut().item_spacing.y = 0.0;
        CameraWindow::default().show(ui, ctx);
    };
    let mut prefs = Prefs::default();
    let mut save = |status: Option<CameraStatus>, eyes, of, name: &str| {
        let mut model = Model::default();
        (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
        model.live.camera = status.map(Ok);
        prefs.camera_window.eyes = eyes;
        picture(&gpu, &mut prefs, &model, of, &folder.join(format!("pc-camera-{name}.png")));
    };
    let lens = lens();
    let part = |part, lens: Option<Lens>| CameraPart { part, lens: lens.map(Into::into) };
    let views = |lens| vec![part([0.0, 0.0, 0.5, 1.0], lens), part([0.5, 0.0, 1.0, 1.0], lens)];
    let live = CameraStatus {
        present: true,
        allowed: true,
        streaming: true,
        format: Some("YUYV16".into()),
        rate: 54.0,
        size: Some([1920, 960]),
        cameras: 2,
        knows_view: true,
        views: views(Some(lens)),
        ..CameraStatus::default()
    };
    let none = CameraStatus { problem: Some("The headset's driver offers no camera.".into()), ..CameraStatus::default() };
    save(Some(none), CameraEyes::Both, Of::Window(window), "window-none");
    save(Some(CameraStatus { allowed: false, streaming: false, ..live.clone() }), CameraEyes::Both, Of::Window(window), "window-off");
    let busy = "the camera runs, but its driver sends no pictures. Another program may be using it; if not, plugging the headset in again can help";
    let failed = CameraStatus { problem: Some(busy.into()), streaming: false, ..live.clone() };
    save(Some(failed), CameraEyes::Both, Of::Window(window), "window-failed");
    save(Some(live.clone()), CameraEyes::Both, Of::Page(Page::Camera, 0.0), "page");

    let block = SharedBlock::<MirrorBlock>::create(&camera_block_name()).unwrap();
    block.publish();
    let rgba = tiles(&lens);
    std::thread::scope(|scope| {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            while stopped.recv_timeout(Duration::from_millis(100)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                MirrorBlock::publish(&block, 1920, 960, shared_now_ns(), |pixels| pixels.copy_from_slice(&rgba));
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        let choice = egui::pos2(SIZE.x * 0.5, 30.0);
        save(Some(live.clone()), CameraEyes::Both, Of::Window(window), "window-both");
        save(Some(live.clone()), CameraEyes::Both, Of::Pointed(choice, window), "window-both-choice");
        save(Some(live.clone()), CameraEyes::Left, Of::Pointed(choice, window), "window-left-choice");
        save(Some(CameraStatus { views: views(None), ..live }), CameraEyes::Both, Of::Window(window), "window-as-it-is");
        drop(stop);
    });
}
