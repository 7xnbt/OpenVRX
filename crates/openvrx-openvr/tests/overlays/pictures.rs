//! What is on overlays.

#[cfg_attr(windows, path = "pictures/windows.rs")]
#[cfg_attr(target_os = "linux", path = "pictures/linux.rs")]
mod textures;

use openvrx_ipc::shared::ImageRef;

use super::*;

pub type Pixel = [u8; 4];
const RED: Pixel = [200, 10, 20, 255];
const GREEN: Pixel = [10, 200, 20, 255];
const BLUE: Pixel = [10, 20, 200, 128];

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
    assert_eq!({ event.data }[0], overlay);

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
    assert_eq!({ overlays.wait_for(overlay, 517).data }[0], overlay);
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
