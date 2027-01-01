//! Pictures of what the user sees, as files.

use std::time::Instant;

use openvrx_assets::Rgba;

use super::*;

#[test]
fn pictures_of_both_eyes_are_taken() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(SCENE).expect("VR starts");
    let shots = game.object("IVRScreenshots_001");
    let folder = std::env::temp_dir().join(format!("openvrx-screenshots-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let name = |name: &str| CString::new(folder.join(name).to_str().unwrap()).unwrap();
    let (preview, both) = (name("preview"), name("both.jpg"));
    let nothing = std::ptr::null::<c_char>();

    // Unity says in every game that it takes panoramas itself.
    let kinds = [5i32];
    assert_eq!(call!(shots, HookScreenshot(kinds.as_ptr(), 1i32) -> i32), 0);
    let mut number = 0u32;
    assert_eq!(call!(shots, RequestScreenshot(&mut number, 3i32, preview.as_ptr(), both.as_ptr()) -> i32), 1, "no cube maps");
    assert_eq!(call!(shots, TakeStereoScreenshot(&mut number, nothing, nothing) -> i32), 1);
    assert_eq!(number, 0);

    let system = game.object("IVRSystem_022");
    let wait_for = |kind: u32| {
        let mut found = None;
        // Without optimization large files take seconds, and more on a busy PC.
        let deadline = Instant::now() + Duration::from_secs(40);
        while found.is_none() {
            assert!(Instant::now() < deadline, "event {kind} never comes");
            std::thread::sleep(Duration::from_millis(2));
            let mut event = Event::default();
            while call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool) {
                if event.kind == kind {
                    found = Some(event.data[0]);
                }
            }
        }
        found.unwrap()
    };
    assert_eq!(call!(shots, RequestScreenshot(&mut number, 2i32, preview.as_ptr(), both.as_ptr()) -> i32), 0);
    let mut second = 0u32;
    assert_eq!(call!(shots, TakeStereoScreenshot(&mut second, preview.as_ptr(), both.as_ptr()) -> i32), 108);
    assert_eq!(wait_for(521), u64::from(number) | 2 << 32);
    let (preview_file, both_file) = (folder.join("preview.png"), folder.join("both.png"));
    let (eye, eyes) = (Rgba::load(&preview_file).unwrap(), Rgba::load(&both_file).unwrap());
    assert!(eye.width > 100 && eye.height > 100);
    assert_eq!((eyes.width, eyes.height), (2 * eye.width, eye.height));
    assert!(eye.pixels.chunks(4).all(|pixel| pixel[3] == 255));

    // What was asked for.
    let mut code = -1;
    assert_eq!((call!(shots, GetScreenshotPropertyType(number, &mut code) -> i32), code), (2, 0));
    let mut buffer = [0u8; 300];
    let length = call!(shots, GetScreenshotPropertyFilename(number, 1i32, buffer.as_mut_ptr(), 300u32, &mut code) -> u32);
    assert_eq!((written(&buffer), code), (both_file.to_str().unwrap().to_owned(), 0));
    assert_eq!(length as usize, written(&buffer).len() + 1);
    assert_eq!(call!(shots, GetScreenshotPropertyFilename(number, 0i32, buffer.as_mut_ptr(), 3u32, &mut code) -> u32) > 3, code == 102);
    assert_eq!((call!(shots, GetScreenshotPropertyType(99u32, &mut code) -> i32), code), (0, 101));
    assert_eq!(call!(shots, UpdateScreenshotProgress(99u32, 0.5f32) -> i32), 101);

    // One that the program takes itself.
    assert_eq!(call!(shots, RequestScreenshot(&mut number, 5i32, preview.as_ptr(), both.as_ptr()) -> i32), 0);
    assert_eq!(wait_for(520), u64::from(number) | 5 << 32);
    let submit = |preview: &CString| call!(shots, SubmitScreenshot(number, 5i32, preview.as_ptr(), nothing) -> i32);
    assert_eq!(submit(&name("missing.png")), 1, "there is no such file");
    assert_eq!(submit(&name("preview.png")), 0);
    assert_eq!(wait_for(521), u64::from(number) | 5 << 32);

    // A place where no file can be.
    let nowhere = name("no such folder/x.png");
    assert_eq!(call!(shots, TakeStereoScreenshot(&mut number, nowhere.as_ptr(), nowhere.as_ptr()) -> i32), 0);
    assert_eq!(wait_for(522), u64::from(number) | 2 << 32);
    std::fs::remove_dir_all(&folder).unwrap();
}
