//! Draws the room of the VR View with every background into picture files, by
//! the graphics card's OpenGL and without a window to be seen, and checks that
//! a background is where the headset shows it, with a size and without:
//!
//! ```text
//! OVX_PAGE_PICTURES=<folder> cargo test -p openvrx-ui --lib render::pictures -- --ignored
//! ```

use std::f32::consts::PI;
use std::path::PathBuf;
use std::time::Duration;

use openvrx_assets::backgrounds::BACKGROUNDS;
use openvrx_assets::SteamVrInstall;
use openvrx_config::DomeConfig;
use winit::platform::windows::EventLoopBuilderExtWindows;

use super::*;
use crate::windows::vrview::Orbit;

const SIZE: [i32; 2] = [960, 600];

/// The middle of the room from its edge, with a square boundary.
fn scene(background: &str) -> Scene {
    let env = EnvironmentPrefs { background: background.to_owned(), ..Default::default() };
    let eye = Vec3::new(0.0, 1.7, 2.6);
    Scene {
        view: Mat4::look_at_rh(eye, Vec3::new(0.0, 1.1, 0.0), Vec3::Y),
        proj: Mat4::perspective_rh_gl(75f32.to_radians(), SIZE[0] as f32 / SIZE[1] as f32, 0.03, 400.0),
        eye,
        time: 0.0,
        colors: SceneColors::of(&env, &Default::default()),
        env,
        area: vec![[-1.5, -1.5], [1.5, -1.5], [1.5, 1.5], [-1.5, 1.5]],
        origin: Mat4::IDENTITY,
        objects: Vec::new(),
        reflections: 1.0,
    }
}

/// The same with a size, for a camera at `eye` that looks at `target`.
fn scaled(background: &str, size: f32, eye: Vec3, target: Vec3) -> Scene {
    let mut scene = scene(background);
    scene.env.dome = DomeConfig { enabled: true, size, ..DomeConfig::default() };
    Scene { view: Mat4::look_at_rh(eye, target, Vec3::Y), eye, ..scene }
}

/// Draw a picture with a colour for every direction and compare it with what
/// the processor says, in a room whose middle and front the user has moved
/// while its walls stayed.
fn compare(gl: &glow::Context, renderer: &mut Renderer) {
    let color = |d: Vec3| d.to_array().map(|part| (128.0 + 100.0 * (part * 6.0).sin()).round() as u8);
    let picture = image::RgbImage::from_fn(1024, 512, |x, y| {
        let (around, down) = (((x as f32 + 0.5) / 512.0 - 1.0) * PI, (y as f32 + 0.5) / 512.0 * PI);
        image::Rgb(color(Vec3::new(down.sin() * around.sin(), down.cos(), -down.sin() * around.cos())))
    });
    let path = std::env::temp_dir().join(format!("openvrx-directions-{}.png", std::process::id()));
    picture.save(&path).unwrap();
    let walls = [(0.5, -1.0), (3.5, -1.0), (3.5, 2.0), (0.5, 2.0)].map(Vec2::from).to_vec();
    let mut room = RoomSetup { chaperone: walls, floor_height: Some(-0.4), ..RoomSetup::default() };
    room.move_standing_origin(Vec3::new(1.0, 1.7, 0.0), 1.2);
    let (_, turned) = room.standing_origin();
    for (size, eye) in [
        // Endlessly far away.
        (None, Vec3::new(2.0, 1.6, 0.5)),
        (Some(10.0), Vec3::new(2.0, 1.6, 0.5)),
        (Some(10.0), Vec3::new(3.1, 1.3, 1.9)),
        (Some(4.0), Vec3::new(0.4, 0.2, 0.0)),
        // From outside and from above.
        (Some(3.0), Vec3::new(6.0, 1.7, 4.0)),
        (Some(3.0), Vec3::new(-1.0, 7.0, 2.0)),
    ] {
        let mut scene = scaled("dunes", size.unwrap_or_default(), eye, Vec3::new(1.5, 0.9, -0.5));
        (scene.area, scene.origin) = (play_area(&room), origin(&room));
        (scene.env.panorama, scene.env.grid, scene.env.play_area) = (Some(path.clone()), false, false);
        scene.env.dome.enabled = size.is_some();
        let pixels = draw(gl, renderer, &scene);
        let dome = scene.env.dome.dome();
        assert_eq!(dome.is_some(), size.is_some());
        let expected = |x: i32, y: i32| {
            let on_screen = Vec3::new((x as f32 + 0.5) / SIZE[0] as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / SIZE[1] as f32 * 2.0, -1.0);
            let look = scene.view.inverse().transform_vector3(on_screen / Vec3::new(scene.proj.x_axis.x, scene.proj.y_axis.y, 1.0)).normalize();
            // From the middle of the room, towards its front.
            let [from, look] = [eye - Vec3::X, look].map(|seen| turned.inverse() * seen);
            let seen = dome.map_or(look, |dome| dome.direction(from, look));
            (seen.distance(look) < 1e-4, color(seen))
        };
        let mut compared = 0;
        for (x, y) in (4..SIZE[0] - 4).step_by(23).flat_map(|x| (4..SIZE[1] - 4).step_by(17).map(move |y| (x, y))) {
            let (beyond, here) = expected(x, y);
            // From outside its edge can be seen, where a pixel shows some of
            // both sides.
            let beside = [(x - 4, y), (x + 4, y), (x, y - 4), (x, y + 4)].map(|(x, y)| expected(x, y));
            if beside.iter().any(|(other, c)| *other != beyond || c.iter().zip(here).any(|(a, b)| a.abs_diff(b) > 40)) {
                continue;
            }
            let found = &pixels[((y * SIZE[0] + x) * 3) as usize..][..3];
            assert!(found.iter().zip(here).all(|(a, b)| a.abs_diff(b) <= 4), "{size:?} m from {eye}, {x} {y}: {found:?}, expected {here:?}");
            compared += 1;
        }
        assert!(compared > 800, "{size:?} m from {eye}: {compared} pixels");
    }
    std::fs::remove_file(path).unwrap();
}

/// What the spectator sees of a play area, which must be the same wherever
/// the tracking has its own middle, front and floor.
fn spectator(gl: &glow::Context, renderer: &mut Renderer) -> Vec<u8> {
    let here = RoomSetup { play_area_size: Vec2::new(2.0, 1.5), floor_height: Some(0.0), ..RoomSetup::default() };
    let there = RoomSetup { play_area_center: Vec3::new(0.6, 0.0, -2.6), play_area_yaw: -2.9, floor_height: Some(-0.9), ..here.clone() };
    let [here, there] = [here, there].map(|room| {
        let origin = origin(&room);
        let (view, eye) = Orbit::default().in_room(origin);
        let mut scene = Scene { view, eye, origin, area: play_area(&room), ..scene("dunes") };
        // Its lines are those of the tracking.
        scene.env.grid = false;
        draw(gl, renderer, &scene)
    });
    let unlike = here.iter().zip(&there).filter(|(a, b)| a.abs_diff(**b) > 6).count();
    assert!(unlike < here.len() / 1000, "{unlike} of {} parts of the picture", here.len());
    there
}

/// Draw `scene` once its background is there.  Returns rows of RGB from the
/// top.
fn draw(gl: &glow::Context, renderer: &mut Renderer, scene: &Scene) -> Vec<u8> {
    let [width, height] = SIZE;
    // SAFETY: the context is current on this thread, and the names used here
    // were made here.
    unsafe {
        let made = [glow::COLOR_ATTACHMENT0, glow::DEPTH_ATTACHMENT].map(|part| {
            let buffer = gl.create_renderbuffer().unwrap();
            let format = if part == glow::DEPTH_ATTACHMENT { glow::DEPTH_COMPONENT24 } else { glow::RGBA8 };
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(buffer));
            gl.renderbuffer_storage(glow::RENDERBUFFER, format, width, height);
            (part, buffer)
        });
        let canvas = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(canvas));
        for (part, buffer) in made {
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, part, glow::RENDERBUFFER, Some(buffer));
        }
        assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
        gl.viewport(0, 0, width, height);
        // Without optimizations a background takes some seconds.
        for _ in 0..1200 {
            renderer.paint(gl, scene);
            let stats = renderer.stats.lock().unwrap();
            assert_eq!((stats.failure.as_deref(), stats.panorama_problem.as_deref()), (None, None));
            if scene.env.background.is_empty() || renderer.panorama.shown().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(renderer.panorama.shown().is_some(), !scene.env.background.is_empty());
        renderer.paint(gl, scene);
        let mut pixels = vec![0; (width * height * 4) as usize];
        gl.read_pixels(0, 0, width, height, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
        assert_eq!(gl.get_error(), glow::NO_ERROR);
        assert!(pixels.chunks_exact(4).all(|p| p[3] == 255), "the view stays opaque in its window");
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.delete_framebuffer(canvas);
        for (_, buffer) in made {
            gl.delete_renderbuffer(buffer);
        }
        pixels.chunks_exact(width as usize * 4).rev().flat_map(|row| row.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]])).collect()
    }
}

#[test]
#[ignore = "needs a graphics card, and makes pictures"]
fn the_room_is_drawn_with_every_background() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let mut options = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_visible(false), ..Default::default() };
    options.event_loop_builder = Some(Box::new(|builder| {
        builder.with_any_thread(true);
    }));
    // The window is never opened: the pictures are made before it would be.
    let ended = eframe::run_native(
        "openvrx-view-pictures",
        options,
        Box::new(move |cc| {
            let gl = cc.gl.as_ref().expect("eframe draws with OpenGL");
            let mut renderer = Renderer::new(Arc::new(AssetLibrary::new(SteamVrInstall::default())));
            let below = |pixels: &[u8]| pixels[pixels.len() * 9 / 10..].iter().map(|&p| u64::from(p)).sum::<u64>();
            compare(gl, &mut renderer);
            let save = |name: &str, pixels: &[u8]| {
                let file = folder.join(format!("vr-view-{name}.png"));
                image::save_buffer(file, pixels, SIZE[0] as u32, SIZE[1] as u32, image::ExtendedColorType::Rgb8)
            };
            save("spectator", &spectator(gl, &mut renderer))?;
            let plain = draw(gl, &mut renderer, &scene(""));
            for name in BACKGROUNDS.iter().map(|b| b.name).chain([""]) {
                let pixels = draw(gl, &mut renderer, &scene(name));
                assert!(name.is_empty() || below(&pixels) != below(&plain), "the ground of {name} is seen");
                save(if name.is_empty() { "plain" } else { name }, &pixels)?;
            }
            // With a size: from the edge of the play area, from as far away as
            // the camera of the VR View goes, and a small one from outside.
            let stock = DomeConfig::default().size;
            let chest = Vec3::new(0.0, 1.0, 0.0);
            for background in ["mountain_night", "blue_hour"] {
                for (name, size, eye) in [
                    ("near", stock, Vec3::new(1.5, 1.7, 2.0)),
                    ("far", stock, Vec3::new(7.9, 5.9, 10.4)),
                    ("small", 4.0, Vec3::new(3.0, 2.6, 6.0)),
                ] {
                    let pixels = draw(gl, &mut renderer, &scaled(background, size, eye, chest));
                    save(&format!("scaled-{name}-{background}"), &pixels)?;
                }
            }
            Err("done".into())
        }),
    );
    let ended = ended.expect_err("it ends itself").to_string();
    assert!(ended.contains("done"), "{ended}");
}
