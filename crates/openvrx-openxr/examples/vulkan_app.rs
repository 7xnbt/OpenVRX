//! A program for OpenXR that draws with Vulkan, for a look at the whole of
//! OpenVRX on Linux without a real game.  It finds the runtime as the loader
//! does, through `active_runtime.json` or `XR_RUNTIME_JSON`, and draws on the
//! card that the runtime names.
//!
//! ```text
//! cargo run -p openvrx-openxr --example vulkan_app -- [seconds]
//! ```

#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../tests/applications/app.rs"]
mod app;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../tests/applications/painter/mod.rs"]
mod painter;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../tests/applications/world.rs"]
mod world;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[macro_use]
#[path = "../tests/applications/xr.rs"]
mod xr;

/// The runtime that is registered.
#[cfg(target_os = "linux")]
mod host {
    use std::path::PathBuf;

    /// Names Khronos' loader, for whoever has it.
    pub const LOADER: &str = "OPENVRX_TEST_OPENXR_LOADER";

    /// Its library.
    pub fn library() -> PathBuf {
        let manifest = std::env::var_os("XR_RUNTIME_JSON").map(PathBuf::from).unwrap_or_else(|| {
            let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
            config.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("a home")).join(".config")).join("openxr/1/active_runtime.json")
        });
        let text = std::fs::read_to_string(&manifest).unwrap_or_else(|error| panic!("no OpenXR runtime: {}: {error}", manifest.display()));
        let text: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let library = PathBuf::from(text["runtime"]["library_path"].as_str().expect("a library"));
        println!("the runtime is {}", library.display());
        library
    }
}

/// The card that OpenVRX draws with when it can choose.
#[cfg(target_os = "linux")]
fn compositors_card() -> u64 {
    use openvrx_vulkan::{CardChoice, Instance, InstanceRequest};

    let vulkan = Instance::new(&InstanceRequest { name: c"Vulkan app", ..Default::default() }).expect("Vulkan");
    let card = vulkan.card(CardChoice::Fastest).or_else(|_| vulkan.card(CardChoice::Software));
    card.expect("a graphics card or Mesa's software renderer").number
}

#[cfg(target_os = "linux")]
fn main() {
    use std::time::{Duration, Instant};

    use app::{layer, App, Wants};
    use openvrx_openxr::sys::*;

    let seconds = std::env::args().nth(1).map_or(20.0, |text| text.parse().expect("a number of seconds"));
    // The painter compares the card that the runtime names with this one, which
    // it asks a test for otherwise.
    std::env::set_var(world::ADAPTER, compositors_card().to_string());
    let mut app = App::focused(&Wants { name: "Vulkan app", ..Wants::default() }, painter::Drawing::Vulkan2);
    let (width, height) = (800, 900);
    let canvas = app.canvas([width, height, 2]);
    let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
    let (begun, mut frames, mut shown) = (Instant::now(), 0u32, 0u32);
    while begun.elapsed() < Duration::from_secs_f64(seconds) {
        app.poll();
        if !app.running {
            println!("the runtime wants it to end");
            break;
        }
        let frame = app.begin_frame();
        frames += 1;
        if frame.should_render != XR_TRUE {
            app.end_frame(&frame, &[]);
            continue;
        }
        // A dark blue sky, a green floor and a bar that moves, with one white
        // square for the left eye and two for the right.
        let mut parts = Vec::new();
        for eye in 0..2 {
            parts.push((eye, [0, 0, width, height / 2], [0.02, 0.05, 0.25, 1.0]));
            parts.push((eye, [0, height / 2, width, height - height / 2], [0.03, 0.2, 0.05, 1.0]));
            parts.push((eye, [frames * 4 % (width - 20), 0, 20, height], [0.9, 0.6, 0.05, 1.0]));
            parts.extend((0..=eye).map(|n| (eye, [300 + n * 120, 300, 80, 80], [1.0; 4])));
        }
        app.paint(&canvas, &parts);
        let (_, views) = app.eyes(space, frame.predicted_display_time);
        let eye = |n: usize| XrCompositionLayerProjectionView {
            pose: views[n].pose,
            fov: views[n].fov,
            sub_image: canvas.sub_image(n as u32),
            ..Default::default()
        };
        let eyes = [eye(0), eye(1)];
        let projection = XrCompositionLayerProjection { space, view_count: 2, views: eyes.as_ptr(), ..Default::default() };
        app.end_frame(&frame, &[layer(&projection)]);
        shown += 1;
    }
    println!("{frames} frames, {shown} of them drawn, in {:.1} s", begun.elapsed().as_secs_f64());
    app.leave();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This is for Linux.");
}
