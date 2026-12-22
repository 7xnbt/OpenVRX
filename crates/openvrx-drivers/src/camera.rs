//! The camera of a headset whose driver has one (`IVRCameraComponent_003`),
//! as SteamVR uses it for its room view.
//!
//! A thread of its own streams from the camera while somebody wants the
//! pictures ([`CameraFeed::wanted`]), turns each into RGBA and puts it into
//! the feed, where the compositor takes it.  It stops the stream before the
//! device is deactivated.
//!
//! Drivers hand pictures over in one of two ways: `GetVideoStreamFrame`, or a
//! block queue (`IVRBlockQueue`) whose path contains `/camera/`, which is what
//! Oasis does for Windows Mixed Reality headsets.  While the stream runs, such
//! queues have a reader, and the stream takes what is newer.
//!
//! The exposure is left to the driver unless the user turned automatic
//! exposure off: the cameras of inside-out headsets are the ones their
//! tracking looks through, and another exposure can make it lose its way.
//!
//! Drivers send pictures in several formats.  Those this module can't turn
//! into colours are refused with a reason the user sees, never shown as
//! something else.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use glam::{Affine3A, Mat3A, Vec3A};
use openvrx_core::camera::{CameraFeed, CameraFrame, CameraInfo, CameraState, FrameLayout, StreamRequest};
use openvrx_core::display::Fov;
use openvrx_core::properties::{tag, PropertyStore};
use openvrx_core::time::shared_now_ns;

use crate::interfaces::QueueReader;
use crate::openvr::driver_side::{call, CameraVtable};
use crate::openvr::Pointer;

/// `Prop_CameraFrameLayout_Int32`.
const FRAME_LAYOUT: u32 = 1040;
/// `Prop_CameraToHeadTransform_Matrix34`.
const TO_HEAD: u32 = 2016;
/// `Prop_CameraToHeadTransforms_Matrix34_Array`.
const TO_HEADS: u32 = 2055;
/// `VRTrackedCameraFrameType_Distorted`: the pictures as they come.
const DISTORTED: i32 = 0;
/// How long the thread waits for a picture before it looks around.
const WAIT: Duration = Duration::from_millis(15);
/// How often it looks whether pictures are wanted while they aren't.
const IDLE: Duration = Duration::from_millis(50);
/// The part of the path of block queues with camera pictures.
const CAMERA_QUEUES: &str = "/camera/";
/// How long a stream may run without a picture before the user is told.
const SILENT: Duration = Duration::from_secs(3);

/// `ECameraVideoStreamFormat`.
mod format {
    pub const RAW10: i32 = 1;
    pub const NV12: i32 = 2;
    pub const RGB24: i32 = 3;
    pub const NV12_2: i32 = 4;
    pub const YUYV16: i32 = 5;
    pub const BAYER16BG: i32 = 6;
    pub const MJPEG: i32 = 7;
    pub const RGBX32: i32 = 8;

    /// Formats that can be shown, the cheapest to turn into colours first.
    pub const SHOWN: [i32; 7] = [RGBX32, RGB24, YUYV16, NV12, NV12_2, BAYER16BG, MJPEG];

    pub fn name(format: i32) -> String {
        match format {
            RAW10 => "RAW10".into(),
            NV12 => "NV12".into(),
            RGB24 => "RGB24".into(),
            NV12_2 => "NV12 (twice as high)".into(),
            YUYV16 => "YUYV16".into(),
            BAYER16BG => "Bayer BG (16 bits)".into(),
            MJPEG => "MJPEG".into(),
            RGBX32 => "RGBX32".into(),
            other => format!("format {other}"),
        }
    }
}

/// `CameraVideoStreamFrame_t`.
#[repr(C)]
struct StreamFrame {
    format: i32,
    width: u32,
    height: u32,
    image_data_size: u32,
    sequence: u32,
    buffer_index: u32,
    buffer_count: u32,
    exposure_time: u32,
    isp_frame_time_stamp: u32,
    isp_reference_time_stamp: u32,
    sync_counter: u32,
    cam_sync_events: u32,
    isp_sync_events: u32,
    reference_cam_sync_time: f64,
    frame_elapsed_time: f64,
    frame_delivery_rate: f64,
    capture_time_driver_absolute: f64,
    capture_time_server_relative: f64,
    capture_ticks_server_absolute: u64,
    capture_time_client_relative: f64,
    sync_marker_error: f64,
    /// `TrackedDevicePose_t`, which isn't used.
    raw_pose: [u8; 80],
    image_data: u64,
}

const _: () = assert!(std::mem::size_of::<StreamFrame>() == 208);
const _: () = assert!(std::mem::offset_of!(StreamFrame, image_data) == 200);

/// The camera of one headset, streaming while its pictures are wanted.
pub(crate) struct Camera {
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Camera {
    /// Watch the feed and stream when it wants pictures.
    ///
    /// # Safety
    /// `component` must stay alive until [`Camera::stop`] has returned.
    pub(crate) unsafe fn start(component: Pointer<CameraVtable>, feed: Arc<CameraFeed>, properties: &PropertyStore, serial: String) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let info = CameraInfo {
            layout: properties.int32(FRAME_LAYOUT).map(FrameLayout::from_openvr).unwrap_or_default(),
            to_head: to_head(properties),
            fov: [None; 2],
        };
        tracing::info!(serial, layout = ?info.layout, "the headset has a camera");
        feed.set_info(Some(info.clone()));
        let ending = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("openvrx-camera".into())
            .spawn(move || Watcher { component, feed, info, serial, stop: ending }.run());
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                tracing::warn!(%error, "the camera can't be watched");
                None
            }
        };
        Self { stop, thread: Mutex::new(thread) }
    }

    /// End the stream and the thread.  Returns when the driver isn't called
    /// any more.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(thread) = thread {
            if thread.join().is_err() {
                tracing::error!("the camera's thread failed");
            }
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Where the cameras are on the headset.
fn to_head(properties: &PropertyStore) -> [Option<Affine3A>; 2] {
    let matrices: Vec<[[f32; 4]; 3]> = match properties.get(TO_HEADS) {
        Some(value) if value.tag == tag::MATRIX34 && !value.data.is_empty() && value.data.len() % 48 == 0 => value
            .data
            .chunks_exact(48)
            .map(|chunk| {
                let number = |i: usize| f32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap_or_default());
                [[number(0), number(1), number(2), number(3)], [number(4), number(5), number(6), number(7)], [
                    number(8),
                    number(9),
                    number(10),
                    number(11),
                ]]
            })
            .collect(),
        _ => properties.get(TO_HEAD).and_then(|value| value.as_matrix34()).into_iter().collect(),
    };
    let affine = |m: &[[f32; 4]; 3]| {
        let affine = Affine3A::from_mat3_translation(
            Mat3A::from_cols(
                Vec3A::new(m[0][0], m[1][0], m[2][0]),
                Vec3A::new(m[0][1], m[1][1], m[2][1]),
                Vec3A::new(m[0][2], m[1][2], m[2][2]),
            )
            .into(),
            glam::Vec3::new(m[0][3], m[1][3], m[2][3]),
        );
        affine.is_finite().then_some(affine)
    };
    [matrices.first().and_then(affine), matrices.get(1).and_then(affine)]
}

/// The camera's thread.
struct Watcher {
    component: Pointer<CameraVtable>,
    feed: Arc<CameraFeed>,
    info: CameraInfo,
    serial: String,
    stop: Arc<AtomicBool>,
}

impl Watcher {
    fn run(self) {
        crate::system::give_way();
        let mut stream: Option<Stream> = None;
        // After a failure nothing is tried again until the pictures are
        // wanted anew.
        let mut failed = false;
        // What OpenVRX told the driver about the exposure: nothing at first.
        let mut exposure = None;
        while !self.stop.load(Ordering::Acquire) {
            if !self.feed.wanted() {
                failed = false;
                if let Some(stream) = stream.take() {
                    // SAFETY: the component is alive until `stop` returns.
                    unsafe { stream.close(self.component) };
                    tracing::info!(serial = self.serial, "the camera stopped");
                    self.feed.set_state(CameraState::Idle);
                }
                std::thread::sleep(IDLE);
                continue;
            }
            if failed {
                std::thread::sleep(IDLE);
                continue;
            }
            match &mut stream {
                // SAFETY: as above.
                Some(open) => unsafe { open.next(self.component, &self.feed, &mut exposure) },
                None => {
                    self.feed.set_state(CameraState::Starting);
                    // SAFETY: as above.
                    match unsafe { Stream::open(self.component, &self.feed, &self.info, &mut exposure) } {
                        Ok(open) => {
                            tracing::info!(serial = self.serial, format = format::name(open.format), "the camera started");
                            stream = Some(open);
                        }
                        Err(why) => {
                            tracing::warn!(serial = self.serial, "the camera can't be used: {why}");
                            self.feed.set_state(CameraState::Failed(why));
                            failed = true;
                        }
                    }
                }
            }
        }
        if let Some(stream) = stream {
            // SAFETY: as above.
            unsafe { stream.close(self.component) };
        }
        self.feed.set_info(None);
    }
}

/// Told by the driver that a picture is ready: `ICameraVideoSinkCallback`.
#[repr(C)]
struct Sink {
    vtable: *const SinkVtable,
    ready: Arc<(Mutex<bool>, Condvar)>,
}

#[repr(C)]
struct SinkVtable {
    on_camera_video_sink_callback: unsafe extern "system" fn(*mut Sink),
}

static SINK: SinkVtable = SinkVtable { on_camera_video_sink_callback: picture_ready };

unsafe extern "system" fn picture_ready(sink: *mut Sink) {
    // SAFETY: the driver calls with the object it was given, which lives
    // until it is taken back.
    let (ready, wake) = &*unsafe { &*sink }.ready;
    *ready.lock().unwrap_or_else(PoisonError::into_inner) = true;
    wake.notify_one();
}

/// A running stream.
struct Stream {
    format: i32,
    /// The size of a whole picture, as the driver says, for pictures from a
    /// queue.
    size: [u32; 2],
    /// The pictures' memory; the driver writes into it.
    _buffers: Vec<Vec<u64>>,
    sink: Option<Box<Sink>>,
    /// Tells drivers that their camera queues are read.
    queue: QueueReader,
    request: StreamRequest,
    /// For the rate: pictures since `since`.
    counted: u32,
    since: Instant,
    started: Instant,
    /// Where the pictures came from, once that was said.
    source: Option<&'static str>,
    /// What was said last about pictures that couldn't be shown.
    complaint: Option<String>,
    /// Why there is no picture, as the user was told last.
    told: Option<String>,
}

impl Stream {
    /// Set the camera up and start it.
    ///
    /// # Safety
    /// The component must be alive.
    unsafe fn open(camera: Pointer<CameraVtable>, feed: &CameraFeed, info: &CameraInfo, exposure: &mut Option<bool>) -> Result<Self, String> {
        // The driver's own format if it can be shown: asking a camera for
        // another one can reconfigure it, and the `lighthouse` and Oasis
        // drivers send NV12 anyway.
        let native = call!(camera, get_camera_video_stream_format);
        let chosen = format::SHOWN.contains(&native).then_some(native).or_else(|| {
            format::SHOWN.into_iter().find(|&wanted| {
                call!(camera, set_camera_video_stream_format, wanted) != 0 && call!(camera, get_camera_video_stream_format) == wanted
            })
        });
        let Some(format) = chosen else {
            return Err(format!("the camera sends {} pictures, which OpenVRX can't show yet", format::name(native)));
        };
        let mut info = info.clone();
        info.fov = fields_of_view(camera, format, info.layout);
        let (mut width, mut height) = (0u32, 0u32);
        if call!(camera, get_camera_frame_dimensions, format, &mut width, &mut height) == 0 {
            (width, height) = (0, 0);
        }
        feed.set_info(Some(info));

        let (mut count, mut size) = (0i32, 0u32);
        let mut buffers = Vec::new();
        if call!(camera, get_camera_frame_buffering_requirements, &mut count, &mut size) != 0 && size > 0 {
            let count = count.clamp(1, 8);
            buffers = (0..count).map(|_| vec![0u64; (size as usize).div_ceil(8)]).collect();
            let mut addresses: Vec<*mut c_void> = buffers.iter_mut().map(|buffer| buffer.as_mut_ptr().cast()).collect();
            if call!(camera, set_camera_frame_buffering, count, addresses.as_mut_ptr(), size) == 0 {
                return Err("the camera didn't take the memory for its pictures".into());
            }
        }
        let mut sink = Box::new(Sink { vtable: &SINK, ready: Arc::new((Mutex::new(false), Condvar::new())) });
        let told = call!(camera, set_camera_video_sink_callback, (&mut *sink as *mut Sink).cast()) != 0;
        let request = feed.request();
        apply(camera, request, exposure);
        // Before the start: drivers ask then whether anybody reads.
        let queue = QueueReader::new(CAMERA_QUEUES);
        if call!(camera, start_video_stream) == 0 {
            if told {
                call!(camera, set_camera_video_sink_callback, std::ptr::null_mut());
            }
            return Err("the camera didn't start".into());
        }
        let now = Instant::now();
        Ok(Self {
            format,
            size: [width, height],
            _buffers: buffers,
            sink: told.then_some(sink),
            queue,
            request,
            counted: 0,
            since: now,
            started: now,
            source: None,
            complaint: None,
            told: None,
        })
    }

    /// Wait a moment for a picture and pass it on.
    ///
    /// # Safety
    /// The component must be alive.
    unsafe fn next(&mut self, camera: Pointer<CameraVtable>, feed: &CameraFeed, exposure: &mut Option<bool>) {
        let request = feed.request();
        if request != self.request {
            apply(camera, request, exposure);
            self.request = request;
        }
        match &self.sink {
            Some(sink) => {
                let (ready, wake) = &*sink.ready;
                let mut ready = ready.lock().unwrap_or_else(PoisonError::into_inner);
                if !*ready {
                    ready = wake.wait_timeout(ready, WAIT).unwrap_or_else(PoisonError::into_inner).0;
                }
                *ready = false;
            }
            None => std::thread::sleep(Duration::from_millis(4)),
        }
        let frame = call!(camera, get_video_stream_frame).cast::<StreamFrame>();
        let given = if frame.is_null() {
            None
        } else {
            // SAFETY: the driver hands a picture that stays until it is given
            // back.
            let picture = unsafe { read(&*frame) };
            call!(camera, release_video_stream_frame, frame.cast());
            Some(picture)
        };
        let picture = match given {
            Some(Ok(picture)) => Some(("the driver's frames", Ok(picture))),
            // A frame without pixels: they may be in the queue.
            other => match self.queue.newest() {
                Some(block) => Some(("the driver's camera queue", self.from_queue(&block))),
                None => other.map(|picture| ("the driver's frames", picture)),
            },
        };
        match picture {
            Some((source, Ok(picture))) => {
                if self.source.replace(source).is_none() {
                    tracing::info!(source, size = ?picture.size, "the camera's pictures arrive");
                }
                feed.publish(picture);
                self.count(feed, true);
            }
            Some((source, Err(why))) => {
                if self.complaint.as_ref() != Some(&why) {
                    tracing::warn!(source, "a picture of the camera can't be shown: {why}");
                    self.complaint = Some(why.clone());
                }
                self.count(feed, false);
            }
            None => self.count(feed, false),
        }
        if self.source.is_none() && self.started.elapsed() >= SILENT {
            let why = match &self.complaint {
                Some(why) => format!("the camera's picture can't be shown: {why}"),
                None => "the camera runs, but its driver sends no pictures".to_owned(),
            };
            // The reason can change: pictures that come late may be unusable.
            if self.told.as_ref() != Some(&why) {
                tracing::warn!(format = format::name(self.format), "{why}");
                feed.set_state(CameraState::Failed(why.clone()));
                self.told = Some(why);
            }
        }
    }

    /// A picture from a block queue: only pixels, as big as the driver says
    /// whole pictures are.
    fn from_queue(&self, block: &crate::interfaces::QueueBlock) -> Result<CameraFrame, String> {
        if self.size[0] == 0 || self.size[1] == 0 {
            return Err(format!("the driver doesn't say how big the pictures in `{}` are", block.path));
        }
        let (size, rgba) = to_rgba(self.format, self.size, &block.data)?;
        Ok(CameraFrame { size, rgba, sequence: block.number as u32, received_ns: shared_now_ns() })
    }

    /// Count a picture and say how many come a second.
    fn count(&mut self, feed: &CameraFeed, picture: bool) {
        self.counted += u32::from(picture);
        let elapsed = self.since.elapsed();
        let first = picture && self.counted == 1 && !matches!(feed.state(), CameraState::Streaming { .. });
        // Until a picture came, the state says why none is there.
        if !first && self.source.is_none() {
            return;
        }
        if first || elapsed >= Duration::from_secs(1) {
            let rate = if first { 0.0 } else { self.counted as f32 / elapsed.as_secs_f32() };
            feed.set_state(CameraState::Streaming { format: format::name(self.format), rate });
            if !first {
                (self.counted, self.since) = (0, Instant::now());
            }
        }
    }

    /// Stop the stream.
    ///
    /// # Safety
    /// The component must be alive.
    unsafe fn close(self, camera: Pointer<CameraVtable>) {
        call!(camera, stop_video_stream);
        if self.sink.is_some() {
            call!(camera, set_camera_video_sink_callback, std::ptr::null_mut());
        }
        // The buffers and the sink go only now.
    }
}

/// Ask for the frame rate and exposure of the settings.  The driver's own
/// automatic exposure is left alone until the user turns it off; `exposure`
/// is what the driver was told so far.
///
/// # Safety
/// The component must be alive.
unsafe fn apply(camera: Pointer<CameraVtable>, request: StreamRequest, exposure: &mut Option<bool>) {
    if request.frame_rate > 0 {
        let rate = request.frame_rate as i32;
        if call!(camera, set_frame_rate, rate, rate) == 0 {
            tracing::info!(rate, "the camera keeps its own frame rate");
        }
    }
    if exposure_call(*exposure, request.auto_exposure) {
        if call!(camera, set_auto_exposure, u8::from(request.auto_exposure)) == 0 {
            tracing::info!(auto = request.auto_exposure, "the camera's exposure stays as it is");
        }
        *exposure = Some(request.auto_exposure);
    }
}

/// Whether the driver has to be told about the exposure: when the user wants
/// it fixed, or automatic again after that.
fn exposure_call(told: Option<bool>, automatic: bool) -> bool {
    match told {
        None => !automatic,
        Some(told) => told != automatic,
    }
}

/// What each camera sees, from what the driver says about its lens.
///
/// # Safety
/// The component must be alive.
unsafe fn fields_of_view(camera: Pointer<CameraVtable>, format: i32, layout: FrameLayout) -> [Option<Fov>; 2] {
    let (mut width, mut height) = (0u32, 0u32);
    if call!(camera, get_camera_frame_dimensions, format, &mut width, &mut height) == 0 || width == 0 || height == 0 {
        return [None; 2];
    }
    let part = match layout {
        FrameLayout::Mono => [width, height],
        FrameLayout::LeftRight => [width / 2, height],
        FrameLayout::TopBottom => [width, height / 2],
    };
    let mut fov = [None; 2];
    for (index, slot) in fov.iter_mut().enumerate().take(layout.cameras()) {
        let (mut focal, mut center, mut kind, mut coefficients) = ([0f32; 2], [0f32; 2], 0i32, [0f64; 8]);
        let told = call!(camera, get_camera_intrinsics, index as u32, DISTORTED, &mut focal, &mut center, &mut kind, &mut coefficients) != 0;
        *slot = if told { from_intrinsics(focal, center, part) } else { None }.or_else(|| {
            let mut projection = [[0f32; 4]; 4];
            (call!(camera, get_camera_projection, index as u32, DISTORTED, 0.1, 100.0, &mut projection) != 0)
                .then(|| from_projection(&projection))
                .flatten()
        });
    }
    fov
}

/// The view of a camera from its focal length and centre, in pixels of its
/// part of the frame.
fn from_intrinsics(focal: [f32; 2], center: [f32; 2], size: [u32; 2]) -> Option<Fov> {
    let [fx, fy] = focal;
    let [cx, cy] = center;
    let [w, h] = size.map(|v| v as f32);
    if !(fx > 0.0 && fy > 0.0 && cx.is_finite() && cy.is_finite()) {
        return None;
    }
    usable(Fov { left: -cx / fx, right: (w - cx) / fx, up: cy / fy, down: -(h - cy) / fy })
}

/// The view of a camera from an OpenVR projection matrix (rows), whose y
/// points down as in `IVRSystem::GetProjectionRaw`.
fn from_projection(m: &[[f32; 4]; 4]) -> Option<Fov> {
    if m[0][0] == 0.0 || m[1][1] == 0.0 {
        return None;
    }
    let (left, right) = ((m[0][2] - 1.0) / m[0][0], (m[0][2] + 1.0) / m[0][0]);
    let (top, bottom) = ((m[1][2] - 1.0) / m[1][1], (m[1][2] + 1.0) / m[1][1]);
    usable(Fov { left, right, up: -top, down: -bottom })
}

fn usable(fov: Fov) -> Option<Fov> {
    let values = [fov.left, fov.right, fov.up, fov.down];
    (values.iter().all(|v| v.is_finite() && v.abs() < 20.0) && fov.left < fov.right && fov.down < fov.up).then_some(fov)
}

/// A picture of the driver as RGBA.
fn read(frame: &StreamFrame) -> Result<CameraFrame, String> {
    if frame.image_data == 0 || frame.image_data_size == 0 {
        return Err("it has no pixels".into());
    }
    // SAFETY: the driver says that this many bytes are there.
    let data = unsafe { std::slice::from_raw_parts(frame.image_data as usize as *const u8, frame.image_data_size as usize) };
    let (size, rgba) = to_rgba(frame.format, [frame.width, frame.height], data)?;
    Ok(CameraFrame { size, rgba, sequence: frame.sequence, received_ns: shared_now_ns() })
}

/// Turn pixels of a format into RGBA.  Returns the size, which only a JPEG
/// picture decides for itself.
fn to_rgba(format: i32, [width, height]: [u32; 2], data: &[u8]) -> Result<([u32; 2], Vec<u8>), String> {
    if format == format::MJPEG {
        let picture = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg).map_err(|e| format!("the JPEG picture can't be read: {e}"))?;
        let picture = picture.to_rgba8();
        return Ok(([picture.width(), picture.height()], picture.into_raw()));
    }
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("it is {width}×{height} pixels"));
    }
    let pixels = w * h;
    let needed = match format {
        format::RGB24 => pixels * 3,
        format::RGBX32 => pixels * 4,
        format::YUYV16 | format::BAYER16BG => pixels * 2,
        // Some drivers leave out the colours of the grey pictures of their
        // tracking cameras.
        format::NV12 | format::NV12_2 if data.len() < pixels + pixels / 2 => pixels,
        format::NV12 | format::NV12_2 => pixels + pixels / 2,
        other => return Err(format!("{} can't be shown", format::name(other))),
    };
    if data.len() < needed {
        return Err(format!("it has {} bytes, and {width}×{height} {} pixels need {needed}", data.len(), format::name(format)));
    }
    let mut rgba = vec![255u8; pixels * 4];
    match format {
        format::RGB24 => {
            for (out, rgb) in rgba.chunks_exact_mut(4).zip(data.chunks_exact(3)) {
                out[..3].copy_from_slice(rgb);
            }
        }
        format::RGBX32 => {
            for (out, rgbx) in rgba.chunks_exact_mut(4).zip(data.chunks_exact(4)) {
                out[..3].copy_from_slice(&rgbx[..3]);
            }
        }
        format::YUYV16 => {
            for (out, yuyv) in rgba.chunks_exact_mut(8).zip(data.chunks_exact(4)) {
                let (u, v) = (yuyv[1], yuyv[3]);
                out[..3].copy_from_slice(&yuv(yuyv[0], u, v));
                out[4..7].copy_from_slice(&yuv(yuyv[2], u, v));
            }
        }
        format::NV12 | format::NV12_2 => {
            let (luma, chroma) = data.split_at(pixels);
            for y in 0..h {
                for x in 0..w {
                    let pair = (y / 2) * w + (x / 2) * 2;
                    let (u, v) = (chroma.get(pair).copied().unwrap_or(128), chroma.get(pair + 1).copied().unwrap_or(128));
                    let at = (y * w + x) * 4;
                    rgba[at..at + 3].copy_from_slice(&yuv(luma[y * w + x], u, v));
                }
            }
        }
        format::BAYER16BG => {
            // Blue, green / green, red; ten bits in sixteen.
            let sample = |x: usize, y: usize| {
                let (x, y) = (x.min(w - 1), y.min(h - 1));
                let at = (y * w + x) * 2;
                (u16::from_le_bytes([data[at], data[at + 1]]) >> 2).min(255) as u8
            };
            for y in (0..h).step_by(2) {
                for x in (0..w).step_by(2) {
                    let blue = sample(x, y);
                    let green = ((u16::from(sample(x + 1, y)) + u16::from(sample(x, y + 1))) / 2) as u8;
                    let red = sample(x + 1, y + 1);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        if x + dx < w && y + dy < h {
                            let at = ((y + dy) * w + x + dx) * 4;
                            rgba[at..at + 3].copy_from_slice(&[red, green, blue]);
                        }
                    }
                }
            }
        }
        _ => unreachable!("checked above"),
    }
    Ok(([width, height], rgba))
}

/// One pixel of video (BT.601, studio range) as RGB.
fn yuv(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = i32::from(y) - 16;
    let (d, e) = (i32::from(u) - 128, i32::from(v) - 128);
    let clamp = |value: i32| ((value + 128) >> 8).clamp(0, 255) as u8;
    [clamp(298 * c + 409 * e), clamp(298 * c - 100 * d - 208 * e), clamp(298 * c + 516 * d)]
}

#[cfg(test)]
mod tests {
    use openvrx_core::properties::PropertyValue;

    use super::*;

    #[test]
    fn pictures_of_every_shown_format_become_colors() {
        let two = [2, 1];
        assert_eq!(to_rgba(format::RGB24, two, &[1, 2, 3, 4, 5, 6]).unwrap().1, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(to_rgba(format::RGBX32, two, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap().1, [1, 2, 3, 255, 4, 5, 6, 255]);
        // Studio black and white, without colour.
        assert_eq!(to_rgba(format::YUYV16, two, &[16, 128, 235, 128]).unwrap().1, [0, 0, 0, 255, 255, 255, 255, 255]);
        let nv12 = to_rgba(format::NV12, [2, 2], &[235, 235, 16, 16, 128, 128]).unwrap().1;
        assert_eq!((&nv12[..4], &nv12[8..12]), (&[255, 255, 255, 255][..], &[0, 0, 0, 255][..]));
        // Blue 1023, greens 512, red 0.
        let bayer: Vec<u8> = [1023u16, 512, 512, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(&to_rgba(format::BAYER16BG, [2, 2], &bayer).unwrap().1[..4], &[0, 128, 255, 255]);
    }

    #[test]
    fn grey_pictures_without_colours_are_shown_grey() {
        let (size, rgba) = to_rgba(format::NV12, [2, 2], &[16, 235, 16, 235]).expect("a picture");
        assert_eq!(size, [2, 2]);
        assert_eq!(&rgba[..8], &[0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn the_drivers_exposure_is_left_alone_until_the_user_wants_another() {
        assert!(!exposure_call(None, true));
        assert!(exposure_call(None, false));
        assert!(!exposure_call(Some(false), false));
        assert!(exposure_call(Some(false), true), "automatic again");
        assert!(!exposure_call(Some(true), true));
    }

    #[test]
    fn pictures_that_cant_be_shown_are_refused_with_a_reason() {
        assert!(to_rgba(format::RAW10, [2, 2], &[0; 8]).unwrap_err().contains("RAW10"));
        assert!(to_rgba(format::RGB24, [2, 2], &[0; 3]).unwrap_err().contains("bytes"));
        assert!(to_rgba(format::RGB24, [0, 2], &[0; 3]).is_err());
        assert!(to_rgba(format::MJPEG, [2, 2], &[1, 2, 3]).is_err());
    }

    #[test]
    fn the_view_comes_from_the_lens() {
        let fov = from_intrinsics([100.0, 100.0], [50.0, 40.0], [100, 100]).unwrap();
        assert_eq!((fov.left, fov.right, fov.up, fov.down), (-0.5, 0.5, 0.4, -0.6));
        assert!(from_intrinsics([0.0, 100.0], [50.0, 40.0], [100, 100]).is_none());
        // left -1, right 1, top -1 (up), bottom 0.5 (down) in OpenVR's terms.
        let m = [[1.0, 0.0, 0.0, 0.0], [0.0, 2.0 / 1.5, -0.5 / 1.5, 0.0], [0.0; 4], [0.0; 4]];
        let fov = from_projection(&m).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
        assert!(near(fov.left, -1.0) && near(fov.right, 1.0) && near(fov.up, 1.0) && near(fov.down, -0.5), "{fov:?}");
    }

    #[test]
    fn the_cameras_are_placed_on_the_head() {
        let mut properties = PropertyStore::default();
        let shifted = |x: f32| [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -0.1]];
        properties.set(TO_HEAD, PropertyValue::matrix34(shifted(0.0)));
        assert_eq!(to_head(&properties)[0].unwrap().translation, glam::Vec3A::new(0.0, 0.0, -0.1));
        let both: Vec<u8> = [shifted(-0.03), shifted(0.03)].iter().flatten().flatten().flat_map(|v| v.to_le_bytes()).collect();
        properties.set(TO_HEADS, PropertyValue::raw(tag::MATRIX34, both));
        let [left, right] = to_head(&properties);
        assert_eq!((left.unwrap().translation.x, right.unwrap().translation.x), (-0.03, 0.03));
    }
}
