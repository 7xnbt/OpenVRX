//! Textures of Direct3D 11 on overlays, and those that programs get to see.

use std::ffi::c_void;

use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_ipc::session::OverlayState;
use openvrx_openvr::types::overlay::{NativeDevice, OverlayView};
use openvrx_openvr::types::Texture;
use windows::core::Interface as _;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Resource, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_RESOURCE_MISC_FLAG, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIKeyedMutex, IDXGIResource, IDXGIResource1, DXGI_SHARED_RESOURCE_READ};

use super::*;

/// The graphics of a program.
struct Painter(Gpu);

impl Painter {
    fn new() -> Self {
        Self(Gpu::new(AdapterChoice::Software, true).expect("Windows has a software renderer"))
    }

    /// A texture whose rows have these colours, from the top.
    fn paint(&self, width: u32, rows: &[Pixel], shared: bool) -> ID3D11Texture2D {
        self.paint_shared(width, rows, if shared { D3D11_RESOURCE_MISC_SHARED } else { D3D11_RESOURCE_MISC_FLAG(0) })
    }

    /// The same, and how others can open it.
    fn paint_shared(&self, width: u32, rows: &[Pixel], how: D3D11_RESOURCE_MISC_FLAG) -> ID3D11Texture2D {
        let bytes: Vec<u8> = rows.iter().flat_map(|color| color.repeat(width as usize)).collect();
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: bytes.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: rows.len() as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT(28),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            MiscFlags: how.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: the data has as many rows as the texture.
        unsafe { self.0.device.CreateTexture2D(&description, Some(&data), Some(&mut texture)) }.expect("a texture");
        texture.expect("a texture")
    }

    /// Draw one texture into another.
    fn draw(&self, from: &ID3D11Texture2D, into: &ID3D11Resource) {
        // SAFETY: both are on this device and have the same size.
        unsafe {
            self.0.context.CopyResource(into, from);
            self.0.context.Flush();
        }
    }
}

fn given(texture: &ID3D11Texture2D) -> Texture {
    Texture { handle: texture.as_raw(), kind: 0, color_space: 0 }
}

#[test]
fn textures_of_direct3d_are_shown() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let (overlay, painter) = (overlays.create("texture"), Painter::new());
    let set = |texture: &Texture| call!(overlays.0, SetOverlayTexture(overlay, texture) -> i32);
    // Even while it is hidden, many times in a row.
    for round in 0..20 {
        let color = if round % 2 == 0 { RED } else { BLUE };
        assert_eq!(set(&given(&painter.paint(16, &[color; 8], false))), 0, "round {round}");
    }
    let state = || record(&test, "texture").state;
    overlays.show(overlay);
    wait_for_rows(&test, "texture", &[BLUE; 8]);
    assert_eq!(set(&given(&painter.paint(16, &[RED, GREEN, BLUE, RED], false))), 0);
    wait_for_rows(&test, "texture", &[RED, GREEN, BLUE, RED]);
    // The part that counts, also if it is set later and the texture before
    // was larger.
    let bounds = TextureBounds { v_min: 0.25, v_max: 0.75, ..TextureBounds::default() };
    assert_eq!(call!(overlays.0, SetOverlayTextureBounds(overlay, &bounds) -> i32), 0);
    wait_for_rows(&test, "texture", &[GREEN, BLUE]);
    let height = |state: &OverlayState, size: [u32; 2]| state.aspect(size).unwrap();
    assert!((height(&state(), [16, 8]) - 2.0 / 16.0).abs() < 1e-5, "its shape is that of the part: {:?}", state());

    let mut view = std::ptr::null_mut::<c_void>();
    let (mut width, mut height, mut format, mut api, mut space) = (0u32, 0u32, 0u32, 9i32, 9i32);
    let mut part = TextureBounds::default();
    let mut texture_of = |object: *mut c_void, view: &mut *mut c_void| {
        call!(overlays.0, GetOverlayTexture(overlay, view, object, &mut width, &mut height, &mut format, &mut api, &mut space, &mut part) -> i32)
    };
    // Programs draw into the overlay's own texture.
    let theirs = painter.paint(16, &[GREEN; 4], false);
    assert_eq!(texture_of(std::ptr::null_mut(), &mut view), 20, "on no device");
    assert_eq!(texture_of(theirs.as_raw(), &mut view), 0);
    assert_eq!((width, height, api, space, part), (16, 4, 0, 0, bounds));
    // SAFETY: that is what the method returns; the reference stays the
    // method's until it is released.
    let resource = unsafe { ID3D11ShaderResourceView::from_raw_borrowed(&view).unwrap().GetResource() }.unwrap();
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain call.
    unsafe { resource.cast::<ID3D11Texture2D>().unwrap().GetDesc(&mut description) };
    assert_eq!((description.Width, description.Height), (16, 4), "as large as the program's texture");
    painter.draw(&painter.paint(16, &[RED, BLUE, GREEN, RED], false), &resource);
    wait_for_rows(&test, "texture", &[BLUE, GREEN]);
    drop(resource);
    assert_eq!(call!(overlays.0, ReleaseNativeOverlayHandle(overlay, theirs.as_raw()) -> i32), 20, "that is another one");
    assert_eq!(call!(overlays.0, ReleaseNativeOverlayHandle(overlay, view) -> i32), 0);
    assert_eq!(call!(overlays.0, ReleaseNativeOverlayHandle(overlay, view) -> i32), 20);

    // What isn't a picture.
    assert_eq!(set(&Texture { handle: std::ptr::null_mut(), kind: 0, color_space: 0 }), 24);
    assert_eq!(set(&Texture { handle: 0x1234 as *mut c_void, kind: 8, color_space: 0 }), 24);
    assert_eq!(set(&Texture { handle: 0x1234 as *mut c_void, kind: 5, color_space: 0 }), 24);
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, std::ptr::null::<Texture>()) -> i32), 24);
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay + 9, &given(&theirs)) -> i32), 11);
    wait_for_rows(&test, "texture", &[BLUE, GREEN]);
}

#[test]
fn shared_textures_are_looked_at_again_and_again() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let (overlay, painter) = (overlays.create("shared"), Painter::new());
    let shared = painter.paint(8, &[RED; 4], true);
    // SAFETY: the context isn't used by anybody else.
    unsafe { painter.0.context.Flush() };
    // SAFETY: plain calls.
    let handle = unsafe { shared.cast::<IDXGIResource>().unwrap().GetSharedHandle() }.unwrap();
    let texture = Texture { handle: handle.0, kind: 5, color_space: 1 };
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, &texture) -> i32), 0);
    overlays.show(overlay);
    wait_for_rows(&test, "shared", &[RED; 4]);
    // Nobody is told of this.
    painter.draw(&painter.paint(8, &[RED, GREEN, BLUE, GREEN], false), &shared.cast().unwrap());
    wait_for_rows(&test, "shared", &[RED, GREEN, BLUE, GREEN]);
    // Until there is another picture.
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, &given(&painter.paint(8, &[GREEN; 4], false))) -> i32), 0);
    wait_for_rows(&test, "shared", &[GREEN; 4]);
    let image = || record(&test, "shared").image.map(|image| (image.swapchain, image.image));
    let before = image();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(image(), before);
}

/// The newer kind of handles comes with a lock that both sides take in turn.
#[test]
fn shared_textures_may_have_a_lock() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let (overlay, painter) = (overlays.create("locked"), Painter::new());
    let how = D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX;
    let shared = painter.paint_shared(8, &[RED; 4], how);
    let lock = shared.cast::<IDXGIKeyedMutex>().unwrap();
    // SAFETY: plain calls.
    let handle = unsafe { shared.cast::<IDXGIResource1>().unwrap().CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, None) }.unwrap();
    let draw = |rows: &[Pixel]| {
        // SAFETY: as above; nobody keeps the lock for long.
        unsafe { lock.AcquireSync(0, 1000) }.unwrap();
        painter.draw(&painter.paint(8, rows, false), &shared.cast().unwrap());
        // SAFETY: it was acquired above.
        unsafe { lock.ReleaseSync(0) }.unwrap();
    };
    draw(&[BLUE, RED, RED, BLUE]);
    let texture = Texture { handle: handle.0, kind: 5, color_space: 1 };
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, &texture) -> i32), 0);
    overlays.show(overlay);
    wait_for_rows(&test, "locked", &[BLUE, RED, RED, BLUE]);
    draw(&[GREEN, RED, GREEN, RED]);
    wait_for_rows(&test, "locked", &[GREEN, RED, GREEN, RED]);
}

#[test]
fn a_program_looks_at_its_own_overlays() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let (overlay, painter) = (overlays.create("viewed"), Painter::new());
    let views = game.object("IVROverlayView_003");
    let device = NativeDevice { handle: painter.0.device.as_raw(), kind: 0 };
    let nothing = Texture { handle: std::ptr::null_mut(), kind: 0, color_space: 0 };
    let mut view = OverlayView { overlay: 0, texture: nothing, bounds: TextureBounds::default() };
    let acquire = |view: &mut OverlayView| call!(views, AcquireOverlayView(overlay, &device, view, 40u32) -> i32);
    assert_eq!(acquire(&mut view), 0);
    assert!(view.texture.handle.is_null() && view.overlay == overlay, "there is no picture yet");
    assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, &given(&painter.paint(8, &[RED, BLUE], false))) -> i32), 0);
    assert_eq!(acquire(&mut view), 0);
    let first = view.texture.handle;
    assert!(!first.is_null());
    assert_eq!(acquire(&mut view), 0, "again, with the same view");
    // SAFETY: that is what the method returns.
    let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&view.texture.handle) }.unwrap();
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain call.
    unsafe { texture.GetDesc(&mut description) };
    assert_eq!((description.Width, description.Height), (8, 2));
    assert_eq!(call!(views, ReleaseOverlayView(&mut view) -> i32), 0);
    assert!(view.texture.handle.is_null());
    assert_eq!(call!(views, AcquireOverlayView(overlay, &device, &mut view, 39u32) -> i32), 20);
    assert_eq!(call!(views, AcquireOverlayView(5u64, &device, &mut view, 40u32) -> i32), 11);
    assert!(call!(views, IsViewingPermitted(overlay) -> bool) && !call!(views, IsViewingPermitted(5u64) -> bool));

    // An event of its own.
    let event = Event { kind: 1234, device: 3, data: [5, 6, 0, 0, 0, 0], ..Event::default() };
    call!(views, PostOverlayEvent(overlay, &event));
    let came = overlays.wait_for(overlay, 1234);
    assert_eq!((came.device, came.data), (3, event.data));
}
