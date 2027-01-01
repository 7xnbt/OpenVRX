//! Shared memory between the runtime and applications: everything that
//! happens once per frame or more often.
//!
//! Two blocks exist.  The [`RuntimeBlock`] is written by the daemon and read
//! by every application: poses, input values, the display's clock, where the
//! room is, and a ring of events.  Each session also has a [`SessionBlock`],
//! in which the compositor hands out frames and the application submits
//! layers.
//!
//! ## Who may touch an image
//!
//! Submissions are numbered 1, 2, 3, ...  The compositor announces in
//! [`SessionBlock::latched`] which one it is showing; it only ever moves
//! forward.  An application may therefore draw into an image exactly when no
//! submission numbered `latched` or higher uses it.  The GPU side is covered
//! by a fence: the compositor passes over submissions whose fence value has
//! not been reached, and keeps showing the previous one.  Each session has a
//! fence of its own: when a program dies, its fence jumps to `u64::MAX`, which
//! must not be taken for "everything is drawn".
//!
//! Values larger than a machine word are kept in [`Seq`] cells, which readers
//! copy without ever blocking the writer.  The daemon must treat everything
//! an application wrote as untrusted.

use std::cell::UnsafeCell;
use std::mem::{size_of, MaybeUninit};
use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};

use openvrx_core::components::{BoneTransform, BONE_COUNT};
use openvrx_core::pose::{Pose, TrackingResult};

/// First word of a block that is completely set up ("OVRX").
pub const MAGIC: u32 = u32::from_le_bytes(*b"OVRX");
/// Changes whenever anything in this file changes shape.
pub const LAYOUT_VERSION: u32 = 4;
/// Devices in the runtime block, OpenVR's `k_unMaxTrackedDeviceCount`.
pub const MAX_DEVICES: usize = 64;
/// Components per device whose values are shared.
pub const MAX_COMPONENTS: usize = 64;
/// Pose components per device whose offsets are shared.
pub const MAX_OFFSETS: usize = 8;
/// Events kept for applications that haven't polled them yet.
pub const EVENT_SLOTS: usize = 256;
/// Submissions kept.
pub const SUBMISSION_SLOTS: usize = 4;
/// Layers per frame.
pub const MAX_LAYERS: usize = 16;

/// Types that can be copied between processes word by word.
///
/// # Safety
/// The type must be `repr(C)` without padding, hold no pointers, be valid
/// for every bit pattern, and have a size that is a multiple of 4 bytes.
pub unsafe trait Plain: Copy + Default + 'static {}

/// A value one side replaces and the other reads, without locks.
///
/// There are two copies.  A writer fills the one that isn't current and then
/// makes it the current one, so there is always a complete value to read,
/// even when the writer's process died in the middle of a write.
#[repr(C, align(8))]
pub struct Seq<T: Plain> {
    /// Number of finished writes; the lowest bit tells which copy is current.
    sequence: AtomicU32,
    /// 1 while somebody writes.
    writing: AtomicU32,
    values: [UnsafeCell<T>; 2],
}

// SAFETY: the values are only accessed through atomic word copies.
unsafe impl<T: Plain> Sync for Seq<T> {}
// SAFETY: `T` is plain data.
unsafe impl<T: Plain> Send for Seq<T> {}

impl<T: Plain> Seq<T> {
    const WORDS: usize = {
        assert!(size_of::<T>() % 4 == 0 && std::mem::align_of::<T>() >= 4 && std::mem::align_of::<T>() <= 8);
        size_of::<T>() / 4
    };

    fn words(&self, sequence: u32) -> *const AtomicU32 {
        self.values[sequence as usize & 1].get() as *const AtomicU32
    }

    /// Replace the value.  Several threads of one process may do that; they
    /// take turns.
    pub fn store(&self, value: T) {
        while self.writing.compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            std::hint::spin_loop();
        }
        self.write(value);
        self.writing.store(0, Ordering::Release);
    }

    /// Replace the value in a block that an untrusted program can write to as
    /// well.  Never waits, while [`Seq::store`] would for as long as that
    /// program claims to be writing.  Only for a caller that is the only one
    /// who ever replaces the value.
    pub fn store_alone(&self, value: T) {
        self.write(value);
    }

    fn write(&self, value: T) {
        let next = self.sequence.load(Ordering::Relaxed).wrapping_add(1);
        // Whoever still reads the copy that is overwritten now must find
        // that the sequence has moved on since.
        fence(Ordering::Release);
        let (source, target) = (&value as *const T as *const u32, self.words(next));
        for i in 0..Self::WORDS {
            // SAFETY: `Plain` guarantees initialized words, and the range is
            // that of one `T` on either side.
            unsafe { (*target.add(i)).store(source.add(i).read(), Ordering::Relaxed) };
        }
        self.sequence.store(next, Ordering::Release);
    }

    /// The value, or `None` when it was replaced while it was being copied.
    pub fn try_load(&self) -> Option<T> {
        let sequence = self.sequence.load(Ordering::Acquire);
        let source = self.words(sequence);
        let mut value = MaybeUninit::<T>::uninit();
        let target = value.as_mut_ptr() as *mut u32;
        for i in 0..Self::WORDS {
            // SAFETY: as in `store`; every word of `value` gets written.
            unsafe { target.add(i).write((*source.add(i)).load(Ordering::Relaxed)) };
        }
        fence(Ordering::Acquire);
        // SAFETY: fully written, and `Plain` allows any bits.
        (self.sequence.load(Ordering::Relaxed) == sequence).then(|| unsafe { value.assume_init() })
    }

    /// The value.  Never waits for a writer, but copies again when one was
    /// faster.  To read what an untrusted program writes, use
    /// [`Seq::try_load`], which can't be kept busy.
    pub fn load(&self) -> T {
        let mut attempts = 0u32;
        loop {
            if let Some(value) = self.try_load() {
                return value;
            }
            attempts += 1;
            if attempts % 64 == 0 {
                std::thread::yield_now();
            } else {
                std::hint::spin_loop();
            }
        }
    }
}

/// Position and orientation (x, y, z, w).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Position in metres.
    pub position: [f32; 3],
    /// Orientation as x, y, z, w.
    pub orientation: [f32; 4],
}

impl Default for Placement {
    fn default() -> Self {
        Self { position: [0.0; 3], orientation: [0.0, 0.0, 0.0, 1.0] }
    }
}

impl Placement {
    /// From a position and rotation.
    pub fn new(position: glam::Vec3, orientation: glam::Quat) -> Self {
        Self { position: position.to_array(), orientation: orientation.to_array() }
    }

    /// The position.
    pub fn translation(&self) -> glam::Vec3 {
        glam::Vec3::from_array(self.position)
    }

    /// The rotation, normalized; identity when it isn't a rotation at all.
    pub fn rotation(&self) -> glam::Quat {
        let q = glam::Quat::from_array(self.orientation);
        if q.is_finite() && q.length_squared() > 1e-6 {
            q.normalize()
        } else {
            glam::Quat::IDENTITY
        }
    }

    /// As a 4x4 matrix.
    pub fn matrix(&self) -> glam::Mat4 {
        glam::Mat4::from_rotation_translation(self.rotation(), self.translation())
    }

    /// From the upper three rows of a matrix, which is how OpenVR writes
    /// poses.  Scale and shear are dropped.
    pub fn from_rows(rows: &[[f32; 4]; 3]) -> Self {
        let column = |i: usize| glam::Vec3::new(rows[0][i], rows[1][i], rows[2][i]);
        let x = column(0).try_normalize().unwrap_or(glam::Vec3::X);
        let y = column(1).try_normalize().unwrap_or(glam::Vec3::Y);
        let z = column(2).try_normalize().unwrap_or(glam::Vec3::Z);
        let rotation = glam::Quat::from_mat3(&glam::Mat3::from_cols(x, y, z));
        Self::new(column(3), if rotation.is_finite() { rotation.normalize() } else { glam::Quat::IDENTITY })
    }

    /// The upper three rows of the matrix, as OpenVR writes poses.
    pub fn rows(&self) -> [[f32; 4]; 3] {
        let m = self.matrix().transpose().to_cols_array_2d();
        [m[0], m[1], m[2]]
    }

    /// The pose that results from applying `inner` first, then `self`.
    pub fn then(&self, inner: &Placement) -> Self {
        let rotation = self.rotation();
        Self::new(self.translation() + rotation * inner.translation(), (rotation * inner.rotation()).normalize())
    }

    /// The pose that undoes this one.
    pub fn inverse(&self) -> Self {
        let rotation = self.rotation().inverse();
        Self::new(rotation * -self.translation(), rotation)
    }

    /// True when every number is usable.
    pub fn is_finite(&self) -> bool {
        self.position.iter().chain(&self.orientation).all(|v| v.is_finite())
    }
}

/// [`DevicePose::flags`]: the device is connected.
pub const DEVICE_CONNECTED: u32 = 1;
/// [`DevicePose::flags`]: the user lets applications use it.
pub const DEVICE_ACTIVE: u32 = 2;
/// [`DevicePose::flags`]: the pose can be used.
pub const DEVICE_POSE_VALID: u32 = 4;
/// [`DevicePose::flags`]: the pose can be used, but its place is only
/// guessed, as for a device that is out of range or whose rotation alone is
/// known.
pub const DEVICE_POSE_GUESSED: u32 = 8;

/// A device's latest pose, in the driver's ("raw") tracking space.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DevicePose {
    /// When it was valid, on the shared clock.
    pub timestamp_ns: u64,
    /// The pose.
    pub placement: Placement,
    /// Metres per second.
    pub linear_velocity: [f32; 3],
    /// Radians per second about the tracking space's axes.
    pub angular_velocity: [f32; 3],
    /// `DEVICE_*` flags.
    pub flags: u32,
    /// OpenVR's `ETrackingResult`.
    pub result: u32,
    /// Always 0.
    pub reserved: u32,
}

/// OpenVR's `ETrackingResult` for a tracking state.
pub fn openvr_tracking_result(result: TrackingResult) -> u32 {
    match result {
        TrackingResult::Uninitialized | TrackingResult::Error => 1,
        TrackingResult::Calibrating => 100,
        TrackingResult::Valid | TrackingResult::Limited => 200,
        TrackingResult::Lost | TrackingResult::OutOfRange => 201,
    }
}

impl DevicePose {
    /// From a pose of the registry; `timestamp_ns` is its time on the shared
    /// clock.
    pub fn new(pose: &Pose, timestamp_ns: u64, connected: bool, active: bool) -> Self {
        let valid = connected && pose.result.is_valid();
        Self {
            timestamp_ns,
            placement: Placement::new(pose.position, pose.orientation),
            linear_velocity: pose.linear_velocity.to_array(),
            angular_velocity: pose.angular_velocity.to_array(),
            flags: if connected { DEVICE_CONNECTED } else { 0 }
                | if active { DEVICE_ACTIVE } else { 0 }
                | if valid { DEVICE_POSE_VALID } else { 0 }
                | if valid && pose.result == TrackingResult::Limited { DEVICE_POSE_GUESSED } else { 0 },
            result: openvr_tracking_result(pose.result),
            reserved: 0,
        }
    }

    /// True when all of `flags` are set.
    pub fn has(&self, flags: u32) -> bool {
        self.flags & flags == flags
    }

    /// Where the device was measured, unless it isn't tracked or that is only
    /// guessed.
    pub fn measured(&self) -> Option<Placement> {
        let measured = self.has(DEVICE_CONNECTED | DEVICE_POSE_VALID) && !self.has(DEVICE_POSE_GUESSED);
        Some(self.placement).filter(|placement| measured && placement.is_finite())
    }

    /// Where the device will be at `time_ns` if it keeps moving as it does.
    ///
    /// Extrapolation is limited to 100 ms: beyond that the prediction is
    /// worse than a device standing still.
    pub fn predict(&self, time_ns: u64) -> Placement {
        let dt = (time_ns as i64 - self.timestamp_ns as i64) as f64 / 1e9;
        let dt = dt.clamp(-0.1, 0.1) as f32;
        let linear = glam::Vec3::from_array(self.linear_velocity);
        let angular = glam::Vec3::from_array(self.angular_velocity);
        if !linear.is_finite() || !angular.is_finite() {
            return self.placement;
        }
        Placement::new(
            self.placement.translation() + linear * dt,
            (glam::Quat::from_scaled_axis(angular * dt) * self.placement.rotation()).normalize(),
        )
    }
}

/// Value of one component.
#[repr(C)]
pub struct ComponentValue {
    /// Bits of the `f32` value.
    pub value: AtomicU32,
    /// Not 0 once the driver supplied a value.
    pub active: AtomicU32,
    /// When it last changed, on the shared clock.
    pub changed_ns: AtomicU64,
}

/// The bones of a hand.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandBones(pub [BoneTransform; BONE_COUNT]);

impl Default for HandBones {
    fn default() -> Self {
        Self([BoneTransform::default(); BONE_COUNT])
    }
}

/// One device.
#[repr(C)]
pub struct DeviceBlock {
    /// OpenVR's `ETrackedDeviceClass`; 0 for an unused index.
    pub class: AtomicU32,
    /// Goes up when a property, the list of components or (for the headset)
    /// the display changes, and when the index gets another device.
    pub generation: AtomicU32,
    /// Number of components with values below.
    pub component_count: AtomicU32,
    /// Bits of the `f32` battery level 0..1; negative when unknown.
    pub battery: AtomicU32,
    /// When the user last moved it, wore it or pressed something on it.
    pub used_ns: AtomicU64,
    /// The components the scene application doesn't get, a bit for each
    /// ([`component_bit`]): the dashboard uses them for a screen that stays
    /// in the room.  To the scene application they are at rest, which its
    /// API library sees to; everybody else reads them as they are.
    pub taken: AtomicU64,
    /// Latest pose.
    pub pose: Seq<DevicePose>,
    /// Component values, in the order of the device's component list.
    pub components: [ComponentValue; MAX_COMPONENTS],
    /// Hand without and with controller.
    pub hands: [Seq<HandBones>; 2],
    /// Where its pose components are relative to the device.  They are
    /// counted in the order of the component list: the first component that
    /// is a pose has number 0 here.
    pub offsets: [Seq<BoneTransform>; MAX_OFFSETS],
}

/// A device counts as being used until it was left alone this long.
pub const IN_USE_NS: u64 = 500_000_000;
/// A device is idle once it was left alone this long.
pub const IDLE_NS: u64 = 10_000_000_000;
/// A device is in standby once it was left alone this long.
pub const STANDBY_NS: u64 = 15_000_000_000;

/// A component's bit in [`DeviceBlock::taken`]; none for one that isn't shared.
pub const fn component_bit(component: usize) -> u64 {
    if component < MAX_COMPONENTS {
        1 << component
    } else {
        0
    }
}

impl DeviceBlock {
    /// OpenVR's `EDeviceActivityLevel`.
    pub fn activity_level(&self, now_ns: u64) -> i32 {
        let used = self.used_ns.load(Ordering::Acquire);
        if self.class.load(Ordering::Acquire) == 0 || used == 0 {
            return -1;
        }
        match now_ns.saturating_sub(used) {
            0..=IN_USE_NS => 1,
            ..=IDLE_NS => 2,
            ..=STANDBY_NS => 0,
            _ => 3,
        }
    }
}

/// The display's clock.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayClock {
    /// Time between two refreshes; 0 while there is no display.
    pub refresh_ns: u64,
    /// A recent vsync, on the shared clock.
    pub vsync_ns: u64,
    /// Number of that vsync.
    pub vsync_index: u64,
    /// Time from vsync until the panel lights up.
    pub vsync_to_photons_ns: u64,
}

impl DisplayClock {
    /// Seconds since the last vsync before `now_ns`, and that vsync's number.
    pub fn since_vsync(&self, now_ns: u64) -> Option<(f32, u64)> {
        if self.refresh_ns == 0 || now_ns < self.vsync_ns {
            return None;
        }
        let elapsed = now_ns - self.vsync_ns;
        let passed = elapsed / self.refresh_ns;
        Some(((elapsed - passed * self.refresh_ns) as f32 / 1e9, self.vsync_index + passed))
    }
}

/// Where the room's origins are in the tracking space.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RoomOrigins {
    /// The standing origin: floor level, centre of the play area.
    pub standing: Placement,
    /// The seated origin.
    pub seated: Placement,
    /// Width and depth of the play area in metres; 0 when there is none.
    pub play_area: [f32; 2],
    /// Goes up when the room changes.
    pub generation: u32,
    /// Always 0.
    pub reserved: u32,
}

/// Something that happened.  `kind` is one of [`crate::events`] or another of
/// OpenVR's numbers (`EVREventType`), and `data` the beginning of its
/// `VREvent_Data_t`.  Handles aren't in there: whoever passes the event on to
/// a program fills in its own for `device` and `overlay`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppEvent {
    /// Running number, from 1.
    pub number: u64,
    /// When, on the shared clock.
    pub at_ns: u64,
    /// `EVREventType`.
    pub kind: u32,
    /// Device index, or `u32::MAX`.
    pub device: u32,
    /// Only for this session; 0 for all.
    pub session: u32,
    /// Overlay it is about, 0 for none.  If it is for one session, it goes
    /// to whoever polls the overlay's events; if it is for all, the overlay
    /// is only what happened to something.
    pub overlay: u32,
    /// Event-specific data.
    pub data: [u32; 8],
}

/// The last [`EVENT_SLOTS`] events.
#[repr(C)]
pub struct EventRing {
    /// Number of the newest event.
    pub newest: AtomicU64,
    /// Event `n` is in slot `n % EVENT_SLOTS`.
    pub slots: [Seq<AppEvent>; EVENT_SLOTS],
}

impl EventRing {
    /// Add an event.  Only the daemon does, from one thread at a time.
    pub fn push(&self, mut event: AppEvent) -> u64 {
        let number = self.newest.load(Ordering::Relaxed) + 1;
        event.number = number;
        self.slots[number as usize % EVENT_SLOTS].store(event);
        self.newest.store(number, Ordering::Release);
        number
    }

    /// The event after number `last`, or `None` if there is none.  Skips
    /// events that were overwritten before they were read.
    pub fn after(&self, last: u64) -> Option<AppEvent> {
        let newest = self.newest.load(Ordering::Acquire);
        let oldest = newest.saturating_sub(EVENT_SLOTS as u64 - 1).max(1);
        let mut number = (last + 1).max(oldest);
        while number <= newest {
            let event = self.slots[number as usize % EVENT_SLOTS].load();
            if event.number == number {
                return Some(event);
            }
            number += 1;
        }
        None
    }
}

/// [`RuntimeBlock::flags`]: the dashboard is open.
pub const RUNTIME_DASHBOARD_OPEN: u32 = 1;
/// [`RuntimeBlock::flags`]: the compositor is presenting.
pub const RUNTIME_PRESENTING: u32 = 2;
/// [`RuntimeBlock::flags`]: somebody is wearing the headset (always set for
/// headsets without a proximity sensor).
pub const RUNTIME_HEADSET_WORN: u32 = 4;
/// [`RuntimeBlock::flags`]: drivers are still being started, so a headset
/// that isn't there may yet appear.
pub const RUNTIME_STARTING: u32 = 8;

/// What the daemon publishes to every application.
#[repr(C)]
pub struct RuntimeBlock {
    /// [`MAGIC`] once the block is set up.
    pub magic: AtomicU32,
    /// [`LAYOUT_VERSION`].
    pub layout: AtomicU32,
    /// Size of this struct.
    pub size: AtomicU32,
    /// The daemon's process id.
    pub daemon_pid: AtomicU32,
    /// Last sign of life, on the shared clock.
    pub heartbeat_ns: AtomicU64,
    /// `RUNTIME_*` flags.
    pub flags: AtomicU32,
    /// Session that receives input; 0 for none.
    pub focused_session: AtomicU32,
    /// Goes up when the answer to `GetDisplay` is another one.  It is long,
    /// so programs keep it: reading it again because any property of the
    /// headset has changed made them miss frames.
    pub display_generation: AtomicU32,
    /// The display's clock.
    pub display: Seq<DisplayClock>,
    /// Room origins.
    pub room: Seq<RoomOrigins>,
    /// Devices by OpenVR index.
    pub devices: [DeviceBlock; MAX_DEVICES],
    /// Events.
    pub events: EventRing,
}

/// State of a session.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// Nothing to show frames on.
    #[default]
    Idle = 0,
    /// The application may start its frame loop.
    Ready = 1,
    /// Its frames are shown, but input goes elsewhere (dashboard, another
    /// application).
    Visible = 2,
    /// Its frames are shown and it gets input.
    Focused = 3,
    /// The application should end its frame loop.
    Stopping = 4,
}

impl SessionState {
    /// From the number in shared memory.
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            1 => SessionState::Ready,
            2 => SessionState::Visible,
            3 => SessionState::Focused,
            4 => SessionState::Stopping,
            _ => SessionState::Idle,
        }
    }
}

/// Permission to draw a frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameTicket {
    /// Running number, from 1.
    pub index: u64,
    /// When the frame is expected to light up, on the shared clock.
    pub display_time_ns: u64,
    /// Time until the frame after it; a multiple of the refresh interval
    /// when the application is throttled, and a part of it while it loads and
    /// nobody sees its frames.
    pub period_ns: u64,
    /// When the ticket was handed out.
    pub issued_ns: u64,
    /// 0 when nobody would see the result.
    pub should_render: u32,
    /// Always 0.
    pub reserved: u32,
}

/// [`crate::session::AppLimits`] in shared memory.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SharedLimits {
    /// Goes up when the limits change.
    pub generation: u32,
    /// Render resolution as a fraction.
    pub render_scale: f32,
    /// Size of the world; 1 is natural, 2 twice as large.
    pub world_scale: f32,
    /// Part of the view that is drawn.
    pub field_of_view: f32,
    /// Most frames per second, 0 for no limit.
    pub frame_rate_cap: f32,
    /// Bit 0: motion smoothing.  Bit 1: asynchronous reprojection.  Bit 2: motion
    /// smoothing makes every second picture.
    pub flags: u32,
    /// Strength of fixed foveated rendering, 0 (off) to 1.  The program's
    /// own process does it, see `openvrx_client::foveation`.
    pub fixed_foveated: f32,
}

/// What became of an application's frames.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Refreshes that showed a new frame.
    pub fresh: u64,
    /// Refreshes that showed an old frame again, turned to the new pose.
    pub reprojected: u64,
    /// Frames that were submitted but never shown.
    pub dropped: u64,
    /// The submission shown at [`FrameStats::shown_ns`].
    pub shown: u64,
    /// When it lit up, on the shared clock.
    pub shown_ns: u64,
}

/// [`Layer::kind`]: unused.
pub const LAYER_NONE: u32 = 0;
/// [`Layer::kind`]: the world, one view per eye.
pub const LAYER_PROJECTION: u32 = 1;
/// [`Layer::kind`]: a flat rectangle.
pub const LAYER_QUAD: u32 = 2;
/// [`Layer::kind`]: part of a cylinder seen from inside.
pub const LAYER_CYLINDER: u32 = 3;
/// [`Layer::kind`]: part of a sphere seen from inside.
pub const LAYER_EQUIRECT: u32 = 4;
/// [`Layer::kind`]: a cube map around the viewer.
pub const LAYER_CUBE: u32 = 5;

/// [`Layer::flags`]: blend with the layers below by alpha.
pub const LAYER_BLEND: u32 = 1;
/// [`Layer::flags`]: the colours are not yet multiplied by alpha.
pub const LAYER_UNPREMULTIPLIED: u32 = 2;
/// [`Layer::flags`]: placed relative to the head instead of the room.
pub const LAYER_HEAD_LOCKED: u32 = 4;
/// [`Layer::flags`]: the image is stored bottom row first.
pub const LAYER_FLIPPED: u32 = 8;
/// [`SharedLimits::flags`]: the compositor lets what moves in a program's
/// frames move on where it has no new one.
pub const LIMIT_MOTION_SMOOTHING: u32 = 1;
/// [`Layer::flags`]: the values are already gamma-encoded although the
/// texture's format would suggest linear ones.
pub const LAYER_GAMMA: u32 = 16;
/// [`Layer::flags`]: the views' depth images can be used.
pub const LAYER_DEPTH: u32 = 32;

/// An image of a swapchain.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageRef {
    /// Swapchain number; 0 for none.
    pub swapchain: u32,
    /// Image.
    pub image: u32,
    /// Array slice.
    pub slice: u32,
    /// Always 0.
    pub reserved: u32,
}

/// One eye of a layer.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayerView {
    /// Colour image.
    pub image: ImageRef,
    /// Depth image, with [`LAYER_DEPTH`].
    pub depth: ImageRef,
    /// Part of the images: u0, v0, u1, v1.
    pub bounds: [f32; 4],
    /// Tangents of the view it was drawn with: left, right, up, down.
    pub fov: [f32; 4],
    /// Eye pose it was drawn for, in the tracking space (or the head's with
    /// [`LAYER_HEAD_LOCKED`]).
    pub pose: Placement,
    /// Distance of depth value 0.
    pub depth_near: f32,
    /// Distance of depth value 1 (may be infinite).
    pub depth_far: f32,
    /// Always 0.
    pub reserved: u32,
}

/// One layer of a frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Layer {
    /// `LAYER_*` kind.
    pub kind: u32,
    /// `LAYER_*` flags.
    pub flags: u32,
    /// 0 for both eyes, 1 for the left, 2 for the right one.
    pub eye: u32,
    /// Always 0.
    pub reserved: u32,
    /// Views: both for a projection, else only the first.
    pub views: [LayerView; 2],
    /// Centre of a quad, cylinder or sphere, in the tracking space (or the
    /// head's with [`LAYER_HEAD_LOCKED`]).
    pub placement: Placement,
    /// Width and height of a quad in metres.
    pub size: [f32; 2],
    /// Cylinder: radius, central angle, aspect ratio.  Equirect: radius,
    /// horizontal angle, upper and lower vertical angle.
    pub shape: [f32; 4],
    /// Multiplied with the colour.
    pub color_scale: [f32; 4],
    /// Added to the colour.
    pub color_bias: [f32; 4],
    /// Always 0.
    pub reserved2: u32,
}

/// A finished frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSubmission {
    /// Running number, from 1.
    pub number: u64,
    /// The ticket it was drawn for.
    pub frame: u64,
    /// The display time it was drawn for, on the shared clock.
    pub display_time_ns: u64,
    /// Value the session's fence reaches when the GPU is done; 0 when it
    /// already is.
    pub fence_value: u64,
    /// Layers used, bottom first.
    pub layer_count: u32,
    /// Always 0.
    pub reserved: u32,
    /// The layers.
    pub layers: [Layer; MAX_LAYERS],
}

impl Default for FrameSubmission {
    fn default() -> Self {
        Self {
            number: 0,
            frame: 0,
            display_time_ns: 0,
            fence_value: 0,
            layer_count: 0,
            reserved: 0,
            layers: [Layer::default(); MAX_LAYERS],
        }
    }
}

impl FrameSubmission {
    /// Put a layer on top of the others.  Returns false when there is no
    /// room for it.
    pub fn push(&mut self, layer: Layer) -> bool {
        let Some(slot) = self.layers.get_mut(self.layer_count as usize) else {
            return false;
        };
        *slot = layer;
        self.layer_count += 1;
        true
    }

    /// The layers in use.
    pub fn layers(&self) -> &[Layer] {
        &self.layers[..(self.layer_count as usize).min(MAX_LAYERS)]
    }

    /// Every swapchain image the frame uses.
    pub fn images(&self) -> impl Iterator<Item = ImageRef> + '_ {
        self.layers()
            .iter()
            .flat_map(|l| l.views.iter().flat_map(|v| [v.image, v.depth]))
            .filter(|i| i.swapchain != 0)
    }
}

/// What a session and the compositor exchange.
#[repr(C)]
pub struct SessionBlock {
    /// [`MAGIC`] once the block is set up.
    pub magic: AtomicU32,
    /// [`LAYOUT_VERSION`].
    pub layout: AtomicU32,
    /// Size of this struct.
    pub size: AtomicU32,
    /// Session number.
    pub session: AtomicU32,
    /// [`SessionState`], set by the runtime.
    pub state: AtomicU32,
    /// Not 0 when the application should quit, set by the runtime.
    pub quit: AtomicU32,
    /// Newest ticket, set by the compositor.
    pub ticket: Seq<FrameTicket>,
    /// Number of the submission the compositor is showing.  It is raised
    /// only once the compositor's GPU has stopped reading the older ones.
    pub latched: AtomicU64,
    /// Limits in force, set by the runtime.
    pub limits: Seq<SharedLimits>,
    /// Every [`crate::session::AppRequest::SetOverlayImage`] up to this
    /// number has taken effect, and the GPU has stopped reading the images
    /// they replaced.  Set by the compositor.
    pub overlays_latched: AtomicU64,
    /// What became of the frames, set by the compositor.
    pub stats: Seq<FrameStats>,
    /// Not 0 while the application runs its frame loop, set by it.
    pub running: AtomicU32,
    /// Newest ticket the application has read, set by it: the lower half of
    /// [`FrameTicket::index`].  The compositor changes the ticket until then.
    pub taken: AtomicU32,
    /// Newest frame the application began, set by it.
    pub begun: AtomicU64,
    /// Number of the newest submission, set by the application.
    pub submitted: AtomicU64,
    /// Submission `n` is in slot `n % SUBMISSION_SLOTS`.
    pub submissions: [Seq<FrameSubmission>; SUBMISSION_SLOTS],
}

impl SessionBlock {
    /// Submit a frame.  Only the application does, from one thread at a
    /// time.  Returns the submission's number.
    pub fn submit(&self, mut submission: FrameSubmission) -> u64 {
        let number = self.submitted.load(Ordering::Relaxed) + 1;
        submission.number = number;
        self.submissions[number as usize % SUBMISSION_SLOTS].store(submission);
        self.submitted.store(number, Ordering::Release);
        number
    }

    /// The newest submission after `after` that `ready` accepts (its fence
    /// was reached).  The compositor then stores its number in
    /// [`SessionBlock::latched`].
    pub fn newest_ready(&self, after: u64, mut ready: impl FnMut(&FrameSubmission) -> bool) -> Option<FrameSubmission> {
        let newest = self.submitted.load(Ordering::Acquire);
        let oldest = newest.saturating_sub(SUBMISSION_SLOTS as u64 - 1).max(after + 1);
        (oldest..=newest).rev().find_map(|number| {
            let submission = self.submissions[number as usize % SUBMISSION_SLOTS].try_load()?;
            (submission.number == number && ready(&submission)).then_some(submission)
        })
    }
}

/// Largest mirror image.
pub const MIRROR_MAX_WIDTH: usize = 2560;
/// Largest mirror image.
pub const MIRROR_MAX_HEIGHT: usize = 1600;
const MIRROR_BYTES: usize = MIRROR_MAX_WIDTH * MIRROR_MAX_HEIGHT * 4;
const MIRROR_SLOTS: usize = 3;
/// How long a viewer's interest lasts.
const MIRROR_INTEREST_NS: u64 = 500_000_000;

/// [`MirrorRequest::view`]: both eyes side by side.
pub const MIRROR_BOTH: u32 = 0;
/// [`MirrorRequest::view`]: the left eye.
pub const MIRROR_LEFT: u32 = 1;
/// [`MirrorRequest::view`]: the right eye.
pub const MIRROR_RIGHT: u32 = 2;

/// [`MirrorRequest::flags`]: all an eye sees, in its own shape, instead of the
/// middle of it in the viewer's.
pub const MIRROR_WHOLE: u32 = 1;
/// [`MirrorRequest::flags`]: straight ahead is in the middle, with as much on
/// one side of it as on the other.
pub const MIRROR_SYMMETRIC: u32 = 1 << 1;
/// [`MirrorRequest::flags`]: the picture doesn't take part in every small
/// movement of the head.
pub const MIRROR_STEADY: u32 = 1 << 2;
/// [`MirrorRequest::flags`]: the horizon stays level.  Only with
/// [`MIRROR_STEADY`].
pub const MIRROR_UPRIGHT: u32 = 1 << 3;
/// [`MirrorRequest::flags`]: without the boundary, whatever the headset shows.
pub const MIRROR_WITHOUT_BOUNDARY: u32 = 1 << 4;
/// [`MirrorRequest::flags`]: without the dashboard.
pub const MIRROR_WITHOUT_DASHBOARD: u32 = 1 << 5;
/// [`MirrorRequest::flags`]: with [`MIRROR_BOTH`], one picture as a single eye
/// would see it that sees as far to each side as both do together.
pub const MIRROR_COMBINED: u32 = 1 << 6;

/// What the viewer of the mirror wants to see.  All zero but for the size, it
/// is the middle of what the headset shows, as it is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MirrorRequest {
    /// `MIRROR_*` view.
    pub view: u32,
    /// Width of the viewer in pixels.
    pub width: u32,
    /// Height of the viewer in pixels.
    pub height: u32,
    /// Images per second that are enough.
    pub fps: u32,
    /// `MIRROR_*` switches.
    pub flags: u32,
    /// How many times as large everything is; 0 counts as 1.
    pub zoom: f32,
    /// The part of the picture (0 to 1) that is cut off around it, so that
    /// there is something to steady it with.
    pub margin: f32,
    /// Angle in degrees by which the head can turn away before the picture
    /// follows quickly.
    pub dead_zone: f32,
    /// How fast the picture follows the head within that angle: the part of the
    /// way it makes up for, per second.
    pub speed_inside: f32,
    /// The same outside of it.
    pub speed_outside: f32,
    /// The picture is shown this much later, in milliseconds, and knows by then
    /// where the head goes.
    pub latency_ms: u32,
}

#[repr(C)]
struct MirrorSlot {
    width: AtomicU32,
    height: AtomicU32,
    number: AtomicU64,
    at_ns: AtomicU64,
    /// A viewer copies from here until this time at the latest.
    read_until_ns: AtomicU64,
    pixels: UnsafeCell<[u8; MIRROR_BYTES]>,
}

/// A picture of what the headset shows, for windows on the desktop.  The
/// compositor only makes one while somebody looks.
#[repr(C)]
pub struct MirrorBlock {
    magic: AtomicU32,
    layout: AtomicU32,
    size: AtomicU32,
    /// Slot of the newest image.
    newest: AtomicU32,
    watched_ns: AtomicU64,
    request: Seq<MirrorRequest>,
    slots: [MirrorSlot; MIRROR_SLOTS],
}

// SAFETY: pixels are only written to a slot that is neither the newest nor
// being read, see `publish`.
unsafe impl Sync for MirrorBlock {}

/// Size and number of a mirror image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorInfo {
    /// Running number, from 1.
    pub number: u64,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// When it was shown, on the shared clock.
    pub at_ns: u64,
}

impl MirrorBlock {
    /// Viewer: ask for images.  Has to be repeated at least twice a second.
    pub fn watch(&self, request: MirrorRequest, now_ns: u64) {
        if self.request.load() != request {
            self.request.store(request);
        }
        self.watched_ns.store(now_ns, Ordering::Release);
    }

    /// Compositor: what to show, if anybody looks.
    pub fn wanted(&self, now_ns: u64) -> Option<MirrorRequest> {
        let watched = self.watched_ns.load(Ordering::Acquire);
        (watched != 0 && now_ns.saturating_sub(watched) < MIRROR_INTEREST_NS).then(|| self.request.load())
    }

    /// Compositor: supply an image.  `fill` writes RGBA rows, top row first,
    /// without gaps.  Returns false when the size is impossible or every
    /// slot is being read.
    pub fn publish(&self, width: u32, height: u32, now_ns: u64, fill: impl FnOnce(&mut [u8])) -> bool {
        if width == 0 || height == 0 || width as usize > MIRROR_MAX_WIDTH || height as usize > MIRROR_MAX_HEIGHT {
            return false;
        }
        let newest = self.newest.load(Ordering::Acquire) as usize % MIRROR_SLOTS;
        let number = self.slots[newest].number.load(Ordering::Relaxed) + 1;
        let Some(index) = (1..MIRROR_SLOTS)
            .map(|step| (newest + step) % MIRROR_SLOTS)
            .find(|i| self.slots[*i].read_until_ns.load(Ordering::Acquire) <= now_ns)
        else {
            return false;
        };
        let slot = &self.slots[index];
        slot.width.store(width, Ordering::Relaxed);
        slot.height.store(height, Ordering::Relaxed);
        slot.at_ns.store(now_ns, Ordering::Relaxed);
        // SAFETY: the only writer is this compositor, and viewers stay away
        // from slots that aren't the newest.  The range is inside the array.
        fill(unsafe { std::slice::from_raw_parts_mut(slot.pixels.get().cast::<u8>(), width as usize * height as usize * 4) });
        slot.number.store(number, Ordering::Release);
        self.newest.store(index as u32, Ordering::Release);
        true
    }

    /// Compositor: wipe out every image, so that nobody can read them any
    /// more.  False when a viewer is still copying one; that one stays until
    /// the next call.  The numbers go on from where they are.
    pub fn clear(&self, now_ns: u64) -> bool {
        let mut done = true;
        for slot in &self.slots {
            // First nobody may begin to read it, then nobody may be reading.
            slot.width.store(0, Ordering::SeqCst);
            if slot.read_until_ns.load(Ordering::SeqCst) > now_ns {
                done = false;
                continue;
            }
            // SAFETY: the only writer is this compositor.  A viewer that comes
            // now sees the width of 0 and stays away from the pixels.
            unsafe { std::ptr::write_bytes(slot.pixels.get().cast::<u8>(), 0, MIRROR_BYTES) };
        }
        done
    }

    /// Viewer: the number of the newest image, 0 before the first one.  Cheap
    /// enough to ask many times a second.
    pub fn newest_number(&self) -> u64 {
        let index = self.newest.load(Ordering::Acquire) as usize % MIRROR_SLOTS;
        self.slots[index].number.load(Ordering::Acquire)
    }

    /// Viewer: copy the newest image unless it is number `seen`.
    pub fn read(&self, seen: u64, now_ns: u64, pixels: &mut Vec<u8>) -> Option<MirrorInfo> {
        self.look(seen, now_ns, |_, rgba| {
            pixels.clear();
            pixels.extend_from_slice(rgba);
        })
    }

    /// Viewer: look at the newest image unless it is number `seen`.  `take` gets
    /// its rows, top row first, and has to be done within a tenth of a second.
    pub fn look(&self, seen: u64, now_ns: u64, take: impl FnOnce(&MirrorInfo, &[u8])) -> Option<MirrorInfo> {
        for _ in 0..MIRROR_SLOTS {
            let index = self.newest.load(Ordering::Acquire) as usize % MIRROR_SLOTS;
            let slot = &self.slots[index];
            // A copy takes a few milliseconds; a viewer that died releases
            // the slot by itself.
            slot.read_until_ns.store(now_ns + 200_000_000, Ordering::SeqCst);
            if self.newest.load(Ordering::SeqCst) as usize % MIRROR_SLOTS != index {
                slot.read_until_ns.store(0, Ordering::Release);
                continue;
            }
            let info = MirrorInfo {
                number: slot.number.load(Ordering::Acquire),
                width: slot.width.load(Ordering::SeqCst).min(MIRROR_MAX_WIDTH as u32),
                height: slot.height.load(Ordering::Relaxed).min(MIRROR_MAX_HEIGHT as u32),
                at_ns: slot.at_ns.load(Ordering::Relaxed),
            };
            let new = info.number != 0 && info.number != seen && info.width != 0;
            if new {
                let bytes = info.width as usize * info.height as usize * 4;
                // SAFETY: `bytes` is within the slot (sizes were limited
                // above), and the compositor stays away from it until
                // `read_until_ns`.
                take(&info, unsafe { std::slice::from_raw_parts(slot.pixels.get().cast::<u8>(), bytes) });
            }
            slot.read_until_ns.store(0, Ordering::Release);
            return new.then_some(info);
        }
        None
    }
}

/// Name of the [`RuntimeBlock`].
pub fn runtime_block_name() -> String {
    // With the layout in the name, a game that was started by another
    // version and still holds its block doesn't stand in the way.
    format!("Local\\OpenVRX.Runtime.v{LAYOUT_VERSION}{}", crate::protocol::instance_suffix())
}

/// Name of the [`MirrorBlock`].
pub fn mirror_block_name() -> String {
    format!("Local\\OpenVRX.Mirror.v{LAYOUT_VERSION}{}", crate::protocol::instance_suffix())
}

/// Name of the [`MirrorBlock`] with the pictures of the headset's camera, as
/// the driver delivers them: those of all cameras in one, with the lens's
/// distortion ([`crate::protocol::CameraStatus::views`] says how to take it
/// out).  The camera only runs for it while somebody looks.
pub fn camera_block_name() -> String {
    format!("Local\\OpenVRX.Camera.v{LAYOUT_VERSION}{}", crate::protocol::instance_suffix())
}

macro_rules! plain {
    ($($type:ty = $size:expr),* $(,)?) => {
        $(
            // The sizes add up to the fields', so there is no padding.
            const _: () = assert!(size_of::<$type>() == $size, concat!("size of ", stringify!($type)));
            // SAFETY: `repr(C)`, numbers only, no padding (asserted above).
            unsafe impl Plain for $type {}
        )*
    };
}

plain! {
    Placement = 28,
    DevicePose = 8 + 28 + 12 + 12 + 12,
    BoneTransform = 28,
    HandBones = 28 * BONE_COUNT,
    DisplayClock = 32,
    RoomOrigins = 28 + 28 + 8 + 8,
    AppEvent = 16 + 16 + 32,
    FrameTicket = 40,
    SharedLimits = 28,
    FrameStats = 40,
    MirrorRequest = 44,
    ImageRef = 16,
    LayerView = 16 + 16 + 16 + 16 + 28 + 12,
    Layer = 16 + 2 * 104 + 28 + 8 + 16 + 16 + 16 + 4,
    FrameSubmission = 32 + 8 + 16 * 312,
}

/// Blocks that may live in shared memory: only atomics and [`Seq`]
/// cells, all zero to begin with.
///
/// # Safety
/// The type must be `repr(C)`, valid when all bytes are zero, and safe to
/// access from several processes at once.
pub unsafe trait Shareable {
    /// The magic, layout and size words at the start.
    fn header(&self) -> [&AtomicU32; 3];
}

// SAFETY: atomics and `Seq` cells only.
unsafe impl Shareable for RuntimeBlock {
    fn header(&self) -> [&AtomicU32; 3] {
        [&self.magic, &self.layout, &self.size]
    }
}

// SAFETY: atomics and `Seq` cells only.
unsafe impl Shareable for SessionBlock {
    fn header(&self) -> [&AtomicU32; 3] {
        [&self.magic, &self.layout, &self.size]
    }
}

// SAFETY: atomics, `Seq` cells and pixels guarded by their slot.
unsafe impl Shareable for MirrorBlock {
    fn header(&self) -> [&AtomicU32; 3] {
        [&self.magic, &self.layout, &self.size]
    }
}

/// Say in a block's header that it is set up.
fn announce([magic, layout, size]: [&AtomicU32; 3], bytes: usize) {
    layout.store(LAYOUT_VERSION, Ordering::Relaxed);
    size.store(bytes as u32, Ordering::Relaxed);
    magic.store(MAGIC, Ordering::Release);
}

/// What is under this name isn't what this program expects there.
fn other_layout(name: &str, layout: u32, size: u32, expected: usize) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!(
            "shared memory {name} has layout {layout} ({size} bytes), this program expects layout {LAYOUT_VERSION} ({expected} bytes); \
             both must come from the same OpenVRX version"
        ),
    )
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::{folder, remove_left_behind, NamedEvent, SharedBlock};
#[cfg(windows)]
pub use mapping::{NamedEvent, SharedBlock};

#[cfg(windows)]
mod mapping {
    use std::io;
    use std::marker::PhantomData;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_ALL_ACCESS, FILE_MAP_READ,
        MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateWaitableTimerExW, OpenEventW, SetEvent, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE, TIMER_ALL_ACCESS,
    };

    use super::{AtomicU32, Shareable, LAYOUT_VERSION, MAGIC};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// A block in named shared memory.
    pub struct SharedBlock<T: Shareable> {
        mapping: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        name: String,
        _type: PhantomData<T>,
    }

    // SAFETY: the view is plain memory that any thread may use; `T` is
    // accessed through atomics.
    unsafe impl<T: Shareable> Send for SharedBlock<T> {}
    // SAFETY: as above.
    unsafe impl<T: Shareable> Sync for SharedBlock<T> {}

    impl<T: Shareable> SharedBlock<T> {
        /// Create the block `name`, filled with zeros.  Call
        /// [`SharedBlock::publish`] once it is set up.
        pub fn create(name: &str) -> io::Result<Self> {
            let (mapping, was_there) = Self::create_mapping(name)?;
            // SAFETY: the mapping was just created or opened.
            unsafe {
                if was_there {
                    CloseHandle(mapping);
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("shared memory {name} already exists")));
                }
                Self::map(mapping, FILE_MAP_ALL_ACCESS, name)
            }
        }

        /// The mapping `name`, and whether somebody had it open before.
        fn create_mapping(name: &str) -> io::Result<(HANDLE, bool)> {
            let size = std::mem::size_of::<T>();
            // SAFETY: plain Win32 calls with valid arguments.
            unsafe {
                let mapping = CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    (size as u64 >> 32) as u32,
                    size as u32,
                    wide(name).as_ptr(),
                );
                if mapping.is_null() {
                    return Err(io::Error::last_os_error());
                }
                Ok((mapping, GetLastError() == ERROR_ALREADY_EXISTS))
            }
        }

        /// Create the block `name`, or take over and clear the one that is
        /// still there because a program that outlived the last runtime has
        /// it open.  Only for names that a single process writes.
        pub fn create_or_take_over(name: &str) -> io::Result<Self> {
            // Both in one step: the program that still had the old one open
            // may end at any moment.
            let (mapping, was_there) = Self::create_mapping(name)?;
            // SAFETY: the mapping was just created or opened.
            let block = unsafe { Self::map(mapping, FILE_MAP_ALL_ACCESS, name) }?;
            if !was_there {
                return Ok(block);
            }
            for i in 0..std::mem::size_of::<T>() / 4 {
                // SAFETY: inside the block, which consists of words that may
                // have any value and are only accessed atomically.
                unsafe { (*(block.view.Value as *const AtomicU32).add(i)).store(0, Ordering::Relaxed) };
            }
            Ok(block)
        }

        /// Open the block `name` another process created.
        pub fn open(name: &str, writable: bool) -> io::Result<Self> {
            let access = if writable { FILE_MAP_ALL_ACCESS } else { FILE_MAP_READ };
            // SAFETY: plain Win32 calls with valid arguments.
            let block = unsafe {
                let mapping = OpenFileMappingW(access, 0, wide(name).as_ptr());
                if mapping.is_null() {
                    return Err(io::Error::last_os_error());
                }
                Self::map(mapping, access, name)?
            };
            let [magic, layout, size] = block.header().map(|w| w.load(Ordering::Acquire));
            if magic != MAGIC || layout != LAYOUT_VERSION || size as usize != std::mem::size_of::<T>() {
                return Err(super::other_layout(name, layout, size, std::mem::size_of::<T>()));
            }
            Ok(block)
        }

        /// SAFETY: `mapping` must be a file mapping opened with `access`.
        unsafe fn map(mapping: HANDLE, access: u32, name: &str) -> io::Result<Self> {
            let view = MapViewOfFile(mapping, access, 0, 0, 0);
            if view.Value.is_null() {
                let error = io::Error::last_os_error();
                CloseHandle(mapping);
                return Err(error);
            }
            let block = Self { mapping, view, name: name.to_owned(), _type: PhantomData };
            // Never look past the end of somebody else's smaller block.
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            let queried = VirtualQuery(view.Value, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
            if queried == 0 || info.RegionSize < std::mem::size_of::<T>() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("shared memory {name} is too small")));
            }
            Ok(block)
        }

        /// Announce that the block is set up.
        pub fn publish(&self) {
            super::announce(self.header(), std::mem::size_of::<T>());
        }

        /// Its name.
        pub fn name(&self) -> &str {
            &self.name
        }
    }

    impl<T: Shareable> std::ops::Deref for SharedBlock<T> {
        type Target = T;
        fn deref(&self) -> &T {
            // SAFETY: the view is at least `size_of::<T>()` bytes, page
            // aligned, and `Shareable` types are valid for any content.
            unsafe { &*(self.view.Value as *const T) }
        }
    }

    impl<T: Shareable> Drop for SharedBlock<T> {
        fn drop(&mut self) {
            // SAFETY: both were obtained in `map`.
            unsafe {
                UnmapViewOfFile(self.view);
                CloseHandle(self.mapping);
            }
        }
    }

    /// A named event that wakes one waiter per signal.
    pub struct NamedEvent {
        handle: HANDLE,
        name: String,
    }

    // SAFETY: event handles may be used from any thread.
    unsafe impl Send for NamedEvent {}
    // SAFETY: as above.
    unsafe impl Sync for NamedEvent {}

    impl NamedEvent {
        /// Create the event `name`.
        pub fn create(name: &str) -> io::Result<Self> {
            // SAFETY: plain Win32 call with valid arguments.
            let handle = unsafe { CreateEventW(std::ptr::null(), 0, 0, wide(name).as_ptr()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle, name: name.to_owned() })
        }

        /// Open the event `name` another process created.
        pub fn open(name: &str) -> io::Result<Self> {
            // SAFETY: plain Win32 call with valid arguments.
            let handle = unsafe { OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE, 0, wide(name).as_ptr()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle, name: name.to_owned() })
        }

        /// Wake a waiter (or the next one to come).
        pub fn set(&self) {
            // SAFETY: the handle is valid until drop.
            unsafe { SetEvent(self.handle) };
        }

        /// Wait for the event.  Returns false when `timeout` passed first.
        pub fn wait(&self, timeout: Duration) -> bool {
            let ms = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
            // SAFETY: the handle is valid until drop.
            unsafe { WaitForSingleObject(self.handle, ms) == WAIT_OBJECT_0 }
        }

        /// The same for a timeout of a few milliseconds.  Windows ends other waits
        /// only at the next tick of its clock, which may be 15.6 ms away.
        pub fn wait_briefly(&self, timeout: Duration) -> bool {
            // Negative means from now on, in steps of 100 ns.
            let due = -((timeout.as_nanos() / 100).min(i64::MAX as u128) as i64);
            // SAFETY: plain Win32 calls; both handles are valid until the timer is
            // closed, after the wait.
            unsafe {
                let timer = CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
                if timer.is_null() {
                    // Windows before 2018 has no such timers.
                    return self.wait(timeout);
                }
                let woken = if SetWaitableTimer(timer, &due, 0, None, std::ptr::null(), 0) != 0 {
                    let ms = timeout.as_millis().min(u32::MAX as u128 - 2) as u32 + 1;
                    WaitForMultipleObjects(2, [self.handle, timer].as_ptr(), 0, ms) == WAIT_OBJECT_0
                } else {
                    self.wait(timeout)
                };
                CloseHandle(timer);
                woken
            }
        }

        /// Its name.
        pub fn name(&self) -> &str {
            &self.name
        }
    }

    impl Drop for NamedEvent {
        fn drop(&mut self) {
            // SAFETY: opened by `create` or `open`.
            unsafe { CloseHandle(self.handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn zeroed<T>() -> Box<T> {
        // SAFETY: only used for blocks of atomics and `Seq` cells, which are
        // valid when zero.
        unsafe { Box::<T>::new_zeroed().assume_init() }
    }

    #[test]
    fn readers_never_see_half_a_value() {
        let cell: Arc<Box<Seq<DisplayClock>>> = Arc::new(zeroed());
        let writer = {
            let cell = Arc::clone(&cell);
            std::thread::spawn(move || {
                for n in 1..200_000u64 {
                    cell.store(DisplayClock { refresh_ns: n, vsync_ns: n, vsync_index: n, vsync_to_photons_ns: n });
                }
            })
        };
        let mut last = 0;
        while !writer.is_finished() {
            let v = cell.load();
            assert!(v.vsync_ns == v.refresh_ns && v.vsync_index == v.refresh_ns && v.vsync_to_photons_ns == v.refresh_ns, "{v:?}");
            assert!(v.refresh_ns >= last);
            last = v.refresh_ns;
        }
        writer.join().unwrap();
        assert_eq!(cell.load().refresh_ns, 199_999);
    }

    #[test]
    fn a_dead_writer_leaves_the_last_value() {
        let cell: Box<Seq<DisplayClock>> = zeroed();
        let last = DisplayClock { refresh_ns: 1, vsync_ns: 2, vsync_index: 3, vsync_to_photons_ns: 4 };
        cell.store(last);
        // Its process ended when half of the next value was written.
        cell.writing.store(1, Ordering::Relaxed);
        for i in 0..4 {
            unsafe { (*cell.words(2).add(i)).store(99, Ordering::Relaxed) };
        }
        assert_eq!(cell.load(), last);
    }

    #[test]
    fn a_program_that_claims_to_be_writing_holds_nobody_up() {
        let cell: Box<Seq<DisplayClock>> = zeroed();
        cell.writing.store(1, Ordering::Relaxed);
        let value = DisplayClock { refresh_ns: 1, vsync_ns: 2, vsync_index: 3, vsync_to_photons_ns: 4 };
        cell.store_alone(value);
        assert_eq!(cell.load(), value);
    }

    #[test]
    fn a_device_left_alone_goes_to_sleep() {
        let device: Box<DeviceBlock> = zeroed();
        let second = 1_000_000_000;
        assert_eq!(device.activity_level(second), -1, "no device");
        device.class.store(1, Ordering::Release);
        assert_eq!(device.activity_level(second), -1, "not known yet");
        device.used_ns.store(second, Ordering::Release);
        for (after_ms, level) in [(0, 1), (400, 1), (2_000, 2), (12_000, 0), (20_000, 3)] {
            assert_eq!(device.activity_level(second + after_ms * 1_000_000), level, "after {after_ms} ms");
        }
    }

    #[test]
    fn events_are_read_in_order_and_losses_are_skipped() {
        let ring: Box<EventRing> = zeroed();
        assert!(ring.after(0).is_none());
        for kind in 100..103 {
            ring.push(AppEvent { kind, ..Default::default() });
        }
        assert_eq!(ring.after(0).unwrap().kind, 100);
        assert_eq!(ring.after(1).unwrap().kind, 101);
        assert!(ring.after(3).is_none());
        for kind in 0..EVENT_SLOTS as u32 {
            ring.push(AppEvent { kind: 1000 + kind, ..Default::default() });
        }
        // The first three were overwritten.
        assert_eq!(ring.after(0).unwrap().kind, 1000);
    }

    #[test]
    fn the_compositor_takes_the_newest_finished_frame() {
        let block: Box<SessionBlock> = zeroed();
        assert!(block.newest_ready(0, |_| true).is_none());
        for fence_value in 1..=3 {
            block.submit(FrameSubmission { fence_value, ..Default::default() });
        }
        // The GPU finished the second frame but not the third.
        let shown = block.newest_ready(0, |s| s.fence_value <= 2).unwrap();
        assert_eq!(shown.number, 2);
        block.latched.store(2, Ordering::Release);
        assert!(block.newest_ready(2, |s| s.fence_value <= 2).is_none());
        assert_eq!(block.newest_ready(2, |_| true).unwrap().number, 3);
    }

    #[test]
    fn submissions_list_their_images() {
        let mut submission = FrameSubmission { layer_count: 2, ..Default::default() };
        submission.layers[0].kind = LAYER_PROJECTION;
        submission.layers[0].views[0].image = ImageRef { swapchain: 1, image: 2, slice: 0, reserved: 0 };
        submission.layers[0].views[1].image = ImageRef { swapchain: 1, image: 2, slice: 1, reserved: 0 };
        submission.layers[1].views[0].image = ImageRef { swapchain: 7, image: 0, slice: 0, reserved: 0 };
        // Not counted: beyond `layer_count`.
        submission.layers[2].views[0].image.swapchain = 9;
        let images: Vec<(u32, u32, u32)> = submission.images().map(|i| (i.swapchain, i.image, i.slice)).collect();
        assert_eq!(images, [(1, 2, 0), (1, 2, 1), (7, 0, 0)]);
        // A count an application made up must not reach past the array.
        submission.layer_count = 4000;
        assert_eq!(submission.layers().len(), MAX_LAYERS);
    }

    #[test]
    fn poses_are_predicted_with_their_velocity() {
        let pose = Pose {
            position: glam::Vec3::new(0.0, 1.5, 0.0),
            linear_velocity: glam::Vec3::new(1.0, 0.0, 0.0),
            angular_velocity: glam::Vec3::new(0.0, std::f32::consts::PI, 0.0),
            result: TrackingResult::Valid,
            ..Pose::default()
        };
        let shared = DevicePose::new(&pose, 1_000_000_000, true, true);
        assert!(shared.has(DEVICE_CONNECTED | DEVICE_ACTIVE | DEVICE_POSE_VALID));
        assert_eq!(shared.result, 200);
        let ahead = shared.predict(1_050_000_000);
        assert!((ahead.position[0] - 0.05).abs() < 1e-6);
        assert!((ahead.rotation().to_scaled_axis().y - 0.05 * std::f32::consts::PI).abs() < 1e-4);
        // Half a second of silence isn't extrapolated half a second.
        assert!((shared.predict(1_500_000_000).position[0] - 0.1).abs() < 1e-6);
        // A pose that is lost isn't valid, however it was flagged before.
        let lost = DevicePose::new(&pose.with_result(TrackingResult::Lost), 0, true, true);
        assert!(!lost.has(DEVICE_POSE_VALID));
        assert_eq!(lost.result, 201);
        // One that is only guessed can be used, and says so.
        assert!(!shared.has(DEVICE_POSE_GUESSED) && !lost.has(DEVICE_POSE_GUESSED));
        let guessed = DevicePose::new(&pose.with_result(TrackingResult::Limited), 0, true, true);
        assert!(guessed.has(DEVICE_POSE_VALID | DEVICE_POSE_GUESSED) && guessed.result == 200);
        assert_eq!([shared, lost, guessed].map(|seen| seen.measured()), [Some(shared.placement), None, None]);
    }

    #[test]
    fn placements_convert_to_openvr_matrices_and_back() {
        let a = Placement::new(glam::Vec3::new(1.0, 2.0, 3.0), glam::Quat::from_euler(glam::EulerRot::YXZ, 0.7, -0.3, 0.2));
        let rows = a.rows();
        assert_eq!([rows[0][3], rows[1][3], rows[2][3]], [1.0, 2.0, 3.0]);
        let back = Placement::from_rows(&rows);
        assert!(back.translation().abs_diff_eq(a.translation(), 1e-6));
        assert!(back.rotation().angle_between(a.rotation()) < 1e-3);
        // Row times column is what applications compute with it.
        let p = a.matrix().transform_point3(glam::Vec3::new(0.1, 0.2, 0.3));
        let q = rows[1][0] * 0.1 + rows[1][1] * 0.2 + rows[1][2] * 0.3 + rows[1][3];
        assert!((p.y - q).abs() < 1e-6);
        let nothing = a.then(&a.inverse());
        assert!(nothing.translation().length() < 1e-6 && nothing.rotation().angle_between(glam::Quat::IDENTITY) < 1e-3);
        // All zeros, as from memory nobody filled, isn't a rotation.
        assert_eq!(Placement::from_rows(&[[0.0; 4]; 3]), Placement::default());
    }

    #[test]
    fn mirror_images_arrive_only_while_watched() {
        let mirror: Box<MirrorBlock> = zeroed();
        assert!(mirror.wanted(1_000).is_none());
        let request = MirrorRequest { view: MIRROR_LEFT, width: 2, height: 1, fps: 60, ..MirrorRequest::default() };
        mirror.watch(request, 1_000_000_000);
        assert_eq!(mirror.wanted(1_100_000_000), Some(request));
        assert!(mirror.wanted(1_600_000_000).is_none(), "nobody looked for 600 ms");

        let mut pixels = Vec::new();
        assert!(mirror.read(0, 5, &mut pixels).is_none());
        assert!(mirror.publish(2, 1, 10, |p| p.copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8])));
        let info = mirror.read(0, 11, &mut pixels).unwrap();
        assert_eq!((info.number, info.width, info.height), (1, 2, 1));
        assert_eq!(pixels, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(mirror.read(info.number, 12, &mut pixels).is_none(), "seen already");
        for n in 0..10u8 {
            assert!(mirror.publish(1, 1, 20, |p| p.fill(n)));
        }
        assert_eq!(mirror.read(info.number, 21, &mut pixels).unwrap().number, 11);
        assert_eq!(pixels, [9; 4]);
        assert!(!mirror.publish(MIRROR_MAX_WIDTH as u32 + 1, 1, 30, |_| unreachable!()));
    }

    #[test]
    fn a_mirror_that_was_cleared_has_nothing_left_to_read() {
        let mirror: Box<MirrorBlock> = zeroed();
        let mut pixels = Vec::new();
        for shade in 1..=4 {
            assert!(mirror.publish(2, 2, 10, |pixels| pixels.fill(shade)));
        }
        let last = mirror.read(0, 11, &mut pixels).expect("a picture").number;
        // Somebody is still copying the newest one.
        let newest = mirror.newest.load(Ordering::SeqCst) as usize;
        mirror.slots[newest].read_until_ns.store(500, Ordering::SeqCst);
        assert!(!mirror.clear(20));
        assert!(mirror.read(0, 0, &mut pixels).is_none(), "nobody else gets it");
        assert!(mirror.clear(600));
        // SAFETY: nobody else uses the block.
        assert!(mirror.slots.iter().all(|slot| unsafe { &*slot.pixels.get() }.iter().all(|value| *value == 0)));
        // The next one is new for whoever saw the last one.
        assert!(mirror.publish(2, 2, 700, |pixels| pixels.fill(9)));
        assert!(mirror.read(last, 701, &mut pixels).is_some_and(|info| info.number == last + 1) && pixels == [9; 16]);
    }

    #[test]
    fn vsync_counting_continues_between_updates() {
        let clock = DisplayClock { refresh_ns: 10_000_000, vsync_ns: 1_000_000_000, vsync_index: 50, vsync_to_photons_ns: 0 };
        let (since, index) = clock.since_vsync(1_025_000_000).unwrap();
        assert!((since - 0.005).abs() < 1e-6);
        assert_eq!(index, 52);
        assert!(DisplayClock::default().since_vsync(5).is_none());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn blocks_can_be_shared_by_name() {
        let name = format!("Local\\OpenVRX.test.{}", std::process::id());
        let ours = SharedBlock::<RuntimeBlock>::create(&name).unwrap();
        assert!(SharedBlock::<RuntimeBlock>::create(&name).is_err(), "created twice");
        // Not published yet.
        assert!(SharedBlock::<RuntimeBlock>::open(&name, false).is_err());
        ours.publish();
        let theirs = SharedBlock::<RuntimeBlock>::open(&name, false).unwrap();
        ours.devices[3].class.store(2, Ordering::Release);
        ours.room.store(RoomOrigins { play_area: [2.0, 3.0], ..Default::default() });
        assert_eq!(theirs.devices[3].class.load(Ordering::Acquire), 2);
        assert_eq!(theirs.room.load().play_area, [2.0, 3.0]);
        // The next runtime takes the block over although it is still open.
        let next = SharedBlock::<RuntimeBlock>::create_or_take_over(&name).unwrap();
        assert_eq!(theirs.devices[3].class.load(Ordering::Acquire), 0);
        assert_eq!(theirs.magic.load(Ordering::Acquire), 0, "not published yet");
        next.publish();
        next.devices[5].class.store(1, Ordering::Release);
        assert_eq!(theirs.devices[5].class.load(Ordering::Acquire), 1);
        drop(next);
        // Something else under that name is refused, not misread.
        assert!(SharedBlock::<SessionBlock>::open(&name, true).is_err());
        drop((ours, theirs));
        assert!(SharedBlock::<RuntimeBlock>::open(&name, false).is_err(), "outlived its users");
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn events_wake_once() {
        use std::time::Duration;
        let name = format!("Local\\OpenVRX.test.event.{}", std::process::id());
        let ours = NamedEvent::create(&name).unwrap();
        let theirs = NamedEvent::open(&name).unwrap();
        assert!(!theirs.wait(Duration::from_millis(1)));
        ours.set();
        assert!(theirs.wait(Duration::from_millis(100)));
        assert!(!theirs.wait(Duration::from_millis(1)));
        ours.set();
        assert!(theirs.wait_briefly(Duration::from_millis(10)));
        // A busy PC may make any of them late, but not most.
        let mut times: Vec<Duration> = (0..21)
            .map(|_| {
                let began = std::time::Instant::now();
                assert!(!theirs.wait_briefly(Duration::from_millis(5)));
                began.elapsed()
            })
            .collect();
        times.sort();
        assert!((Duration::from_micros(4_900)..Duration::from_millis(8)).contains(&times[10]), "{times:?}");
    }
}
