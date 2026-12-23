use openvrx_core::camera::Bend;
use openvrx_ipc::protocol::CameraLens;

use super::*;

/// A lens like those of the Index.
fn lens(center: [f32; 2]) -> Lens {
    Lens::from_pixels([415.0; 2], center, [960; 2], Bend::Fisheye([0.19, 0.03, -0.2, 0.08])).unwrap()
}

fn stereo() -> CameraStatus {
    let part = |part, center| CameraPart { part, lens: Some(CameraLens::from(lens(center))) };
    let views = vec![part([0.0, 0.0, 0.5, 1.0], [474.0, 486.0]), part([0.5, 0.0, 1.0, 1.0], [483.0, 477.0])];
    CameraStatus { present: true, allowed: true, streaming: true, cameras: 2, knows_view: true, views, ..CameraStatus::default() }
}

#[test]
fn an_empty_window_says_why() {
    let title = |view, camera: Option<&Result<CameraStatus, String>>, waited| missing(view, camera, waited, true).title;
    assert_eq!(title(RuntimeView::Stopped, None, 0.0), "The runtime isn't running");
    assert_eq!(title(RuntimeView::Running, None, 0.0), "Asking the runtime about the camera");
    let none = Ok(CameraStatus { problem: Some("Its driver offers none.".into()), ..CameraStatus::default() });
    let said = missing(RuntimeView::Running, Some(&none), 0.0, true);
    assert_eq!((said.title.as_str(), said.text.as_str(), said.switched_off), ("There is no camera", "Its driver offers none.", false));
    let off = Ok(CameraStatus { allowed: false, ..stereo() });
    assert!(missing(RuntimeView::Running, Some(&off), 9.0, true).switched_off);
    let broken = Ok(CameraStatus { problem: Some("It stopped.".into()), ..stereo() });
    assert_eq!(title(RuntimeView::Running, Some(&broken), 9.0), "The camera can't be used");
    let fine = Ok(stereo());
    assert_eq!(title(RuntimeView::Running, Some(&fine), 0.5), "The camera is starting");
    assert_eq!(title(RuntimeView::Running, Some(&fine), 9.0), "The camera sends no picture");
    assert_eq!(missing(RuntimeView::Running, Some(&fine), 9.0, false).title, "The camera's picture can't be shown here");
}

#[test]
fn pictures_keep_their_shape_in_every_window() {
    for window in [vec2(1000.0, 300.0), vec2(300.0, 1000.0), vec2(640.0, 480.0)] {
        let full = Rect::from_min_size(pos2(10.0, 50.0), window);
        let sizes = [vec2(2.4, 2.0), vec2(2.2, 2.1)];
        let rects = places(full, &sizes);
        for (rect, size) in rects.iter().zip(sizes) {
            assert!(full.expand(0.01).contains_rect(*rect), "{rect:?} in {full:?}");
            assert!((rect.width() / rect.height() - size.x / size.y).abs() < 1e-3);
        }
        assert!((rects[1].left() - rects[0].right() - GAP).abs() < 1e-3);
        assert!((rects[0].width() / 2.4 - rects[1].width() / 2.2).abs() < 1e-3, "both in the same scale");
    }
    assert!(places(Rect::ZERO, &[Vec2::ZERO]).is_empty());
}

#[test]
fn without_a_lens_the_picture_has_the_shape_of_its_pixels() {
    let mut status = stereo();
    status.views[1].lens = None;
    let views = views(&status, vec2(1280.0, 480.0));
    assert!(views.iter().all(|view| view.lens.is_none()), "never one straight and the other bent");
    assert!((views[0].size.x / views[0].size.y - 640.0 / 480.0).abs() < 1e-4);
    // A runtime that says nothing about its cameras: the whole picture.
    let whole = super::views(&CameraStatus::default(), vec2(612.0, 460.0));
    assert!((whole[0].size.x / whole[0].size.y - 612.0 / 460.0).abs() < 1e-4);
    assert_eq!(seen_at(&whole[0], vec2(0.5, 0.5)), pos2(0.5, 0.5));
}

#[test]
fn each_place_shows_what_is_in_that_direction() {
    let status = stereo();
    let views = views(&status, vec2(1920.0, 960.0));
    for (i, view) in views.iter().enumerate() {
        let (lens, fov) = view.lens.unwrap();
        for at in [vec2(0.0, 0.0), vec2(0.3, 0.8), vec2(1.0, 0.5), vec2(1.0, 1.0)] {
            let uv = seen_at(view, at);
            let camera = pos2(uv.x * 2.0 - i as f32, uv.y);
            let [x, y] = lens.project(Vec3::new(fov.left + at.x * fov.width(), fov.up - at.y * fov.height(), -1.0)).unwrap();
            assert!((camera - pos2(x, y)).length() < 3e-3, "{camera:?} for {x}, {y}");
            assert!(uv.x > i as f32 * 0.5 && uv.x < i as f32 * 0.5 + 0.5, "never the other camera's part");
        }
        // Between the corners of the pieces the picture is hardly off.
        let step = 1.0 / PIECES as f32;
        for at in [vec2(0.0, 0.0), vec2(0.5, 0.0), vec2(1.0 - step, 1.0 - step)] {
            let [a, b] = [at, at + Vec2::splat(step)].map(|at| seen_at(view, at));
            let middle = seen_at(view, at + Vec2::splat(step / 2.0));
            let off = (a.lerp(b, 0.5) - middle) * vec2(1920.0, 960.0);
            assert!(off.length() < 0.5, "{off:?} pixels");
        }
    }
}

#[cfg(windows)]
#[test]
fn the_camera_is_asked_for_only_while_the_window_is_open() {
    use openvrx_core::time::shared_now_ns;
    use openvrx_ipc::shared::{MirrorBlock, SharedBlock};

    let name = format!("Local\\OpenVRX.Test.CameraWindow.{}", std::process::id());
    let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
    block.publish();
    // What somebody saw here long ago isn't live.
    assert!(MirrorBlock::publish(&block, 2, 2, 1, |pixels| pixels.fill(50)));
    let ctx = egui::Context::default();
    let mut pictures = Pictures::default();
    pictures.update(&ctx, &name, 0.0);
    assert!(pictures.connected() && pictures.newest(0.0).is_none());
    assert!(block.wanted(shared_now_ns()).is_some());
    assert!(MirrorBlock::publish(&block, 4, 2, shared_now_ns(), |pixels| pixels.fill(90)));
    pictures.update(&ctx, &name, 0.1);
    assert_eq!(pictures.newest(0.1).map(|texture| texture.size()), Some([4, 2]));
    assert!(pictures.newest(5.0).is_none(), "nothing new for seconds");
    assert!((pictures.waited(5.0) - 4.9).abs() < 1e-9);
    pictures.close();
    assert!(block.wanted(shared_now_ns()).is_none(), "off at once");
    assert!(pictures.newest(0.1).is_none(), "nothing is kept");
}
