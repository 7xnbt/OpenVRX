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
//! Oasis does for Windows Mixed Reality headsets, and `lighthouse` for the
//! Vive and the Index, whose `GetVideoStreamFrame` never has anything.  While
//! the stream runs, such queues have a reader, and the stream takes what is
//! newer.  What the driver files under the queue about its pictures counts
//! more than what the camera says about itself ([`Described`]).
//!
//! The thread sleeps until a picture is there: the queue wakes it, or the
//! driver's call that one is ready.  When each was taken, and where the head
//! was then, is worked out in [`timing`].  What takes longer to find out goes
//! to another thread, which has time ([`study`]).
//!
//! The exposure is left to the driver unless the user turned automatic
//! exposure off: the cameras of inside-out headsets are the ones their
//! tracking looks through, and another exposure can make it lose its way.
//!
//! Drivers send pictures in several formats.  Those this module can't turn
//! into colours are refused with a reason the user sees, never shown as
//! something else.  Whatever goes wrong is logged with the numbers it takes
//! to find out why from one run on a real headset.

mod clock;
mod delay;
mod distance;
mod memory;
mod optics;
mod pixels;
#[cfg(test)]
mod room;
mod sight;
mod study;
mod timing;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_core::camera::{CameraFeed, CameraFrame, CameraInfo, CameraState, FrameLayout, StreamRequest};
use openvrx_core::pose::Pose;
use openvrx_core::properties::PropertyStore;
use openvrx_core::time::shared_now_ns;

use self::pixels::{format, to_rgba, Range};
use self::study::Study;
pub(crate) use self::study::GUESSED_OFF;
use self::timing::{Numbered, Taken, Timing};
pub(crate) use self::memory::{keeper, recall};
pub(crate) use self::timing::{Keep, Learned};
use crate::interfaces::{Bell, Described, QueueBlock, QueueReader};
use crate::openvr::driver_side::{call, CameraVtable};
use crate::openvr::Pointer;

/// `Prop_CameraFrameLayout_Int32`.
const FRAME_LAYOUT: u32 = 1040;
/// How long the thread waits for a picture before it looks around.
const WAIT: Duration = Duration::from_millis(15);
/// The same with a driver that may not say when one is ready.
const LOOK: Duration = Duration::from_millis(4);
/// About how many milliseconds a picture is on its way, for drivers that
/// don't tell and until the pictures do: half its exposure, reading it out,
/// and the cable.
pub(crate) const ON_ITS_WAY_MS: f64 = 30.0;
/// How often it looks whether pictures are wanted while they aren't.
const IDLE: Duration = Duration::from_millis(50);
/// The part of the path of block queues with camera pictures.
const CAMERA_QUEUES: &str = "/camera/";
/// How long a stream may run without another picture before the user is told.
const SILENT: Duration = Duration::from_secs(2);
/// The same for its first picture: cameras need a while to start.
const FIRST: Duration = Duration::from_secs(5);
/// How long a stream may bring nothing at all before it is ended and started
/// over.  Longer than [`FIRST`], so that a slow camera gets its time.
const LIFELESS: Duration = Duration::from_secs(10);
/// How long after a failure a camera that is still wanted is tried again.
const RETRY: Duration = Duration::from_secs(3);
/// The longest pause between two starts of a camera that never brings
/// anything.
const LONGEST_RETRY: Duration = Duration::from_secs(30);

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
    /// Watch the feed and stream when it wants pictures.  `supposed`: how
    /// long its pictures are probably on their way.  What they tell about
    /// that goes to `keep`.
    ///
    /// # Safety
    /// `component` must stay alive until [`Camera::stop`] has returned.
    pub(crate) unsafe fn start(component: Pointer<CameraVtable>, feed: Arc<CameraFeed>, properties: &PropertyStore, serial: String, supposed: Learned, keep: Keep) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let info = CameraInfo {
            layout: properties.int32(FRAME_LAYOUT).map(FrameLayout::from_openvr).unwrap_or_default(),
            to_head: optics::to_head(properties),
            lens: [None; 2],
        };
        tracing::info!(serial, layout = ?info.layout, to_head = ?info.to_head, "the headset has a camera");
        feed.set_info(Some(info.clone()));
        let ending = Arc::clone(&stop);
        let timing = Timing::new(supposed, Some(keep));
        let study = Study::start(Timing::student(supposed), crate::system::go_last)
            .inspect_err(|error| tracing::warn!(%error, "nothing is learned from the camera's pictures: there is no thread for it"))
            .ok();
        let thread = std::thread::Builder::new()
            .name("openvrx-camera".into())
            .spawn(move || Watcher { component, feed, info, serial, stop: ending }.run(timing, study));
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

/// The camera's thread.
struct Watcher {
    component: Pointer<CameraVtable>,
    feed: Arc<CameraFeed>,
    info: CameraInfo,
    serial: String,
    stop: Arc<AtomicBool>,
}

/// Why there is no stream although pictures are wanted.  The user sees the
/// reason until the camera works, or until nobody wants the pictures any more.
struct Failure {
    at: Instant,
    why: String,
    /// The driver started the camera, and no pictures came.  Starting it again
    /// doesn't mean yet that it works.
    ran: bool,
    /// How many streams in a row brought nothing.
    lifeless: u32,
}

/// How long to wait after so many streams in a row that brought nothing.
fn pause(lifeless: u32) -> Duration {
    (RETRY * 2u32.pow(lifeless.saturating_sub(1).min(8))).min(LONGEST_RETRY)
}

impl Watcher {
    fn run(self, mut timing: Timing, mut study: Option<Study>) {
        crate::system::come_first();
        let mut stream: Option<Stream> = None;
        let mut failed: Option<Failure> = None;
        // What OpenVRX told the driver about the exposure: nothing at first.
        let mut exposure = None;
        while !self.stop.load(Ordering::Acquire) {
            if !self.feed.wanted() {
                let failure = failed.take().is_some();
                let running = stream.take();
                if failure || running.is_some() {
                    if let Some(stream) = running {
                        // SAFETY: the component is alive until `stop` returns.
                        unsafe { stream.close(self.component) };
                        timing.report(&self.feed);
                        tracing::info!(serial = self.serial, "the camera stopped");
                    }
                    self.feed.set_state(CameraState::Idle);
                }
                std::thread::sleep(IDLE);
                continue;
            }
            if failed.as_ref().is_some_and(|failure| failure.at.elapsed() < pause(failure.lifeless)) {
                std::thread::sleep(IDLE);
                continue;
            }
            match stream.take() {
                Some(mut open) => {
                    // SAFETY: as above.
                    unsafe { open.next(self.component, &self.feed, &mut exposure, &mut timing, study.as_mut()) };
                    match open.lifeless() {
                        Some(why) => {
                            tracing::info!(serial = self.serial, "the camera brings nothing, so it is started again");
                            let lifeless = if open.heard > open.started { 1 } else { open.lifeless_before + 1 };
                            // SAFETY: as above.
                            unsafe { open.close(self.component) };
                            failed = Some(Failure { at: Instant::now(), why, ran: true, lifeless });
                        }
                        None => stream = Some(open),
                    }
                }
                None => {
                    if failed.is_none() {
                        self.feed.set_state(CameraState::Starting);
                    }
                    // SAFETY: as above.
                    match unsafe { Stream::open(self.component, &self.feed, &self.info, &mut exposure) } {
                        Ok(mut open) => {
                            timing.restart();
                            tracing::info!(serial = self.serial, format = format::name(open.format), "the camera started");
                            match failed.take() {
                                // What the user was told stays until pictures come.
                                Some(failure) if failure.ran => {
                                    (open.told, open.lifeless_before) = (Some(failure.why), failure.lifeless);
                                }
                                Some(_) => self.feed.set_state(CameraState::Starting),
                                None => {}
                            }
                            stream = Some(open);
                        }
                        Err(why) => {
                            if failed.as_ref().is_none_or(|failure| failure.why != why) {
                                tracing::warn!(serial = self.serial, "the camera can't be used: {why}");
                                self.feed.set_state(CameraState::Failed(why.clone()));
                            }
                            failed = Some(Failure { at: Instant::now(), why, ran: false, lifeless: 0 });
                        }
                    }
                }
            }
        }
        if let Some(stream) = stream {
            // SAFETY: as above.
            unsafe { stream.close(self.component) };
            timing.report(&self.feed);
        }
        self.feed.set_info(None);
    }
}

/// Told by the driver that a picture is ready: `ICameraVideoSinkCallback`.
#[repr(C)]
struct Sink {
    vtable: *const SinkVtable,
    ready: Arc<Bell>,
}

#[repr(C)]
struct SinkVtable {
    on_camera_video_sink_callback: unsafe extern "system" fn(*mut Sink),
}

static SINK: SinkVtable = SinkVtable { on_camera_video_sink_callback: picture_ready };

unsafe extern "system" fn picture_ready(sink: *mut Sink) {
    // SAFETY: the driver calls with the object it was given, which lives
    // until it is taken back.
    unsafe { &*sink }.ready.ring();
}

/// When a picture came.
struct Arrival {
    /// On the shared clock.
    at_ns: u64,
    /// When it was taken, if the driver says so, in ticks of
    /// [`crate::system::clock_ticks`]; 0 or nothing if it doesn't.
    ticks: Option<i64>,
}

/// What is known about the time of a picture.
struct When {
    received_ns: u64,
    taken: Taken,
    heads: Option<[Pose; 2]>,
    /// How far away things usually are.
    distance: Option<f32>,
}

/// Find out when a picture was taken.  Before it is turned into colours: on
/// a busy PC that takes a while, and the head's poses are only kept so long.
fn when(arrival: &Arrival, feed: &CameraFeed, timing: &mut Timing) -> When {
    let taken = timing.taken(arrival.at_ns, arrival.ticks);
    When { received_ns: arrival.at_ns, taken, heads: timing.heads(taken, feed), distance: timing.distance(arrival.at_ns) }
}

/// A running stream.
struct Stream {
    format: i32,
    /// The size of a whole picture, as the driver says, for pictures from a
    /// queue that says nothing about itself.
    size: [u32; 2],
    /// Which numbers of video are black and white, as seen so far.
    range: Range,
    /// What the lenses do.
    info: CameraInfo,
    /// Rings when a picture may be there.
    ready: Arc<Bell>,
    /// The format the pictures really come in, once one came.
    arrives: Option<i32>,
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
    /// When the last picture that could be shown came; the start until then.
    newest: Instant,
    /// The same for anything that came, also what couldn't be shown.
    heard: Instant,
    /// Where the pictures came from, once that was said.
    source: Option<&'static str>,
    /// What was said last about pictures that couldn't be shown.
    complaint: Option<String>,
    /// Why there is no picture, as the user was told last.
    told: Option<String>,
    /// How many streams in a row brought nothing before this one.
    lifeless_before: u32,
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
            // `lighthouse` answers this while its settings keep the camera off.
            if native == 0 {
                return Err("the headset's driver keeps the camera off".into());
            }
            return Err(format!("the camera sends {} pictures, which OpenVRX can't show yet", format::name(native)));
        };
        let (mut width, mut height) = (0u32, 0u32);
        if call!(camera, get_camera_frame_dimensions, format, &mut width, &mut height) == 0 {
            (width, height) = (0, 0);
        }
        let mut info = info.clone();
        info.lens = optics::lenses(camera, [width, height], info.layout);
        feed.set_info(Some(info.clone()));

        let (mut count, mut size) = (0i32, 0u32);
        let mut buffers = Vec::new();
        if call!(camera, get_camera_frame_buffering_requirements, &mut count, &mut size) != 0 && size > 0 {
            let count = count.clamp(1, 8);
            buffers = (0..count).map(|_| vec![0u64; (size as usize).div_ceil(8)]).collect();
            let mut addresses: Vec<*mut c_void> = buffers.iter_mut().map(|buffer| buffer.as_mut_ptr().cast()).collect();
            if call!(camera, set_camera_frame_buffering, count, addresses.as_mut_ptr(), size) == 0 {
                // Its pictures may come through a queue, which has memory of
                // its own.
                tracing::warn!(count, size, "the camera didn't take the memory for its pictures");
                buffers.clear();
            }
        }
        let mut mode = 0i32;
        let mode = (call!(camera, get_camera_compatibility_mode, &mut mode) != 0).then_some(mode);
        tracing::info!(format = format::name(format), native = format::name(native), width, height, count, size, ?mode, "the camera is set up");
        let ready = Arc::new(Bell::default());
        let mut sink = Box::new(Sink { vtable: &SINK, ready: Arc::clone(&ready) });
        let told = call!(camera, set_camera_video_sink_callback, (&mut *sink as *mut Sink).cast()) != 0;
        let request = feed.request();
        apply(camera, request, exposure);
        // Before the start: drivers ask then whether anybody reads.
        let queue = QueueReader::new(CAMERA_QUEUES, Arc::clone(&ready));
        if call!(camera, start_video_stream) == 0 {
            if told {
                call!(camera, set_camera_video_sink_callback, std::ptr::null_mut());
            }
            tracing::warn!(queues = queue.there(), "the driver says the camera didn't start");
            return Err("the headset's driver couldn't start the camera. Another program may be using it, or the headset's USB \
                        connection has no room for it; another USB port can help"
                .into());
        }
        let now = Instant::now();
        Ok(Self {
            format,
            size: [width, height],
            range: Range::default(),
            info,
            ready,
            arrives: None,
            _buffers: buffers,
            sink: told.then_some(sink),
            queue,
            request,
            counted: 0,
            since: now,
            started: now,
            newest: now,
            heard: now,
            source: None,
            complaint: None,
            told: None,
            lifeless_before: 0,
        })
    }

    /// Wait a moment for a picture and pass it on.
    ///
    /// # Safety
    /// The component must be alive.
    unsafe fn next(
        &mut self,
        camera: Pointer<CameraVtable>,
        feed: &CameraFeed,
        exposure: &mut Option<bool>,
        timing: &mut Timing,
        study: Option<&mut Study>,
    ) {
        let request = feed.request();
        if request != self.request {
            apply(camera, request, exposure);
            self.request = request;
        }
        self.ready.wait(if self.sink.is_some() { WAIT } else { LOOK });
        while let Some(learnt) = study.as_ref().and_then(|study| study.next()) {
            timing.learnt(&learnt);
        }
        let frame = call!(camera, get_video_stream_frame).cast::<StreamFrame>();
        let received_ns = shared_now_ns();
        let given = if frame.is_null() {
            None
        } else {
            // SAFETY: the driver hands a picture that stays until it is given
            // back.
            let picture = unsafe { self.delivered(&*frame, received_ns, feed, timing) };
            call!(camera, release_video_stream_frame, frame.cast());
            Some(picture)
        };
        let picture = match given {
            Some(Ok(picture)) => Some(("the driver's frames", Ok(picture))),
            // A frame without pixels: they may be in the queue.
            other => match self.queue.newest() {
                Some(block) => Some(("the driver's camera queue", self.queued(&block, feed, timing))),
                None => other.map(|picture| ("the driver's frames", picture)),
            },
        };
        if picture.is_some() {
            self.heard = Instant::now();
        }
        match picture {
            Some((source, Ok((frame, taken)))) => {
                if self.source.replace(source).is_none() {
                    let after_ms = self.started.elapsed().as_millis() as u64;
                    tracing::info!(source, size = ?frame.size, range = ?self.range, after_ms, "the camera's pictures arrive");
                }
                let frame = feed.publish(frame);
                if let Some(study) = study {
                    study.give(timing.lesson(taken, &frame, &self.info, feed));
                }
                self.newest = Instant::now();
                (self.told, self.complaint) = (None, None);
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
        timing.tell(feed);
        if self.newest.elapsed() >= if self.source.is_some() { SILENT } else { FIRST } {
            let why = match &self.complaint {
                Some(why) => format!("the camera's picture can't be shown: {why}"),
                None if self.source.is_some() => "the camera's pictures stopped coming".to_owned(),
                None => "the camera runs, but its driver sends no pictures. Another program may be using it; if not, plugging the \
                         headset in again can help"
                    .to_owned(),
            };
            // The reason can change: pictures that come late may be unusable.
            if self.told.as_ref() != Some(&why) {
                let (mut paused, mut elapsed) = (0u8, 0f32);
                let active = call!(camera, is_video_stream_active, &mut paused, &mut elapsed) != 0;
                let (told, queues) = (self.sink.is_some(), self.queue.there());
                tracing::warn!(format = format::name(self.format), size = ?self.size, active, paused, elapsed, told, queues, "{why}");
                feed.set_state(CameraState::Failed(why.clone()));
                self.told = Some(why);
            }
        }
    }

    /// Nothing at all has come for so long that only a new start can help, such
    /// as when another program had the camera: why, as the user was told.
    /// Pictures that can't be shown are no reason, they would be the same again.
    fn lifeless(&self) -> Option<String> {
        self.told.clone().filter(|_| self.heard.elapsed() >= LIFELESS)
    }

    /// A picture from a block queue: only pixels.  What the driver filed about
    /// them counts, else what the camera says.
    fn queued(&mut self, block: &QueueBlock, feed: &CameraFeed, timing: &mut Timing) -> Result<(CameraFrame, Taken), String> {
        let Described { size, format, bytes, ticks, sequence, rate } = block.described;
        let data = &block.data[..bytes.unwrap_or(usize::MAX).min(block.data.len())];
        let (format, size) = (format.unwrap_or(self.format), size.unwrap_or(self.size));
        if self.arrives.replace(format) != Some(format) {
            let (path, described, bytes, start) = (&block.path, &block.described, block.data.len(), start_of(data));
            tracing::info!(path, ?described, bytes, start, "a picture is in the queue");
        }
        if size.contains(&0) {
            return Err(format!("the driver doesn't say how big the pictures in `{}` are", block.path));
        }
        timing.numbered(Numbered { by_driver: sequence, by_queue: Some(block.number), rate });
        let when = when(&Arrival { at_ns: block.finished_ns, ticks }, feed, timing);
        self.colored(format, size, data, block.number as u32, when)
    }

    /// A picture the driver handed over.
    fn delivered(
        &mut self,
        frame: &StreamFrame,
        at_ns: u64,
        feed: &CameraFeed,
        timing: &mut Timing,
    ) -> Result<(CameraFrame, Taken), String> {
        let size = [frame.width, frame.height];
        if frame.image_data == 0 || frame.image_data_size == 0 {
            return Err("it has no pixels".into());
        }
        // SAFETY: the driver says that this many bytes are there.
        let data = unsafe { std::slice::from_raw_parts(frame.image_data as usize as *const u8, frame.image_data_size as usize) };
        if self.arrives != Some(frame.format) {
            tracing::info!(format = frame.format, ?size, bytes = data.len(), start = start_of(data), "the driver hands over a picture");
        }
        let rate = Some(frame.frame_delivery_rate as f32).filter(|rate| *rate > 0.0);
        timing.numbered(Numbered { by_driver: Some(i64::from(frame.sequence)), by_queue: None, rate });
        let ticks = i64::try_from(frame.capture_ticks_server_absolute).ok();
        let when = when(&Arrival { at_ns, ticks }, feed, timing);
        self.colored(frame.format, size, data, frame.sequence, when)
    }

    /// Turn a picture into colours.
    fn colored(&mut self, format: i32, size: [u32; 2], data: &[u8], sequence: u32, when: When) -> Result<(CameraFrame, Taken), String> {
        self.arrives = Some(format);
        self.range = self.range.seen(format, size, data);
        let (size, rgba) = to_rgba(format, size, data, self.range)?;
        let When { received_ns, taken, heads, distance } = when;
        Ok((CameraFrame { size, rgba, sequence, received_ns, taken_ns: taken.ns, heads, distance }, taken))
    }

    /// Count a picture and say how many come a second.
    fn count(&mut self, feed: &CameraFeed, picture: bool) {
        self.counted += u32::from(picture);
        let elapsed = self.since.elapsed();
        let first = picture && self.counted == 1 && !matches!(feed.state(), CameraState::Streaming { .. });
        // Without pictures the state says why there are none.
        if self.counted == 0 {
            return;
        }
        if first || elapsed >= Duration::from_secs(1) {
            let rate = if first { 0.0 } else { self.counted as f32 / elapsed.as_secs_f32() };
            feed.set_state(CameraState::Streaming { format: format::name(self.arrives.unwrap_or(self.format)), rate });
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

/// The first bytes of a picture for the log.
fn start_of(data: &[u8]) -> String {
    data.iter().take(24).map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drivers_exposure_is_left_alone_until_the_user_wants_another() {
        assert!(!exposure_call(None, true));
        assert!(exposure_call(None, false));
        assert!(!exposure_call(Some(false), false));
        assert!(exposure_call(Some(false), true), "automatic again");
        assert!(!exposure_call(Some(true), true));
    }

    #[test]
    fn a_camera_that_stays_silent_is_started_less_and_less_often() {
        assert_eq!([0, 1, 2, 3, 4, 5, 1000].map(|n| pause(n).as_secs()), [3, 3, 6, 12, 24, 30, 30]);
    }
}
