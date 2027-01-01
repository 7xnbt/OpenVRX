//! The headset's display: what it looks like, and the ways pictures can take
//! to it.

use std::ffi::{c_void, CStr};
use std::ptr::null_mut;
use std::sync::Mutex;

use crate::devices::Device;
use crate::lock;
use crate::sdk::{Functions, Host, Object};

/// How much smaller the lens makes blue than red.
static LENS: Mutex<f32> = Mutex::new(0.9);
/// What the functions below were called with, since a test last asked.
static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn called(text: String) {
    lock(&CALLS).push(text);
}

/// `IVRDisplayComponent_003`
static DISPLAY_FUNCTIONS: Functions<8> = Functions([
    get_window_bounds as *const (),
    is_display_on_desktop as *const (),
    is_display_real_display as *const (),
    get_recommended_render_target_size as *const (),
    get_eye_output_viewport as *const (),
    get_projection_raw as *const (),
    compute_distortion as *const (),
    compute_inverse_distortion as *const (),
]);
static DISPLAY: &Functions<8> = &DISPLAY_FUNCTIONS;

/// `IVRDriverDirectModeComponent_009`
static DIRECT_FUNCTIONS: Functions<8> = Functions([
    create_swap_texture_set as *const (),
    destroy_swap_texture_set as *const (),
    destroy_all_swap_texture_sets as *const (),
    get_next_swap_texture_set_index as *const (),
    submit_layer as *const (),
    direct_present as *const (),
    post_present as *const (),
    get_frame_timing as *const (),
]);
static DIRECT: &Functions<8> = &DIRECT_FUNCTIONS;

/// `IVRVirtualDisplay_002`
static VIRTUAL_FUNCTIONS: Functions<3> =
    Functions([virtual_present as *const (), wait_for_present as *const (), get_time_since_last_vsync as *const ()]);
static VIRTUAL: &Functions<3> = &VIRTUAL_FUNCTIONS;

/// The interface with this name, for a device that shows pictures this way.
pub fn component(way: &str, name: &CStr) -> *mut c_void {
    match (name.to_bytes(), way) {
        (b"IVRDisplayComponent_003", "panel" | "direct" | "virtual") => (&raw const DISPLAY).cast_mut().cast(),
        (b"IVRDriverDirectModeComponent_009", "direct") => (&raw const DIRECT).cast_mut().cast(),
        (b"IVRVirtualDisplay_002", "virtual") => (&raw const VIRTUAL).cast_mut().cast(),
        _ => null_mut(),
    }
}

/// Set the headset's properties.  If it offers several refresh rates it
/// leaves it to the host to choose one; with `wrong` it names an impossible one.
pub fn describe(host: &Host, container: u64, rates: &str) {
    let float = |property, value: f32| host.set_property(container, property, 1, &value.to_le_bytes());
    let int32 = |property, value: i32| host.set_property(container, property, 2, &value.to_le_bytes());
    // Triangles at the bottom left, where v begins.
    let mesh = |size: f32| [0.0, 0.0, size, 0.0, 0.0, size].iter().flat_map(|v: &f32| v.to_le_bytes()).collect::<Vec<u8>>();
    let wrong = rates == "wrong";
    let rates: Vec<u8> = rates.split_whitespace().filter_map(|rate| rate.parse().ok()).flat_map(f32::to_le_bytes).collect();
    let errors = [
        host.set_text(container, 1000, "test"),
        host.set_text(container, 1001, "Test Headset"),
        host.set_text(container, 1005, "OpenVRX"),
        float(2001, 0.011),
        match rates.is_empty() {
            true if wrong => float(2002, 90_000.0),
            true => float(2002, 90.0),
            false => host.set_property(container, 2080, 1, &rates),
        },
        float(2003, 0.064),
        int32(2011, 0x1234),
        int32(2015, 0x5678),
        float(2026, 0.015),
        host.set_property(container, 5100, 30, &mesh(0.25)),
        host.set_property(container, 5101, 30, &mesh(0.5)),
    ];
    let verdict = if errors == [0; 11] { "ok" } else { "wrong" };
    host.log(&format!("{verdict}: the headset's properties: {errors:?}"));
}

/// Do what a test asks for.
pub fn obey(host: &Host, device: &Device, command: &str, rest: &str) -> String {
    let index = device.index();
    let number = |place: usize| rest.split(' ').nth(place).and_then(|word| word.parse::<f32>().ok()).unwrap_or_default();
    match command {
        "calls" => return std::mem::take(&mut *lock(&CALLS)).join("\n"),
        // Each eye is turned outwards by a quarter, to see the difference,
        // and this many metres farther from the middle than 3 cm.
        "eyes" => {
            let farther = rest.parse::<f32>().unwrap_or_default();
            let eye = |x: f32, turn: f32| [[0.0, 0.0, turn, x], [0.0, 1.0, 0.0, 0.01], [-turn, 0.0, 0.0, 0.02]];
            host.set_eye_to_head(index, &eye(-0.03 - farther, 1.0), &eye(0.03 + farther, -1.0));
        }
        // Left and top, right and bottom.
        "projection" => host.set_projection_raw(index, &[-1.5, -1.0, 0.5, 1.25], &[-0.5, -1.0, 1.5, 1.25]),
        "size" => host.set_render_size(index, number(0) as u32, number(1) as u32),
        // `VREvent_LensDistortionChanged`.  0 is a driver without a correction.
        "lens" => {
            *lock(&LENS) = number(0);
            host.vendor_event(index, 110, &[0; 6], 0.0);
        }
        // `VREvent_InvalidateSwapTextureSets`
        "textures" => host.vendor_event(index, 706, &[0; 6], 0.0),
        "refresh" => host.vsync(f64::from(number(0))),
        _ => return format!("there is no request `{command}`"),
    }
    "done".to_owned()
}

// SAFETY, for all functions below: the host passes what the header says.

unsafe extern "system" fn get_window_bounds(_this: Object, x: *mut i32, y: *mut i32, width: *mut u32, height: *mut u32) {
    (*x, *y, *width, *height) = (-2000, 50, 2000, 1000);
}

unsafe extern "system" fn is_display_on_desktop(_this: Object) -> bool {
    false
}

unsafe extern "system" fn is_display_real_display(_this: Object) -> bool {
    true
}

unsafe extern "system" fn get_recommended_render_target_size(_this: Object, width: *mut u32, height: *mut u32) {
    (*width, *height) = (1200, 1300);
}

unsafe extern "system" fn get_eye_output_viewport(
    _this: Object,
    eye: i32,
    x: *mut u32,
    y: *mut u32,
    width: *mut u32,
    height: *mut u32,
) {
    (*x, *y, *width, *height) = (if eye == 0 { 0 } else { 1001 }, 2, 999, 998);
}

unsafe extern "system" fn get_projection_raw(_this: Object, eye: i32, left: *mut f32, right: *mut f32, top: *mut f32, bottom: *mut f32) {
    (*left, *right) = if eye == 0 { (-1.2, 0.9) } else { (-0.9, 1.2) };
    (*top, *bottom) = (-1.1, 1.0);
}

/// It returns a structure, so there is a place for it after the object: red,
/// green and blue, each u and v.
#[cfg(windows)]
unsafe extern "system" fn compute_distortion(_this: Object, result: *mut [f32; 6], eye: i32, u: f32, v: f32) -> *mut [f32; 6] {
    *result = distortion(eye, u, v);
    result
}

/// Red, green and blue, each u and v.
#[cfg(not(windows))]
#[repr(C)]
struct Coordinates([f32; 6]);

/// The same on Linux, where the compiler places a structure as C++ does.
#[cfg(not(windows))]
unsafe extern "system" fn compute_distortion(_this: Object, eye: i32, u: f32, v: f32) -> Coordinates {
    Coordinates(distortion(eye, u, v))
}

fn distortion(eye: i32, u: f32, v: f32) -> [f32; 6] {
    let blue = *lock(&LENS);
    let shift = if eye == 0 { 0.0 } else { 0.125 };
    if blue == 0.0 {
        return [0.0; 6];
    }
    [u + shift, v, u * 0.95 + shift, v * 0.95, u * blue + shift, v * blue]
}

unsafe extern "system" fn compute_inverse_distortion(_this: Object, _result: *mut [f32; 2], _eye: i32, _channel: u32, _u: f32, _v: f32) -> bool {
    false
}

/// `SwapTextureSetDesc_t`: width, height, format, samples.
type TextureSize = [u32; 4];

/// `SwapTextureSet_t`
#[repr(C)]
struct Textures {
    handles: [u64; 3],
    flags: u32,
}

/// `SubmitLayerPerEye_t`
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct LayerEye {
    texture: u64,
    depth: u64,
    bounds: [f32; 4],
    projection: [[f32; 4]; 4],
    head: [[f32; 4]; 3],
    seconds_ahead: f32,
}

/// `PresentInfo_t`
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Picture {
    texture: u64,
    vsync: i32,
    frame: u64,
    time: f64,
}

unsafe extern "system" fn create_swap_texture_set(_this: Object, process: u32, size: *const TextureSize, textures: *mut Textures) {
    called(format!("create {process} {:?}", *size));
    *textures = Textures { handles: [0x1001, 0x1002, 0x1003], flags: 1 };
}

unsafe extern "system" fn destroy_swap_texture_set(_this: Object, texture: u64) {
    called(format!("destroy {texture:#x}"));
}

unsafe extern "system" fn destroy_all_swap_texture_sets(_this: Object, process: u32) {
    called(format!("destroy all {process}"));
}

unsafe extern "system" fn get_next_swap_texture_set_index(_this: Object, textures: *const [u64; 2], next: *mut [u32; 2]) {
    called(format!("next {:x?}", *textures));
    *next = [1, 2];
}

unsafe extern "system" fn submit_layer(_this: Object, eyes: *const [LayerEye; 2]) {
    for eye in *eyes {
        called(format!("layer {eye:?}"));
    }
}

unsafe extern "system" fn direct_present(_this: Object, sync: u64) {
    called(format!("present {sync:#x}"));
}

/// `Throttling_t`: frames to throttle, additional frames to predict.
unsafe extern "system" fn post_present(_this: Object, throttling: *const [u32; 2]) {
    called(format!("after {:?}", *throttling));
}

/// `DriverDirectMode_FrameTiming`: its size, presents, late ones, dropped
/// frames, flags.
unsafe extern "system" fn get_frame_timing(_this: Object, timing: *mut [u32; 5]) {
    let size = (*timing)[0];
    *timing = [size, 3, 2, 1, size];
}

unsafe extern "system" fn virtual_present(_this: Object, picture: *const Picture, size: u32) {
    called(format!("{size} bytes {:?}", *picture));
}

unsafe extern "system" fn wait_for_present(_this: Object) {
    called("wait".to_owned());
}

unsafe extern "system" fn get_time_since_last_vsync(_this: Object, seconds: *mut f32, number: *mut u64) -> bool {
    (*seconds, *number) = (0.004, 0x1_0000_0007);
    true
}
