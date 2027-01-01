//! The images a program draws into: formats, parts of them, and what happens
//! to them while a frame is shown.

use openvrx_ipc::formats::{self, BGRA8, BGRA8_SRGB, RG11B10F, RGB10A2, RGBA16F, RGBA8, RGBA8_SRGB};
use openvrx_ipc::shared::Layer;
use openvrx_openxr::sys::*;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS};

use crate::app::{layer, link, App, Canvas, Wants};
use crate::call;
use crate::host::{play, Setup};
#[cfg(windows)]
use crate::painter::d3d11;
use crate::painter::{Drawing, Part};
use crate::world::World;
use crate::xr::ok;

/// A colour whose parts are all different, as linear light.  None of them is
/// half way between two steps of a format, where graphics cards differ.
const COLOUR: [f32; 4] = [1.0, 0.25, 0.125, 1.0];

/// The bytes of [`COLOUR`] in a `DXGI_FORMAT`, worked out by hand.
fn bytes_of(format: u32) -> Vec<u8> {
    match format {
        // The gamma curve makes 137 of a quarter and 99 of an eighth.
        RGBA8_SRGB => vec![255, 137, 99, 255],
        BGRA8_SRGB => vec![99, 137, 255, 255],
        RGBA8 => vec![255, 64, 32, 255],
        BGRA8 => vec![32, 64, 255, 255],
        // Half floats: 1, 0.25, 0.125 and 1.
        RGBA16F => vec![0x00, 0x3c, 0x00, 0x34, 0x00, 0x30, 0x00, 0x3c],
        // Ten bits each, red in the lowest ones, then two for alpha.
        RGB10A2 => (3u32 << 30 | 128 << 20 | 256 << 10 | 1023).to_le_bytes().to_vec(),
        // Small floats: the exponents 0, -2 and -3 with a bias of 15.
        RG11B10F => (12u32 << 27 | 13 << 17 | 15 << 6).to_le_bytes().to_vec(),
        other => panic!("nobody has worked out format {other}"),
    }
}

/// Show an image on a sign in front of the user.  Returns what arrived.
#[track_caller]
fn show(world: &World, app: &App, canvas: &Canvas, slice: u32, next: *mut std::ffi::c_void) -> Layer {
    let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
    let sign = XrCompositionLayerQuad {
        next,
        space,
        sub_image: canvas.sub_image(slice),
        pose: crate::app::pose([0.0, 0.0, -1.0], glam::Quat::IDENTITY),
        size: XrExtent2Df { width: 1.0, height: 1.0 },
        ..Default::default()
    };
    let frame = app.begin_frame();
    app.end_frame(&frame, &[layer(&sign)]);
    let arrived = world.frame(frame.predicted_display_time);
    ok(call!(app.xr.xrDestroySpace(space)));
    let [shown] = arrived.layers() else { panic!("{} layers arrived", arrived.layer_count) };
    *shown
}

/// Every format the runtime offers can be drawn in, and the compositor sees
/// the same colour in all of them.
pub fn every_format(world: &World, drawing: Drawing) {
    let mut app = App::focused(&Wants::default(), drawing);
    let offered = app.formats();
    let same_as: Vec<u32> = offered.iter().map(|format| app.painter().dxgi(*format)).collect();
    assert_eq!(same_as[0], RGBA8_SRGB, "programs that don't care take the first one");
    assert!(same_as.iter().any(|format| formats::find(*format).is_some_and(|format| format.depth)), "one for depth");
    for (format, dxgi) in offered.into_iter().zip(same_as) {
        app.poll();
        let info = app.canvas_info([24, 16, 1], format);
        let canvas = app.create(&info);
        assert!(canvas.images.len() >= 2 && canvas.images.iter().all(|image| *image != 0), "{:?}", canvas.images);
        if formats::find(dxgi).expect("a format that can be shared").depth {
            let index = app.acquire(&canvas);
            let part = Part { image: canvas.images[index as usize], format, slice: 0, mip: 0, rect: [0, 0, 24, 16] };
            app.painter().fill_depth(&part, 0.5);
            app.release(&canvas);
            continue;
        }
        app.paint(&canvas, &[(0, [0, 0, 24, 16], COLOUR)]);
        let shown = show(world, &app, &canvas, 0, std::ptr::null_mut());
        assert_eq!(canvas.seen_at(world, &shown.views[0], [0.5, 0.5]), bytes_of(dxgi), "DXGI_FORMAT {dxgi}");
    }
    app.leave();
}

/// Images can have slices and smaller copies of themselves.
pub fn slices_and_levels(world: &World, drawing: Drawing) {
    let mut app = App::focused(&Wants::default(), drawing);
    app.poll();
    let info = XrSwapchainCreateInfo { mip_count: 3, ..app.canvas_info([64, 32, 4], app.painter().colour_format()) };
    let canvas = app.create(&info);
    let image = canvas.images[app.acquire(&canvas) as usize];
    let shade = |slice: u32, mip: u32| (slice * 3 + mip) as f32 / 20.0;
    for slice in 0..4 {
        for mip in 0..3 {
            let part = Part { image, format: canvas.format, slice, mip, rect: [0, 0, 64 >> mip, 32 >> mip] };
            app.painter().fill(&part, [shade(slice, mip); 4]);
        }
    }
    app.release(&canvas);
    for slice in [3, 0] {
        let shown = show(world, &app, &canvas, slice, std::ptr::null_mut());
        assert_eq!(shown.views[0].image.slice, slice);
        // The gamma curve, for colours that aren't close to black.
        let value = shade(slice, 0);
        let wanted = if value == 0.0 { 0.0 } else { (1.055 * value.powf(1.0 / 2.4) - 0.055) * 255.0 };
        for place in [[0.0, 0.0], [1.0, 1.0]] {
            let found = canvas.seen_at(world, &shown.views[0], place);
            assert!((f32::from(found[0]) - wanted).abs() <= 1.0, "slice {slice}: {found:?} instead of {wanted}");
        }
    }
    app.leave();
}

#[test]
fn images_take_turns() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.poll();
        let canvas = app.canvas([16, 16, 1]);
        assert_eq!(canvas.images.len(), 4);
        // A frame shows what was drawn last; until something new is drawn it
        // stays the same.
        let mut turns = Vec::new();
        for shade in 1..=8u8 {
            turns.push(app.acquire(&canvas));
            let image = canvas.images[turns[turns.len() - 1] as usize];
            let part = Part { image, format: canvas.format, slice: 0, mip: 0, rect: [0, 0, 16, 16] };
            app.painter().fill(&part, [0.0, 0.0, 0.0, f32::from(shade) / 255.0]);
            app.release(&canvas);
            for _ in 0..2 {
                let shown = show(world, &app, &canvas, 0, std::ptr::null_mut());
                assert_eq!(shown.views[0].image.image, turns[turns.len() - 1]);
                assert_eq!(canvas.seen_at(world, &shown.views[0], [0.5, 0.5]), [0, 0, 0, shade]);
            }
        }
        assert_eq!(turns, [0, 1, 2, 3, 0, 1, 2, 3]);
        app.leave();
    });
}

#[test]
fn a_static_image_is_drawn_once() {
    play(Setup { careless: true, ..Default::default() }, |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.poll();
        let info = app.canvas_info([16, 16, 1], app.painter().colour_format());
        let canvas = app.create(&XrSwapchainCreateInfo { create_flags: XR_SWAPCHAIN_CREATE_STATIC_IMAGE_BIT, ..info });
        assert_eq!(canvas.images.len(), 1);
        app.paint(&canvas, &[(0, [0, 0, 16, 16], COLOUR)]);
        for _ in 0..3 {
            let shown = show(world, &app, &canvas, 0, std::ptr::null_mut());
            assert_eq!(canvas.seen_at(world, &shown.views[0], [0.5, 0.5]), bytes_of(RGBA8_SRGB));
        }
        let mut index = 0;
        let again = call!(app.xr.xrAcquireSwapchainImage(canvas.swapchain, std::ptr::null(), &mut index));
        assert_eq!(again, XrResult::ERROR_CALL_ORDER_INVALID);
        app.leave();
    });
}

#[cfg(windows)]
#[test]
fn images_can_be_written_by_compute_shaders() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.poll();
        let info = app.canvas_info([16, 16, 2], app.painter().colour_format());
        let usually = app.create(&info);
        let canvas = app.create(&XrSwapchainCreateInfo { usage_flags: info.usage_flags | XR_SWAPCHAIN_USAGE_UNORDERED_ACCESS_BIT, ..info });
        let binds = |canvas: &Canvas| d3d11::describe(canvas.images[0]).BindFlags;
        let (drawn, written) = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0, D3D11_BIND_UNORDERED_ACCESS.0);
        assert_eq!((binds(&usually), binds(&canvas)), (drawn as u32, (drawn | written) as u32));
        // Shaders write the bytes as they are: views of this kind can't be
        // gamma-encoded.
        let image = canvas.images[app.acquire(&canvas) as usize];
        d3d11::write_unordered(&Part { image, format: i64::from(RGBA8), slice: 1, mip: 0, rect: [0, 0, 16, 16] }, COLOUR);
        app.release(&canvas);
        let shown = show(world, &app, &canvas, 1, std::ptr::null_mut());
        assert_eq!(canvas.seen_at(world, &shown.views[0], [0.5, 0.5]), bytes_of(RGBA8));
        app.leave();
    });
}

/// Vulkan has gamma-encoded images that compute shaders can write only if they
/// are said to be used in other ways too.  Such ones are drawn in like others.
#[cfg(not(windows))]
#[test]
fn images_for_compute_shaders_are_like_others() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        for format in app.formats() {
            let dxgi = app.painter().dxgi(format);
            if formats::find(dxgi).is_none_or(|format| format.depth) {
                continue;
            }
            app.poll();
            let info = app.canvas_info([16, 16, 2], format);
            let canvas = app.create(&XrSwapchainCreateInfo { usage_flags: info.usage_flags | XR_SWAPCHAIN_USAGE_UNORDERED_ACCESS_BIT, ..info });
            app.paint(&canvas, &[(1, [0, 0, 16, 16], COLOUR)]);
            let shown = show(world, &app, &canvas, 1, std::ptr::null_mut());
            assert_eq!(canvas.seen_at(world, &shown.views[0], [0.5, 0.5]), bytes_of(dxgi), "DXGI_FORMAT {dxgi}");
        }
        app.leave();
    });
}

/// Some engines draw upside down and say so instead of turning the picture.
#[test]
fn a_picture_may_be_stored_upside_down() {
    play(Setup::default(), |world| {
        let wants = Wants { extensions: &["XR_FB_composition_layer_image_layout"], ..Default::default() };
        let mut app = App::focused(&wants, Drawing::USUAL);
        app.poll();
        let canvas = app.canvas([16, 16, 1]);
        let (white, black) = ([1.0; 4], [0.0, 0.0, 0.0, 1.0]);
        app.paint(&canvas, &[(0, [0, 0, 16, 4], white), (0, [0, 4, 16, 12], black)]);
        for (flags, brightness) in [(0, [255, 0]), (XR_COMPOSITION_LAYER_IMAGE_LAYOUT_VERTICAL_FLIP_BIT_FB, [0, 255])] {
            let layout = XrCompositionLayerImageLayoutFB { flags, ..Default::default() };
            let shown = show(world, &app, &canvas, 0, link(&layout));
            let seen = [0.0, 1.0].map(|down| canvas.seen_at(world, &shown.views[0], [0.5, down])[0]);
            assert_eq!(seen, brightness, "with the flags {flags}");
        }
        app.leave();
    });
}

/// A program may destroy images whenever it likes.
#[test]
fn images_can_go_while_they_are_shown() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        let mut last = None;
        for size in [16, 32, 48, 64] {
            app.poll();
            let canvas = app.canvas([size, size, 1]);
            app.paint(&canvas, &[(0, [0, 0, size, size], COLOUR)]);
            let shown = show(world, &app, &canvas, 0, std::ptr::null_mut());
            assert_eq!(canvas.seen_at(world, &shown.views[0], [0.5, 0.5]), bytes_of(RGBA8_SRGB));
            assert_ne!(last.replace(shown.views[0].image.swapchain), Some(shown.views[0].image.swapchain));
            // The image is destroyed before the next frame, and once while
            // it belongs to the program.
            if size == 48 {
                app.acquire(&canvas);
            }
            ok(call!(app.xr.xrDestroySwapchain(canvas.swapchain)));
            app.empty_frame();
        }
        app.leave();
    });
}

/// The validation layer has no objections to these wishes, but nobody can
/// fulfil them: such textures can't be shared between programs.
#[test]
fn what_cant_be_shared_is_refused() {
    play(Setup::default(), |_| {
        let app = App::start(&Wants::default(), Drawing::USUAL);
        let good = app.canvas_info([64, 64, 1], app.painter().colour_format());
        let depth = app.canvas_info([64, 64, 1], app.painter().depth_format());
        let create = |info: XrSwapchainCreateInfo| {
            let mut swapchain = XrSwapchain::NULL;
            let result = call!(app.xr.xrCreateSwapchain(app.session, &info, &mut swapchain));
            assert_eq!(result == XrResult::SUCCESS, swapchain != XrSwapchain::NULL);
            result
        };
        let feature = XrResult::ERROR_FEATURE_UNSUPPORTED;
        assert_eq!(create(good), XrResult::SUCCESS);
        assert_eq!(create(XrSwapchainCreateInfo { face_count: 6, ..good }), feature, "a cube map");
        assert_eq!(create(XrSwapchainCreateInfo { sample_count: 4, ..good }), feature, "several samples");
        assert_eq!(create(XrSwapchainCreateInfo { create_flags: XR_SWAPCHAIN_CREATE_PROTECTED_CONTENT_BIT, ..good }), feature, "protected");
        assert_eq!(create(XrSwapchainCreateInfo { array_size: 9, ..good }), feature, "too many slices");
        let as_depth = XR_SWAPCHAIN_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT;
        assert_eq!(create(XrSwapchainCreateInfo { usage_flags: as_depth, ..good }), feature, "colours as depth");
        assert_eq!(create(XrSwapchainCreateInfo { usage_flags: good.usage_flags, ..depth }), feature, "depth as colours");
        // DXGI_FORMAT_D24_UNORM_S8_UINT and one that doesn't exist.
        for format in [45, 12345] {
            assert_eq!(create(XrSwapchainCreateInfo { format, ..good }), XrResult::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
        }
        app.leave();
    });
}
