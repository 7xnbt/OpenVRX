//! Cameras that behave like those of SteamVR's `lighthouse` driver, as far as
//! a host can tell: the setting `camera` of the driver's section may be
//! `vive` (one camera, NV12), `index` (two with fisheye lenses side by side,
//! YUYV) or `index-jpeg` (the same with pictures that were sent as JPEG).
//!
//! * `GetVideoStreamFrame` never has anything: a thread of the driver writes
//!   each picture into the block queue `/lighthouse/camera/raw_frames`, whether
//!   anybody reads it or not, files the format and size there, and then calls
//!   the sink.
//! * For the Index it files there when the picture was taken, here always
//!   [`AGO_MS`] before; for the Vive it files 0.
//! * Everything is refused while the setting `camera/enableCamera` is off.
//! * The library for the Vive's camera notes the current folder when it is
//!   loaded, and finds a part of itself only there.  Otherwise the stream
//!   starts all the same, and no picture ever comes.
//! * The focal length for the raw pictures is 0, and their projection is made
//!   for the width of both cameras.
//!
//! The numbers of the lenses are made up.  The pictures show [`scene`].

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::camera::called;
use crate::lock;
use crate::sdk::{Functions, Host, Object};

const NV12: i32 = 2;
const YUYV16: i32 = 5;
const MJPEG: i32 = 7;
const RGBX32: i32 = 8;
/// How long ago the pictures of an Index were taken when they are written.
const AGO_MS: i64 = 25;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
}

/// The performance counter [`AGO_MS`] ago.
#[cfg(windows)]
fn taken_ticks() -> i64 {
    let (mut count, mut frequency) = (0, 0);
    // SAFETY: both only write the number they are asked for.
    unsafe {
        QueryPerformanceCounter(&mut count);
        QueryPerformanceFrequency(&mut frequency);
    }
    count - frequency * AGO_MS / 1000
}

/// The monotonic clock [`AGO_MS`] ago, in nanoseconds.
#[cfg(not(windows))]
fn taken_ticks() -> i64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: it only writes the time it is asked for.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec * 1_000_000_000 + now.tv_nsec - AGO_MS * 1_000_000
}

/// One kind of camera.
struct Kind {
    /// One camera's picture.
    size: [u32; 2],
    cameras: u32,
    /// What the component says, and what is in the queue.
    formats: [i32; 2],
    /// Focal length in pixels, and each camera's centre.
    focal: f32,
    centers: [[f32; 2]; 2],
    /// The kind of lens and its numbers.
    lens: i32,
    numbers: [f64; 4],
    /// The size of one camera's largest picture without distortion.
    undistorted: [u32; 2],
    /// How far each camera is turned outwards, in radians.
    outwards: f32,
}

const VIVE: Kind = Kind {
    size: [612, 460],
    cameras: 1,
    formats: [NV12, NV12],
    focal: 281.0,
    centers: [[301.0, 236.0]; 2],
    lens: 1,
    numbers: [0.0; 4],
    undistorted: [1224, 920],
    outwards: 0.0,
};
const INDEX: Kind = Kind {
    size: [960, 960],
    cameras: 2,
    formats: [YUYV16, YUYV16],
    focal: 415.0,
    centers: [[474.0, 486.0], [483.0, 477.0]],
    lens: 2,
    numbers: [0.19, 0.03, -0.2, 0.08],
    undistorted: [960, 960],
    outwards: 0.09,
};
const INDEX_JPEG: Kind = Kind { formats: [MJPEG, RGBX32], ..INDEX };

static KIND: OnceLock<&'static Kind> = OnceLock::new();
/// What the camera sees, made before it is started.
static PICTURE: OnceLock<Vec<u8>> = OnceLock::new();
/// The folder the library was loaded in.
static LOADED_IN: OnceLock<Option<PathBuf>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static STREAMING: AtomicBool = AtomicBool::new(false);
static QUEUE: AtomicU64 = AtomicU64::new(0);
static SINK: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static WRITER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
/// Milliseconds the camera takes until its first picture.
static DELAY: AtomicU32 = AtomicU32::new(0);
/// Another program has it.
static BUSY: AtomicBool = AtomicBool::new(false);
static SEQUENCE: AtomicU32 = AtomicU32::new(0);

fn kind() -> &'static Kind {
    KIND.get().copied().unwrap_or(&VIVE)
}

impl Kind {
    fn whole(&self) -> [u32; 2] {
        [self.size[0] * self.cameras, self.size[1]]
    }

    fn bytes(&self) -> usize {
        let pixels = (self.whole()[0] * self.whole()[1]) as usize;
        match self.formats[1] {
            NV12 => pixels * 3 / 2,
            YUYV16 => pixels * 2,
            _ => pixels * 4,
        }
    }

    /// How far from the middle a direction at an angle lands, in focal
    /// lengths.
    fn radius(&self, angle: f32) -> f32 {
        let [a, b, c, d] = self.numbers.map(|number| number as f32);
        let t = angle * angle;
        angle * (1.0 + a * t + b * t * t + c * t * t * t + d * t * t * t * t)
    }

    /// The other way round: the angles for every 1000th of a focal length.
    fn angles(&self) -> Vec<f32> {
        let mut angle = 0.0;
        let next = |step: u32| {
            while angle < 1.5 && self.radius(angle) < step as f32 / 1000.0 {
                angle += 0.0002;
            }
            angle
        };
        (0..2500).map(next).collect()
    }

    /// The turn of a camera about the vertical axis, to the left.
    fn turn(&self, camera: u32) -> f32 {
        if camera == 0 {
            self.outwards
        } else {
            -self.outwards
        }
    }

    /// The camera's place on the head: rows of a matrix.
    fn to_head(&self, camera: u32) -> [[f32; 4]; 3] {
        let (sin, cos) = self.turn(camera).sin_cos();
        let x = if self.cameras < 2 { 0.03 } else { [-0.067, 0.067][camera as usize] };
        [[cos, 0.0, sin, x], [0.0, 1.0, 0.0, -0.03], [-sin, 0.0, cos, -0.07]]
    }

    /// What is seen at a pixel of a camera.
    fn seen(&self, angles: &[f32], camera: u32, x: u32, y: u32) -> [u8; 3] {
        let [cx, cy] = self.centers[camera as usize];
        let (across, down) = ((x as f32 + 0.5 - cx) / self.focal, (y as f32 + 0.5 - cy) / self.focal);
        let radius = across.hypot(down);
        let angle = angles[((radius * 1000.0) as usize).min(angles.len() - 1)];
        let aside = if radius > 0.0 { angle.sin() / radius } else { 1.0 };
        let ray = [across * aside, -down * aside, -angle.cos()];
        let (sin, cos) = self.turn(camera).sin_cos();
        scene([cos * ray[0] + sin * ray[2], ray[1], -sin * ray[0] + cos * ray[2]])
    }

    /// The whole picture as the queue has it.
    fn picture(&self) -> Vec<u8> {
        let [width, height] = self.whole();
        let angles = self.angles();
        let pixel = |x: u32, y: u32| self.seen(&angles, x / self.size[0], x % self.size[0], y);
        let mut bytes = Vec::with_capacity(self.bytes());
        // Black and white are 16 and 235 for the Vive, 0 and 255 for others.
        let video = |[r, g, b]: [u8; 3]| {
            let [r, g, b] = [r, g, b].map(f32::from);
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            let (u, v) = ((b - y) * 0.564, (r - y) * 0.713);
            if self.formats[1] == NV12 {
                [16.0 + y * 219.0 / 255.0, 128.0 + u * 224.0 / 255.0, 128.0 + v * 224.0 / 255.0].map(|v| v.round() as u8)
            } else {
                [y, 128.0 + u, 128.0 + v].map(|v| v.round().clamp(0.0, 255.0) as u8)
            }
        };
        match self.formats[1] {
            NV12 => {
                for y in 0..height {
                    bytes.extend((0..width).map(|x| video(pixel(x, y))[0]));
                }
                for y in (0..height).step_by(2) {
                    for x in (0..width).step_by(2) {
                        bytes.extend_from_slice(&video(pixel(x, y))[1..]);
                    }
                }
            }
            YUYV16 => {
                for y in 0..height {
                    for x in (0..width).step_by(2) {
                        let (left, right) = (video(pixel(x, y)), video(pixel(x + 1, y)));
                        bytes.extend_from_slice(&[left[0], left[1], right[0], left[2]]);
                    }
                }
            }
            _ => {
                for y in 0..height {
                    for x in 0..width {
                        let [r, g, b] = pixel(x, y);
                        bytes.extend_from_slice(&[r, g, b, 0]);
                    }
                }
            }
        }
        bytes
    }
}

/// What is around the headset, far away: white lines wherever the tangent to
/// the side or up is a multiple of a quarter; between them blue on the left,
/// red on the right, and more green above.
fn scene([x, y, z]: [f32; 3]) -> [u8; 3] {
    if z > -0.05 {
        return [40; 3];
    }
    let (x, y) = (x / -z, y / -z);
    let line = |at: f32| (at - (at * 4.0).round() / 4.0).abs() < 0.014;
    if line(x) || line(y) {
        return [255; 3];
    }
    let green = if y > 0.0 { 120 } else { 40 };
    if x > 0.0 {
        [180, green, 50]
    } else {
        [50, green, 180]
    }
}

/// Let the camera take so many milliseconds until its first picture.
pub fn delay(ms: u32) {
    DELAY.store(ms, Ordering::SeqCst);
}

/// Pretend that another program has the camera.
pub fn busy(is: bool) {
    BUSY.store(is, Ordering::SeqCst);
}

/// Note where the library is loaded.  The host calls this library's one
/// function right then.
pub fn loaded() {
    LOADED_IN.get_or_init(|| std::env::current_dir().ok());
}

/// The interface for the kind of this name, whose device is `device`.
pub fn component(host: &Host, device: u32, name: &str) -> *mut c_void {
    let kind = KIND.get_or_init(|| match name {
        "vive" => &VIVE,
        "index" => &INDEX,
        _ => &INDEX_JPEG,
    });
    PICTURE.get_or_init(|| kind.picture());
    ENABLED.store(host.bool("camera", "enableCamera").0, Ordering::SeqCst);
    if QUEUE.load(Ordering::SeqCst) == 0 {
        let size = (kind.bytes() as u32 + 0xdf) & !0xf;
        let (queue, error) = host.create_queue("/lighthouse/camera/raw_frames", size, 512, 4);
        called(format!("queue of {size} made, error {error}"));
        if error != 0 {
            return std::ptr::null_mut();
        }
        for (path, value) in [("/width", kind.whole()[0] as i32), ("/height", kind.whole()[1] as i32), ("/format", kind.formats[1])] {
            host.set_path_value(queue, host.path(path).0, 2, &value.to_le_bytes());
        }
        QUEUE.store(queue, Ordering::SeqCst);
    }
    let container = host.container(device);
    let layout: i32 = if kind.cameras > 1 { 0x22 } else { 0x1 };
    host.set_property(container, 1040, 2, &layout.to_le_bytes());
    let bytes = |camera| kind.to_head(camera).iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    host.set_property(container, 2016, 20, &bytes(0));
    host.set_property(container, 2055, 20, &(0..kind.cameras).flat_map(bytes).collect::<Vec<u8>>());
    (&raw const CAMERA).cast_mut().cast()
}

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
    pause_video_stream as *const (),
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

/// Whether the part of the library for the Vive's camera is found.
fn complete() -> bool {
    let Some(driver) = crate::driver() else { return false };
    // The section is named like the library.
    let library = format!("{}.{}", driver.section, if cfg!(windows) { "dll" } else { "so" });
    kind().formats[0] != NV12 || LOADED_IN.get().and_then(Option::as_ref).is_some_and(|folder| folder.join(library).is_file())
}

/// Write pictures until the stream is stopped.
fn write() {
    let Some(driver) = crate::driver() else { return };
    let (host, queue) = (&driver.host, QUEUE.load(Ordering::SeqCst));
    let picture = PICTURE.get_or_init(|| kind().picture());
    let [bytes, sequence, ticks] = ["/frame_size", "/frame_sequence", "/server_time_ticks"].map(|name| host.path(name).0);
    std::thread::sleep(Duration::from_millis(DELAY.load(Ordering::SeqCst).into()));
    while STREAMING.load(Ordering::SeqCst) {
        let (block, place, error) = host.write_block(queue);
        if error != 0 || place.is_null() {
            called(format!("no block, error {error}"));
            return;
        }
        // SAFETY: the queue's blocks are a little larger than a picture.
        unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), place, picture.len()) };
        host.set_path_value(block, bytes, 2, &(picture.len() as i32).to_le_bytes());
        host.set_path_value(block, sequence, 3, &u64::from(SEQUENCE.fetch_add(1, Ordering::SeqCst)).to_le_bytes());
        let taken = if kind().formats[0] == NV12 { 0 } else { taken_ticks() };
        host.set_path_value(block, ticks, 3, &taken.to_le_bytes());
        host.finish_block(queue, block);
        let sink = SINK.load(Ordering::SeqCst);
        if !sink.is_null() {
            // SAFETY: the host's object, whose table has one function.  It
            // stays until the host takes it back, after the stream stopped.
            unsafe {
                let function: unsafe extern "system" fn(*mut c_void) = std::mem::transmute(*(*sink.cast::<*const *const c_void>()));
                function(sink);
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

// SAFETY, for the functions below: the host calls them with places for what
// it wants to know.

unsafe extern "system" fn get_camera_frame_dimensions(_: Object, format: i32, width: *mut u32, height: *mut u32) -> u8 {
    if !ENABLED.load(Ordering::SeqCst) || format != kind().formats[0] {
        return 0;
    }
    width.write(kind().whole()[0]);
    height.write(kind().whole()[1]);
    1
}

unsafe extern "system" fn get_camera_frame_buffering_requirements(_: Object, count: *mut i32, size: *mut u32) -> u8 {
    count.write(4);
    size.write((kind().bytes() as u32 + 0xdf) & !0xf);
    u8::from(ENABLED.load(Ordering::SeqCst))
}

unsafe extern "system" fn set_camera_frame_buffering(_: Object, _: i32, _: *mut *mut c_void, size: u32) -> u8 {
    u8::from(size > 0xd0)
}

unsafe extern "system" fn set_camera_video_stream_format(_: Object, format: i32) -> u8 {
    called(format!("format set to {format}"));
    0
}

unsafe extern "system" fn get_camera_video_stream_format(_: Object) -> i32 {
    if ENABLED.load(Ordering::SeqCst) {
        kind().formats[0]
    } else {
        0
    }
}

unsafe extern "system" fn start_video_stream(_: Object) -> u8 {
    if !ENABLED.load(Ordering::SeqCst) {
        called("start refused: the settings leave the camera off".into());
        return 0;
    }
    if BUSY.load(Ordering::SeqCst) {
        called("start refused: another program has the camera".into());
        return 0;
    }
    called("start".into());
    STREAMING.store(true, Ordering::SeqCst);
    if complete() {
        *lock(&WRITER) = Some(std::thread::spawn(write));
    } else {
        called("a part of the camera's library isn't found".into());
    }
    1
}

unsafe extern "system" fn stop_video_stream(_: Object) {
    called("stop".into());
    STREAMING.store(false, Ordering::SeqCst);
    let writer = lock(&WRITER).take();
    if writer.is_some_and(|writer| writer.join().is_err()) {
        called("the writer failed".into());
    }
}

unsafe extern "system" fn is_video_stream_active(_: Object, paused: *mut u8, elapsed: *mut f32) -> u8 {
    paused.write(0);
    elapsed.write(0.0);
    u8::from(STREAMING.load(Ordering::SeqCst))
}

unsafe extern "system" fn get_video_stream_frame(_: Object) -> *const c_void {
    null()
}

unsafe extern "system" fn release_video_stream_frame(_: Object, _: *const c_void) {}

unsafe extern "system" fn set_auto_exposure(_: Object, _: u8) -> u8 {
    0
}

unsafe extern "system" fn pause_video_stream(_: Object) -> u8 {
    0
}

/// Points of the undistorted picture, which shows things smaller.
unsafe extern "system" fn get_camera_distortion(_: Object, camera: u32, u: f32, v: f32, x: *mut f32, y: *mut f32) -> u8 {
    let kind = kind();
    if camera >= kind.cameras {
        return 0;
    }
    let center = kind.centers[camera as usize];
    let ray = [0, 1].map(|i| {
        let around = [u, v][i] * kind.undistorted[i] as f32 - (center[i] + (kind.undistorted[i] as f32 - kind.size[i] as f32) / 2.0);
        around / (kind.focal * 0.7)
    });
    let tangent = ray[0].hypot(ray[1]);
    let scale = if tangent > 0.0 { kind.radius(tangent.atan()) / tangent } else { 1.0 };
    x.write((center[0] + kind.focal * ray[0] * scale) / kind.size[0] as f32);
    y.write((center[1] + kind.focal * ray[1] * scale) / kind.size[1] as f32);
    1
}

unsafe extern "system" fn get_camera_projection(_: Object, camera: u32, _: i32, _: f32, _: f32, matrix: *mut [[f32; 4]; 4]) -> u8 {
    let kind = kind();
    let ([width, height], center) = (kind.whole().map(|s| s as f32), kind.centers[camera.min(1) as usize]);
    let across = [2.0 * kind.focal * 0.7 / width, 0.0, 1.0 - 2.0 * center[0] / width, 0.0];
    let down = [0.0, 2.0 * kind.focal * 0.7 / height, 1.0 - 2.0 * center[1] / height, 0.0];
    matrix.write([across, down, [0.0, 0.0, -1.0, -0.1], [0.0, 0.0, -1.0, 0.0]]);
    1
}

unsafe extern "system" fn set_frame_rate(_: Object, _: i32, _: i32) -> u8 {
    1
}

unsafe extern "system" fn set_camera_video_sink_callback(_: Object, sink: *mut c_void) -> u8 {
    SINK.store(sink, Ordering::SeqCst);
    1
}

unsafe extern "system" fn get_camera_compatibility_mode(_: Object, mode: *mut i32) -> u8 {
    mode.write(7);
    1
}

unsafe extern "system" fn set_camera_compatibility_mode(_: Object, _: i32) -> u8 {
    0
}

unsafe extern "system" fn get_camera_frame_bounds(
    _: Object,
    frame_type: i32,
    left: *mut u32,
    top: *mut u32,
    width: *mut u32,
    height: *mut u32,
) -> u8 {
    let size = if frame_type == 2 { [kind().undistorted[0] * kind().cameras, kind().undistorted[1]] } else { kind().whole() };
    left.write(0);
    top.write(0);
    width.write(size[0]);
    height.write(size[1]);
    1
}

unsafe extern "system" fn get_camera_intrinsics(
    _: Object,
    camera: u32,
    frame_type: i32,
    focal: *mut [f32; 2],
    center: *mut [f32; 2],
    lens: *mut i32,
    numbers: *mut [f64; 8],
) -> u8 {
    let kind = kind();
    if camera >= kind.cameras || !ENABLED.load(Ordering::SeqCst) {
        return 0;
    }
    lens.write(kind.lens);
    let [a, b, c, d] = kind.numbers;
    numbers.write([a, b, c, d, 0.0, 0.0, 0.0, 0.0]);
    if frame_type == 0 {
        // Nothing but the kind of lens.
        focal.write([0.0; 2]);
        center.write([0.0; 2]);
        return 1;
    }
    let around = if frame_type == 2 { kind.undistorted } else { kind.size };
    focal.write([kind.focal; 2]);
    center.write([0, 1].map(|i| kind.centers[camera as usize][i] + (around[i] as f32 - kind.size[i] as f32) / 2.0));
    1
}
