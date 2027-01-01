//! A game for OpenVR that draws with Vulkan, for a look at the whole of
//! OpenVRX on Linux without a real game.  It finds the runtime as every program
//! does, through the file of OpenVR's runtimes, and draws on Mesa's software
//! renderer, so the runtime has to do that too.
//!
//! ```text
//! cargo run -p openvrx-openvr --example vulkan_game -- [seconds]
//! ```

#[cfg(target_os = "linux")]
#[macro_use]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(target_os = "linux")]
fn main() {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use openvrx_openvr::types::{TextureBounds, TrackedPose};
    use openvrx_vulkan::ash::vk;

    const FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;
    const SIZE: [u32; 2] = [800, 900];

    /// A sky, a floor, and one white square for the left eye, two for the right.
    fn view(eye: usize, step: u32) -> Vec<u8> {
        let [width, height] = SIZE;
        let pixel = |x: u32, y: u32| -> [u8; 4] {
            let square = |n: u32| (300 + n * 120..380 + n * 120).contains(&x) && (300..380).contains(&y);
            let bar = (x + width - step % width) % width < 20;
            match () {
                () if square(0) || (eye == 1 && square(1)) => [255, 255, 255, 255],
                () if bar => [250, 220, 60, 255],
                () if y < height / 2 => [60, 120, (90 + y / 4) as u8, 255],
                () if (x / 80 + y / 80) % 2 == 0 => [150, 60, 50, 255],
                () => [90, 40, 35, 255],
            }
        };
        (0..height).flat_map(|y| (0..width).flat_map(move |x| pixel(x, y))).collect()
    }

    let seconds = std::env::args().nth(1).map_or(20.0, |text| text.parse().expect("a number of seconds"));
    let paths = std::env::var_os("VR_PATHREG_OVERRIDE").map(PathBuf::from).unwrap_or_else(|| {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        config.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("a home")).join(".config")).join("openvr/openvrpaths.vrpath")
    });
    let list = std::fs::read_to_string(&paths).unwrap_or_else(|error| panic!("no OpenVR runtime is registered: {}: {error}", paths.display()));
    let list: serde_json::Value = serde_json::from_str(&list).expect("JSON");
    let runtime = PathBuf::from(list["runtime"][0].as_str().expect("a runtime"));
    println!("the runtime is {}", runtime.display());

    let library = common::Library::of(&runtime.join("bin/linux64/vrclient.so"));
    let game = library.start(common::SCENE).unwrap_or_else(|code| panic!("VR_Init: error {code}"));
    let compositor = game.table("IVRCompositor_029");
    let whole = TextureBounds { u_min: 0.0, v_min: 0.0, u_max: 1.0, v_max: 1.0 };
    let pictures: Vec<_> = (0..8).map(|n| [0, 1].map(|eye| common::vulkan::Picture::new(SIZE, FORMAT, &[view(eye, n * 100)]))).collect();
    let (begun, mut frames) = (Instant::now(), 0u32);
    while begun.elapsed() < Duration::from_secs_f64(seconds) {
        let mut poses = [TrackedPose::NONE; 1];
        let waited = call!(compositor, WaitGetPoses(poses.as_mut_ptr(), 1u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32);
        if waited != 0 {
            println!("WaitGetPoses: error {waited}; the runtime is probably gone");
            break;
        }
        let pair = &pictures[(frames / 15) as usize % pictures.len()];
        for (eye, picture) in pair.iter().enumerate() {
            let code = call!(compositor, Submit(eye as i32, &picture.given(), &whole, 0i32) -> i32);
            assert_eq!(code, 0, "Submit");
        }
        frames += 1;
    }
    println!("{frames} frames in {:.1} s", begun.elapsed().as_secs_f64());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This is for Linux.");
}
