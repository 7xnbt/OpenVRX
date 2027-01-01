//! What a frame costs a game besides its own drawing: the time the library
//! takes from the thread that draws, and from the graphics card.
//!
//! A measurement and no check, on this PC's graphics card:
//!
//! ```text
//! cargo test --release -p openvrx-openvr --test frame_cost -- --ignored --nocapture
//! ```

#![cfg(windows)] // It draws with Direct3D and asks Windows for its times.

#[macro_use]
mod common;

use std::time::{Duration, Instant};

use common::{Interface, Library, SCENE};
use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_openvr::types::{Texture, TextureBounds, TrackedPose};
use openvrx_sessions::testing::{TestOptions, TestRuntime};
use windows::core::Interface as _;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Query, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_QUERY, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT,
    D3D11_QUERY_DESC, D3D11_QUERY_TIMESTAMP, D3D11_QUERY_TIMESTAMP_DISJOINT, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

/// Frames that are measured, after as many that aren't.
const FRAMES: usize = 500;
/// What a first Vive asks for.
const SIZE: [u32; 2] = [1512, 1680];

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> isize;
    fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
}

/// Work the calling thread has done so far, in cycles of the processor.
fn cycles() -> u64 {
    let mut cycles = 0;
    // SAFETY: plain calls that fill the number.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

/// Cycles per microsecond.
fn speed() -> f64 {
    let (began, before) = (Instant::now(), cycles());
    while began.elapsed() < Duration::from_millis(50) {}
    (cycles() - before) as f64 / began.elapsed().as_secs_f64() / 1e6
}

fn target(gpu: &Gpu) -> (ID3D11Texture2D, ID3D11RenderTargetView) {
    let description = D3D11_TEXTURE2D_DESC {
        Width: SIZE[0],
        Height: SIZE[1],
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let (mut texture, mut view) = (None, None);
    // SAFETY: plain COM calls whose results are checked.
    unsafe {
        gpu.device.CreateTexture2D(&description, None, Some(&mut texture)).expect("a texture");
        let texture: ID3D11Texture2D = texture.expect("a texture");
        gpu.device.CreateRenderTargetView(&texture, None, Some(&mut view)).expect("a view");
        (texture, view.expect("a view"))
    }
}

fn query(gpu: &Gpu, kind: D3D11_QUERY) -> ID3D11Query {
    let mut query = None;
    // SAFETY: plain COM call whose result is checked.
    unsafe { gpu.device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut query)) }.expect("a query");
    query.expect("a query")
}

fn read<T: Default>(gpu: &Gpu, query: &ID3D11Query) -> T {
    let mut data = T::default();
    loop {
        // SAFETY: the data has the size that is passed.
        unsafe {
            let _ = gpu.context.GetData(query, Some((&mut data as *mut T).cast()), std::mem::size_of::<T>() as u32, 0);
            // A result of zero means that it isn't there yet.
            let bytes = std::slice::from_raw_parts((&data as *const T).cast::<u8>(), std::mem::size_of::<T>());
            if bytes.iter().any(|byte| *byte != 0) {
                return data;
            }
        }
        std::thread::yield_now();
    }
}

fn say(what: &str, mut values: Vec<f64>) {
    values.sort_by(f64::total_cmp);
    let at = |share: f64| values[((values.len() - 1) as f64 * share) as usize];
    println!("{what:34} middle {:8.1} us, 95 % {:8.1}, most {:8.1}", at(0.5), at(0.95), at(1.0));
}

fn submit(compositor: &Interface, eye: i32, texture: &ID3D11Texture2D) -> i32 {
    let given = Texture { handle: texture.as_raw(), kind: 0, color_space: 0 };
    let whole = TextureBounds { u_min: 0.0, v_min: 0.0, u_max: 1.0, v_max: 1.0 };
    call!(compositor, Submit(eye, &given, &whole, 0i32) -> i32)
}

#[test]
#[ignore = "a measurement on the graphics card"]
fn what_a_frame_costs() {
    let library = Library::load();
    let _test = TestRuntime::with(TestOptions { adapter: AdapterChoice::First, ..TestOptions::default() });
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object("IVRCompositor_029");
    let gpu = Gpu::new(AdapterChoice::First, true).expect("a graphics card");
    println!("{}, {}x{} pixels for each eye", gpu.name, SIZE[0], SIZE[1]);
    let speed = speed();
    let eyes = [target(&gpu), target(&gpu)];
    let (disjoint, begin, end) = (query(&gpu, D3D11_QUERY_TIMESTAMP_DISJOINT), query(&gpu, D3D11_QUERY_TIMESTAMP), query(&gpu, D3D11_QUERY_TIMESTAMP));
    for handing_over in [false, true] {
        let mut waits = Vec::new();
        let mut submits = [Vec::new(), Vec::new()];
        let mut works = [Vec::new(), Vec::new()];
        let mut card = Vec::new();
        for frame in 0..2 * FRAMES {
            let mut poses = [TrackedPose::NONE; 64];
            let before = cycles();
            assert_eq!(call!(compositor, WaitGetPoses(poses.as_mut_ptr(), 64u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 0);
            let waited = cycles() - before;
            // SAFETY: plain COM calls on the thread that draws.
            unsafe {
                for (_, view) in &eyes {
                    gpu.context.ClearRenderTargetView(view, &[0.1, frame as f32 / 1000.0, 0.3, 1.0]);
                }
                gpu.context.Begin(&disjoint);
                gpu.context.End(&begin);
            }
            let mut took = [(0.0, 0.0); 2];
            if handing_over {
                for (eye, (texture, _)) in eyes.iter().enumerate() {
                    let (began, before) = (Instant::now(), cycles());
                    assert_eq!(submit(&compositor, eye as i32, texture), 0);
                    took[eye] = (began.elapsed().as_secs_f64() * 1e6, (cycles() - before) as f64 / speed);
                }
            }
            // SAFETY: as above.
            unsafe {
                gpu.context.End(&end);
                gpu.context.End(&disjoint);
                gpu.context.Flush();
            }
            let (from, to): (u64, u64) = (read(&gpu, &begin), read(&gpu, &end));
            let scale: D3D11_QUERY_DATA_TIMESTAMP_DISJOINT = read(&gpu, &disjoint);
            if frame < FRAMES || scale.Disjoint.as_bool() {
                continue;
            }
            waits.push(waited as f64 / speed);
            card.push((to - from) as f64 / scale.Frequency as f64 * 1e6);
            for eye in 0..2 {
                submits[eye].push(took[eye].0);
                works[eye].push(took[eye].1);
            }
        }
        println!("-- {}", if handing_over { "with both pictures handed over" } else { "nothing handed over" });
        say("WaitGetPoses, work", waits);
        say("graphics card", card);
        if handing_over {
            let [left, right] = submits;
            let [left_work, right_work] = works;
            say("Submit left", left);
            say("Submit left, work", left_work);
            say("Submit right", right);
            say("Submit right, work", right_work);
        }
    }
}
