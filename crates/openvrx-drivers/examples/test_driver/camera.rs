//! A camera on the headset (`IVRCameraComponent_003`) that sends a picture
//! of 4 × 2 pixels in RGB24, two cameras side by side, whose first pixel
//! counts the pictures.  The setting `camera` of the driver's section turns
//! it on: `rgb24` hands pictures over with `GetVideoStreamFrame`, `queue`
//! writes them into the block queue `/test/camera/raw_frames` instead, as
//! Oasis does, and only while the queue has a reader.  `empty` hands over
//! pictures without pixels until a test asks for `camera-pixels`, and `silent`
//! none at all until a test asks for `camera-empty`.  `stuck` hands none over
//! either, until it is stopped and started again.  `lighthouse`
//! hands them over like `rgb24`, but only if the settings allow it the way they
//! have to for SteamVR's `lighthouse` driver (`driver_lighthouse/
//! trackedCamera`, which nothing but SteamVR's built-in defaults set).  Cameras
//! that behave like that driver's own are in [`crate::headset_camera`].

use std::ffi::c_void;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use crate::lock;
use crate::sdk::{Functions, Object};

const RGB24: i32 = 3;
const WIDTH: u32 = 4;
const HEIGHT: u32 = 2;

static STREAMING: AtomicBool = AtomicBool::new(false);
/// The block queue of `queue`, 0 for `rgb24`.
static QUEUE: AtomicU64 = AtomicU64::new(0);
/// Whether the pictures handed over have no pixels.
static EMPTY: AtomicBool = AtomicBool::new(false);
/// Whether no pictures are handed over.
static SILENT: AtomicBool = AtomicBool::new(false);
/// Whether a stream that was stopped works again when it is started.
static STUCK: AtomicBool = AtomicBool::new(false);
static SEQUENCE: AtomicU32 = AtomicU32::new(0);
/// What the host asked for, since a test last asked.
static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Note what the host asked for.
pub fn called(text: String) {
    lock(&CALLS).push(text);
}

/// What the host asked the camera for, in words, one line each.
pub fn calls() -> String {
    std::mem::take(&mut *lock(&CALLS)).join("\n")
}

/// `CameraVideoStreamFrame_t`, up to the picture; the pose is left out.
#[repr(C)]
struct Frame {
    numbers: [u32; 13],
    times: [f64; 5],
    ticks: u64,
    more_times: [f64; 2],
    pose: [u8; 80],
    image_data: u64,
}

/// The picture handed out, and its pixels.
struct Handed {
    frame: Frame,
    pixels: [u8; (WIDTH * HEIGHT * 3) as usize],
}

static HANDED: Mutex<Option<Box<Handed>>> = Mutex::new(None);

static FUNCTIONS: Functions<21> = Functions([
    get_camera_frame_dimensions as *const (),
    get_camera_frame_buffering_requirements as *const (),
    set_camera_frame_buffering as *const (),
    set_camera_video_stream_format as *const (),
    get_camera_video_stream_format as *const (),
    start_video_stream as *const (),
    stop_video_stream as *const (),
    is_video_stream_active as *const (),
    get_video_stream_frame as *const (),
    release_video_stream_frame as *const (),
    set_auto_exposure as *const (),
    pause_video_stream as *const (),
    resume_video_stream as *const (),
    get_camera_distortion as *const (),
    get_camera_projection as *const (),
    set_frame_rate as *const (),
    set_camera_video_sink_callback as *const (),
    get_camera_compatibility_mode as *const (),
    set_camera_compatibility_mode as *const (),
    get_camera_frame_bounds as *const (),
    get_camera_intrinsics as *const (),
]);
static CAMERA: &Functions<21> = &FUNCTIONS;

/// The interface.
pub fn component() -> *mut c_void {
    (&raw const CAMERA).cast_mut().cast()
}

/// The interface of a camera whose pictures have no pixels.
pub fn without_pixels() -> *mut c_void {
    EMPTY.store(true, Ordering::SeqCst);
    component()
}

/// The interface, handing over nothing until [`send_empty`].
pub fn silent() -> *mut c_void {
    SILENT.store(true, Ordering::SeqCst);
    component()
}

/// The interface, handing over nothing until the stream was started again.
pub fn stuck() -> *mut c_void {
    STUCK.store(true, Ordering::SeqCst);
    silent()
}

/// From now on there are pictures, but without pixels.
pub fn send_empty() {
    EMPTY.store(true, Ordering::SeqCst);
    SILENT.store(false, Ordering::SeqCst);
}

/// From now on the pictures have their pixels.
pub fn send_pixels() {
    EMPTY.store(false, Ordering::SeqCst);
}

/// The interface, if the settings `lighthouse` asks allow a camera.  What
/// they say goes into the calls.
pub fn like_lighthouse(host: &crate::sdk::Host) -> *mut c_void {
    let (tracked, error) = host.bool("driver_lighthouse", "trackedCamera");
    let (enabled, _) = host.bool("camera", "enableCamera");
    called(format!("trackedCamera {tracked} (error {error}), enableCamera {enabled}"));
    if tracked {
        component()
    } else {
        std::ptr::null_mut()
    }
}

/// The interface of a camera whose pictures go into a block queue.
pub fn with_queue(host: &crate::sdk::Host) -> *mut c_void {
    if QUEUE.load(Ordering::SeqCst) == 0 {
        let (queue, error) = host.create_queue("/test/camera/raw_frames", WIDTH * HEIGHT * 3, 0, 3);
        called(format!("queue made, error {error}"));
        if error != 0 {
            return std::ptr::null_mut();
        }
        QUEUE.store(queue, Ordering::SeqCst);
    }
    component()
}

/// Left camera red, right camera blue; the second byte counts.
fn paint(pixels: &mut [u8], sequence: u32) {
    for (index, pixel) in pixels.chunks_exact_mut(3).enumerate() {
        let left = index % (WIDTH as usize) < 2;
        pixel.copy_from_slice(if left { &[200, 0, 0] } else { &[0, 0, 200] });
    }
    pixels[1] = sequence.min(255) as u8;
}

/// Write a picture into the queue if somebody reads it.
fn write_into_queue(queue: u64) {
    let Some(driver) = crate::driver() else { return };
    let (reading, error) = driver.host.has_reader(queue);
    if error != 0 || !reading {
        called(format!("nobody reads the queue, error {error}"));
        return;
    }
    let (block, place, error) = driver.host.write_block(queue);
    if error != 0 || place.is_null() {
        called(format!("no block, error {error}"));
        return;
    }
    let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    // SAFETY: the host hands out a block of the size the queue was made with.
    paint(unsafe { std::slice::from_raw_parts_mut(place, (WIDTH * HEIGHT * 3) as usize) }, sequence);
    let error = driver.host.finish_block(queue, block);
    if error != 0 {
        called(format!("the block can't be finished, error {error}"));
    }
}

unsafe extern "system" fn get_camera_frame_dimensions(_: Object, format: i32, width: *mut u32, height: *mut u32) -> u8 {
    if format != RGB24 {
        return 0;
    }
    width.write(WIDTH);
    height.write(HEIGHT);
    1
}

unsafe extern "system" fn get_camera_frame_buffering_requirements(_: Object, count: *mut i32, size: *mut u32) -> u8 {
    count.write(2);
    size.write(WIDTH * HEIGHT * 3);
    1
}

unsafe extern "system" fn set_camera_frame_buffering(_: Object, count: i32, buffers: *mut *mut c_void, size: u32) -> u8 {
    let given = (0..count.max(0) as usize).all(|i| !buffers.add(i).read().is_null());
    called(format!("buffers {count} of {size}, {}", if given { "all there" } else { "missing" }));
    1
}

unsafe extern "system" fn set_camera_video_stream_format(_: Object, format: i32) -> u8 {
    called(format!("format set to {format}"));
    u8::from(format == RGB24)
}

unsafe extern "system" fn get_camera_video_stream_format(_: Object) -> i32 {
    RGB24
}

unsafe extern "system" fn start_video_stream(_: Object) -> u8 {
    called("start".into());
    STREAMING.store(true, Ordering::SeqCst);
    1
}

unsafe extern "system" fn stop_video_stream(_: Object) {
    called("stop".into());
    STREAMING.store(false, Ordering::SeqCst);
    if STUCK.load(Ordering::SeqCst) {
        SILENT.store(false, Ordering::SeqCst);
    }
}

unsafe extern "system" fn is_video_stream_active(_: Object, paused: *mut u8, elapsed: *mut f32) -> u8 {
    paused.write(0);
    elapsed.write(0.0);
    u8::from(STREAMING.load(Ordering::SeqCst))
}

unsafe extern "system" fn get_video_stream_frame(_: Object) -> *const c_void {
    if !STREAMING.load(Ordering::SeqCst) || SILENT.load(Ordering::SeqCst) {
        return null();
    }
    let queue = QUEUE.load(Ordering::SeqCst);
    if queue != 0 {
        // Oasis's pictures come through the queue only.
        write_into_queue(queue);
        return null();
    }
    let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    let mut handed = lock(&HANDED);
    let handed = handed.get_or_insert_with(|| {
        Box::new(Handed {
            frame: Frame { numbers: [0; 13], times: [0.0; 5], ticks: 0, more_times: [0.0; 2], pose: [0; 80], image_data: 0 },
            pixels: [0; (WIDTH * HEIGHT * 3) as usize],
        })
    });
    paint(&mut handed.pixels, sequence);
    let size = handed.pixels.len() as u32;
    handed.frame.numbers = [RGB24 as u32, WIDTH, HEIGHT, size, sequence, 0, 2, 0, 0, 0, 0, 0, 0];
    handed.frame.image_data = if EMPTY.load(Ordering::SeqCst) { 0 } else { handed.pixels.as_ptr() as u64 };
    // The box stays where it is until the next picture.
    std::ptr::from_ref(&handed.frame).cast()
}

unsafe extern "system" fn release_video_stream_frame(_: Object, frame: *const c_void) {
    if frame.is_null() {
        called("release of nothing".into());
    }
}

unsafe extern "system" fn set_auto_exposure(_: Object, on: u8) -> u8 {
    called(format!("auto exposure {}", on != 0));
    1
}

unsafe extern "system" fn pause_video_stream(_: Object) -> u8 {
    1
}

unsafe extern "system" fn resume_video_stream(_: Object) -> u8 {
    1
}

unsafe extern "system" fn get_camera_distortion(_: Object, _: u32, _: f32, _: f32, _: *mut f32, _: *mut f32) -> u8 {
    0
}

unsafe extern "system" fn get_camera_projection(_: Object, _: u32, _: i32, _: f32, _: f32, _: *mut [[f32; 4]; 4]) -> u8 {
    0
}

unsafe extern "system" fn set_frame_rate(_: Object, isp: i32, sensor: i32) -> u8 {
    called(format!("frame rate {isp} {sensor}"));
    1
}

unsafe extern "system" fn set_camera_video_sink_callback(_: Object, _: *mut c_void) -> u8 {
    0
}

unsafe extern "system" fn get_camera_compatibility_mode(_: Object, _: *mut i32) -> u8 {
    0
}

unsafe extern "system" fn set_camera_compatibility_mode(_: Object, _: i32) -> u8 {
    0
}

unsafe extern "system" fn get_camera_frame_bounds(_: Object, _: i32, _: *mut u32, _: *mut u32, _: *mut u32, _: *mut u32) -> u8 {
    0
}

/// Each camera is 2 × 2 pixels; it sees one to each side, up and down.
unsafe extern "system" fn get_camera_intrinsics(
    _: Object,
    camera: u32,
    _: i32,
    focal: *mut [f32; 2],
    center: *mut [f32; 2],
    kind: *mut i32,
    _: *mut [f64; 8],
) -> u8 {
    if camera > 1 {
        return 0;
    }
    focal.write([1.0, 1.0]);
    center.write([1.0, 1.0]);
    kind.write(0);
    1
}
