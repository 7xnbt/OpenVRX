//! Textures of Vulkan on overlays, and what is refused on Linux.

use std::ffi::c_void;

use ash::vk;
use openvrx_openvr::types::overlay::{NativeDevice, OverlayView};
use openvrx_openvr::types::{texture_kind, Texture};

use super::*;
use crate::common::vulkan::Picture;

/// A texture whose rows have these colours, from the top.
fn paint(width: u32, rows: &[Pixel]) -> Picture {
    let bytes = rows.iter().flat_map(|color| color.repeat(width as usize)).collect();
    Picture::new([width, rows.len() as u32], vk::Format::R8G8B8A8_UNORM, &[bytes])
}

#[test]
fn textures_of_vulkan_are_shown() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("texture");
    let set = |texture: &Texture| call!(overlays.0, SetOverlayTexture(overlay, texture) -> i32);
    // Even while it is hidden, many times in a row.
    for round in 0..20 {
        let color = if round % 2 == 0 { RED } else { BLUE };
        assert_eq!(set(&paint(16, &[color; 8]).given()), 0, "round {round}");
    }
    overlays.show(overlay);
    wait_for_rows(&test, "texture", &[BLUE; 8]);
    let picture = paint(16, &[RED, GREEN, BLUE, RED]);
    assert_eq!(set(&picture.given()), 0);
    wait_for_rows(&test, "texture", &[RED, GREEN, BLUE, RED]);
    // The part that counts, also if it is set later and the texture before
    // was larger.
    let bounds = TextureBounds { v_min: 0.25, v_max: 0.75, ..TextureBounds::default() };
    assert_eq!(call!(overlays.0, SetOverlayTextureBounds(overlay, &bounds) -> i32), 0);
    wait_for_rows(&test, "texture", &[GREEN, BLUE]);

    // Pixels come from a device of the library's own.  Both kinds may take turns.
    for _ in 0..3 {
        assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, RED.repeat(16).as_ptr(), 4u32, 4u32, 4u32) -> i32), 0);
        wait_for_rows(&test, "texture", &[RED, RED]);
        assert_eq!(set(&picture.given()), 0);
        wait_for_rows(&test, "texture", &[GREEN, BLUE]);
    }

    // What isn't a picture, and what can't be shown.
    let refused = |kind: i32| set(&Texture { kind, ..picture.given() });
    assert_eq!(set(&Texture { handle: std::ptr::null_mut(), ..picture.given() }), 24);
    assert_eq!([refused(texture_kind::SHARED_HANDLE), refused(texture_kind::DXGI_SHARED_HANDLE), refused(77)], [24; 3]);
    assert_eq!([refused(texture_kind::DIRECT3D), refused(texture_kind::OPENGL), refused(texture_kind::DIRECT3D12)], [23; 3]);
    let floats = Picture::new([4, 4], vk::Format::R32G32B32A32_SFLOAT, &[vec![0; 4 * 4 * 16]]);
    assert_eq!(set(&floats.given()), 24, "the compositor has no such images");
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, std::ptr::null::<Texture>()) -> i32), 24);
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay + 9, &picture.given()) -> i32), 11);
    wait_for_rows(&test, "texture", &[GREEN, BLUE]);
}

/// SteamVR hands textures of overlays out.  A program that is refused can go
/// on; one that gets something wrong can't.
#[test]
fn textures_of_overlays_are_not_handed_out() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("kept");
    let picture = paint(16, &[RED, GREEN]);
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, &picture.given()) -> i32), 0);

    let (mut width, mut height, mut format, mut api, mut space) = (0u32, 0u32, 0u32, 9i32, 9i32);
    let mut part = TextureBounds::default();
    let nobody = std::ptr::null_mut::<c_void>();
    let mut texture_of = |view: *mut *mut c_void| {
        call!(overlays.0, GetOverlayTexture(overlay, view, nobody, &mut width, &mut height, &mut format, &mut api, &mut space, &mut part) -> i32)
    };
    let mut view = std::ptr::dangling_mut::<c_void>();
    assert_eq!(texture_of(&mut view), 23);
    assert!(view.is_null());
    assert_eq!(texture_of(std::ptr::null_mut()), 0, "what it is like is no secret");
    assert_eq!((width, height, api), (16, 2, texture_kind::VULKAN));
    assert_eq!(call!(overlays.0, ReleaseNativeOverlayHandle(overlay, nobody) -> i32), 20);

    let views = game.object("IVROverlayView_003");
    let device = NativeDevice { handle: nobody, kind: 0 };
    let nothing = Texture { handle: nobody, kind: 0, color_space: 0 };
    let mut view = OverlayView { overlay: 0, texture: nothing, bounds: TextureBounds::default() };
    assert_eq!(call!(views, AcquireOverlayView(overlay, &device, &mut view, size_of::<OverlayView>() as u32) -> i32), 23);
    assert!(view.texture.handle.is_null());
}
