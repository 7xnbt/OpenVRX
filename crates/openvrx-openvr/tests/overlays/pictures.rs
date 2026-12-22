//! What is on overlays.

use std::ffi::c_void;

use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_ipc::session::OverlayState;
use openvrx_ipc::shared::ImageRef;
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

pub type Pixel = [u8; 4];
const RED: Pixel = [200, 10, 20, 255];
const GREEN: Pixel = [10, 200, 20, 255];
const BLUE: Pixel = [10, 20, 200, 128];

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

/// A pixel of an overlay, 0 to 1 from the upper left as the user sees it.
#[track_caller]
fn pixel(test: &TestRuntime, key: &str, at: [f32; 2]) -> Option<Pixel> {
    let record = record(test, key);
    let image = record.image?;
    let place_of = ImageRef { swapchain: image.swapchain, image: image.image, slice: image.slice, reserved: 0 };
    let has = |x, y| test.compositor.read_pixel(record.setup.session, place_of, x, y);
    let side = |inside: &dyn Fn(u32) -> bool| (0..=512).take_while(|place| inside(*place)).count() as f32;
    let size = [side(&|x| has(x, 0).is_some()), side(&|y| has(0, y).is_some())];
    let [left, top, right, bottom] = record.state.bounds;
    let place = [left + (right - left) * at[0], top + (bottom - top) * at[1]];
    let value = has((place[0] * size[0]) as u32, (place[1] * size[1]) as u32)?;
    value.get(..4).and_then(|value| value.try_into().ok())
}

/// The colours of its rows.
fn rows(test: &TestRuntime, key: &str, count: usize) -> Option<Vec<Pixel>> {
    (0..count).map(|row| pixel(test, key, [0.5, (row as f32 + 0.5) / count as f32])).collect()
}

#[track_caller]
pub fn wait_for_rows(test: &TestRuntime, key: &str, wanted: &[Pixel]) {
    let mut seen = None;
    let shown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wait_until("the picture is shown", || {
            seen = rows(test, key, wanted.len());
            seen.as_deref() == Some(wanted)
        });
    }));
    assert!(shown.is_ok(), "{key}: {wanted:?}, but there is {seen:?}");
}

#[test]
fn pixels_are_shown_and_given_back() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("pixels");
    overlays.show(overlay);
    let picture = [RED, RED, GREEN, GREEN, BLUE, BLUE].concat();
    let raw = |pixels: &[u8], width: u32, height: u32, depth: u32| {
        call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), width, height, depth) -> i32)
    };
    assert_eq!([1, 2, 3, 5].map(|depth| raw(&picture, 2, 3, depth)), [20; 4]);
    assert_eq!([raw(&picture, 0, 3, 4), raw(&picture, 2, 0, 4)], [20; 2]);
    assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, std::ptr::null::<u8>(), 2u32, 3u32, 4u32) -> i32), 20);
    while overlays.next_event(overlay).is_some() {}
    assert_eq!(raw(&picture, 2, 3, 4), 0);
    wait_for_rows(&test, "pixels", &[RED, GREEN, BLUE]);
    let event = overlays.wait_for(overlay, 508);
    assert_eq!(event.data[0], overlay);

    let (mut width, mut height) = (0u32, 0u32);
    assert_eq!(call!(overlays.0, GetOverlayTextureSize(overlay, &mut width, &mut height) -> i32), 0);
    assert_eq!((width, height), (2, 3));
    (width, height) = (0, 0);
    let mut buffer = vec![0u8; 24];
    let data = |buffer: &mut [u8], room: u32, width: &mut u32, height: &mut u32| {
        call!(overlays.0, GetOverlayImageData(overlay, buffer.as_mut_ptr(), room, width, height) -> i32)
    };
    assert_eq!(data(&mut buffer, 23, &mut width, &mut height), 22);
    assert_eq!((width, height), (2, 3));
    assert_eq!(data(&mut buffer, 24, &mut width, &mut height), 0);
    assert_eq!(buffer, picture);

    // Again and again, as programs do that show a video.
    for round in 0..20 {
        let color = if round % 2 == 0 { GREEN } else { RED };
        assert_eq!(raw(&color.repeat(16), 4, 4, 4), 0, "round {round}");
    }
    wait_for_rows(&test, "pixels", &[RED; 4]);
    // The other way round.
    let bounds = TextureBounds { u_min: 0.0, v_min: 1.0, u_max: 1.0, v_max: 0.0 };
    assert_eq!(raw(&picture, 2, 3, 4), 0);
    assert_eq!(call!(overlays.0, SetOverlayTextureBounds(overlay, &bounds) -> i32), 0);
    wait_for_rows(&test, "pixels", &[BLUE, GREEN, RED]);

    assert_eq!(call!(overlays.0, ClearOverlayTexture(overlay) -> i32), 0);
    assert_eq!(record(&test, "pixels").state.color[3], 0.0, "nothing is seen of it");
    assert_eq!(call!(overlays.0, GetOverlayTextureSize(overlay, &mut width, &mut height) -> i32), 11);
    assert_eq!(data(&mut buffer, 24, &mut width, &mut height), 24);
    assert!(call!(overlays.0, IsOverlayVisible(overlay) -> bool));
    assert_eq!(raw(&picture, 2, 3, 4), 0);
    assert_eq!(record(&test, "pixels").state.color[3], 1.0);
}

#[test]
fn files_are_shown() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("file");
    let folder = std::env::temp_dir().join(format!("openvrx-overlays-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let load = |name: &str| {
        let path = CString::new(folder.join(name).to_str().unwrap()).unwrap();
        call!(overlays.0, SetOverlayFromFile(overlay, path.as_ptr()) -> i32)
    };
    assert_eq!(load("missing.png"), 25);
    assert_eq!(call!(overlays.0, SetOverlayFromFile(overlay, std::ptr::null::<c_char>()) -> i32), 20);
    std::fs::write(folder.join("broken.png"), b"this is no picture").unwrap();
    assert_eq!(load("broken.png"), 25);
    assert_eq!(overlays.wait_for(overlay, 517).data[0], overlay);
    let image = openvrx_assets::Rgba { width: 3, height: 2, pixels: [RED, RED, RED, BLUE, BLUE, BLUE].concat() };
    std::fs::write(folder.join("good.png"), image.to_png().unwrap()).unwrap();
    for _ in 0..3 {
        assert_eq!(load("good.png"), 0);
    }
    overlays.show(overlay);
    wait_for_rows(&test, "file", &[RED, BLUE]);
    overlays.wait_for(overlay, 508);
    // Three wide and two high, 24 bits, from the lowest row: a row takes
    // twelve bytes, with the colours the other way round.
    let mut bitmap = [b"BM".as_slice(), &78u32.to_le_bytes(), &[0; 4], &54u32.to_le_bytes(), &40u32.to_le_bytes()].concat();
    bitmap.extend([3i32, 2].iter().flat_map(|side| side.to_le_bytes()).chain([1, 0, 24, 0]).chain([0; 24]));
    for row in [GREEN, RED] {
        bitmap.extend([row[2], row[1], row[0]].repeat(3).iter().chain(&[0; 3]));
    }
    std::fs::write(folder.join("old.bmp"), bitmap).unwrap();
    assert_eq!(load("old.bmp"), 0);
    wait_for_rows(&test, "file", &[RED, GREEN]);
    std::fs::remove_dir_all(&folder).unwrap();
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
