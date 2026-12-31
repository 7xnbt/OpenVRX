//! `IVRServerDriverHost`, in two versions: devices, poses and events.

use std::ffi::{c_char, c_void};
use std::sync::atomic::Ordering;

use super::{serve, text, Call};
use crate::device;
use crate::display::{dirty, Overrides};
#[cfg(not(windows))]
use crate::openvr::host_side::MatrixByValue;
use crate::openvr::host_side::{ServerDriverHost005Vtable, ServerDriverHost006Vtable, This};
use crate::openvr::numbers::{event, tracking_result};
use crate::openvr::types::Matrix34;
use crate::openvr::{DriverPose, Event, EventData, Rect2, TrackedDevicePose};
use crate::pose::{moment, to_tracked};
use crate::status::HostEvent;

pub(super) static TABLE_006: ServerDriverHost006Vtable = ServerDriverHost006Vtable {
    tracked_device_added: tracked_device_added::<6>,
    tracked_device_pose_updated: tracked_device_pose_updated::<6>,
    vsync_event: vsync_event::<6>,
    vendor_specific_event: vendor_specific_event::<6>,
    is_exiting: is_exiting::<6>,
    poll_next_event: poll_next_event::<6>,
    get_raw_tracked_device_poses: get_raw_tracked_device_poses::<6>,
    request_restart: request_restart::<6>,
    get_frame_timings: get_frame_timings::<6>,
    set_display_eye_to_head: set_display_eye_to_head::<6>,
    set_display_projection_raw,
    set_recommended_render_target_size,
};

pub(super) static TABLE_005: ServerDriverHost005Vtable = ServerDriverHost005Vtable {
    tracked_device_added: tracked_device_added::<5>,
    tracked_device_pose_updated: tracked_device_pose_updated::<5>,
    vsync_event: vsync_event::<5>,
    vendor_specific_event: vendor_specific_event::<5>,
    is_exiting: is_exiting::<5>,
    poll_next_event: poll_next_event::<5>,
    get_raw_tracked_device_poses: get_raw_tracked_device_poses::<5>,
    #[cfg(windows)]
    tracked_device_display_transform_updated: set_display_eye_to_head::<5>,
    #[cfg(not(windows))]
    tracked_device_display_transform_updated,
    request_restart: request_restart::<5>,
    get_frame_timings: get_frame_timings::<5>,
};

/// A function's name with its version, which keeps the versions apart; see
/// [`serve`].
macro_rules! name {
    ($version:ident, $function:literal) => {
        if $version == 5 {
            concat!("IVRServerDriverHost_005::", $function)
        } else {
            concat!("IVRServerDriverHost_006::", $function)
        }
    };
}

// SAFETY, for all functions below: drivers pass texts or null, and pointers
// to what the interface asks for or null.

unsafe extern "system" fn tracked_device_added<const VERSION: u32>(
    this: This,
    serial: *const c_char,
    class: i32,
    object: *mut c_void,
) -> bool {
    serve(this, name!(VERSION, "TrackedDeviceAdded"), false, |call| {
        let serial = text(serial).unwrap_or_default();
        match device::add(call.shared, call.driver, &serial, class, object) {
            Ok(()) => true,
            Err(problem) => {
                call.driver.set_problem(call.shared, &serial, Some(format!("the device `{serial}` is left out: {problem}")));
                false
            }
        }
    })
}

unsafe extern "system" fn tracked_device_pose_updated<const VERSION: u32>(this: This, index: u32, pose: *const DriverPose, size: u32) {
    serve(this, name!(VERSION, "TrackedDevicePoseUpdated"), (), |call| {
        if size as usize != size_of::<DriverPose>() || pose.is_null() {
            call.complain(|| format!("a pose of {size} bytes; it should have {}", size_of::<DriverPose>()));
            return;
        }
        let Some(run) = call.driver.run() else {
            return;
        };
        let Some(device) = run.device(index) else {
            call.complain(|| format!("a pose for device {index}, which isn't one of its own"));
            return;
        };
        device.pose(call.shared, call.driver, &run, &pose.read_unaligned());
        if device.class == openvrx_core::device::DeviceClass::Controller {
            call.shared.hands.look(call.shared, run.context.now().as_ns());
        }
    });
}

unsafe extern "system" fn vsync_event<const VERSION: u32>(this: This, offset: f64) {
    serve(this, name!(VERSION, "VsyncEvent"), (), |call| {
        if let Some(run) = call.driver.run() {
            call.shared.last_vsync.store(moment(run.context.now(), offset).as_ns(), Ordering::Release);
        }
    });
}

unsafe extern "system" fn vendor_specific_event<const VERSION: u32>(
    this: This,
    index: u32,
    kind: i32,
    data: *const EventData,
    offset: f64,
) {
    serve(this, name!(VERSION, "VendorSpecificEvent"), (), |call| {
        let Some(run) = call.driver.run() else {
            return;
        };
        let kind = kind as u32;
        if matches!(kind, event::PROPERTY_CHANGED | event::IPD_CHANGED) {
            // ALVR sends these after it has set a property.  Everybody was
            // told when it was set.
            return;
        }
        if !event::may_be_sent_by_drivers(kind) {
            call.complain(|| format!("event {kind} isn't one that drivers may send"));
            return;
        }
        let Some(device) = run.device(index) else {
            call.complain(|| format!("event {kind} is about device {index}, which isn't one of its own"));
            return;
        };
        let data = if data.is_null() { EventData::default() } else { data.read_unaligned() };
        match kind {
            event::LENS_DISTORTION_CHANGED => device.screen.look_again(dirty::GEOMETRY | dirty::LENSES),
            event::INVALIDATE_SWAP_TEXTURE_SETS => device.screen.look_again(dirty::TEXTURES),
            event::DRIVER_REQUESTED_QUIT => call.shared.report(HostEvent::QuitRequested { driver: call.driver.name().to_owned() }),
            _ => {}
        }
        let name = call.driver.name().to_owned();
        call.shared.report(HostEvent::DeviceEvent { driver: name, device: device.id, event: kind, data: data.0 });
        call.shared.tell_drivers(kind, index, data, moment(run.context.now(), offset));
    });
}

unsafe extern "system" fn is_exiting<const VERSION: u32>(this: This) -> bool {
    serve(this, name!(VERSION, "IsExiting"), true, |call| {
        call.shared.exiting.load(Ordering::Acquire) || call.driver.run().is_none_or(|run| run.ending())
    })
}

unsafe extern "system" fn poll_next_event<const VERSION: u32>(this: This, place: *mut Event, size: u32) -> bool {
    serve(this, name!(VERSION, "PollNextEvent"), false, |call| {
        let Some(run) = call.driver.run().filter(|_| !place.is_null()) else {
            return false;
        };
        let Some(event) = call.driver.next_event(run.context.now()) else {
            return false;
        };
        // Drivers built with older headers have less room.
        let size = (size as usize).min(size_of::<Event>());
        std::ptr::copy_nonoverlapping((&raw const event).cast::<u8>(), place.cast::<u8>(), size);
        true
    })
}

unsafe extern "system" fn get_raw_tracked_device_poses<const VERSION: u32>(
    this: This,
    ahead: f32,
    poses: *mut TrackedDevicePose,
    count: u32,
) {
    serve(this, name!(VERSION, "GetRawTrackedDevicePoses"), (), |call| {
        if poses.is_null() {
            return;
        }
        call.driver.reads_poses.store(true, Ordering::Relaxed);
        let run = call.driver.run();
        for index in 0..count {
            let device = run.as_ref().and_then(|run| run.context.registry().get_by_index(index));
            let pose = match (&device, &run) {
                (Some(device), Some(run)) => to_tracked(device, ahead, run.context.now()),
                _ => TrackedDevicePose { result: tracking_result::UNINITIALIZED, ..TrackedDevicePose::default() },
            };
            poses.add(index as usize).write_unaligned(pose);
        }
    });
}

unsafe extern "system" fn request_restart<const VERSION: u32>(
    this: This,
    reason: *const c_char,
    executable: *const c_char,
    arguments: *const c_char,
    folder: *const c_char,
) {
    serve(this, name!(VERSION, "RequestRestart"), (), |call| {
        let own = |pointer| text(pointer).unwrap_or_default().into_owned();
        let reason = own(reason);
        tracing::info!(driver = call.driver.name(), reason, "a driver asks for a restart");
        call.shared.report(HostEvent::RestartRequested {
            driver: call.driver.name().to_owned(),
            reason,
            executable: own(executable),
            arguments: own(arguments),
            folder: own(folder),
        });
    });
}

unsafe extern "system" fn get_frame_timings<const VERSION: u32>(this: This, _timings: *mut c_void, _count: u32) -> u32 {
    serve(this, name!(VERSION, "GetFrameTimings"), 0, |call| {
        call.complain(|| "it asks for the timing of frames, which the host doesn't know".into());
        0
    })
}

/// Change how the headset's display is seen, whichever driver has it: some
/// drivers exist only to do this for another one.
fn change_display(call: &Call, index: u32, change: impl FnOnce(&mut Overrides)) {
    if index != 0 {
        call.complain(|| format!("device {index} isn't a headset"));
        return;
    }
    match call.shared.device(0) {
        Some((_, _, headset)) => headset.screen.change_overrides(change),
        None => call.complain(|| "there is no headset from a driver".into()),
    }
}

unsafe extern "system" fn set_display_eye_to_head<const VERSION: u32>(
    this: This,
    index: u32,
    left: *const Matrix34,
    right: *const Matrix34,
) {
    let name = if VERSION == 5 {
        "IVRServerDriverHost_005::TrackedDeviceDisplayTransformUpdated"
    } else {
        "IVRServerDriverHost_006::SetDisplayEyeToHead"
    };
    serve(this, name, (), |call| {
        if left.is_null() || right.is_null() {
            return;
        }
        let eyes = [left.read_unaligned(), right.read_unaligned()];
        if !eyes.iter().flatten().flatten().all(|value| value.is_finite()) {
            call.complain(|| "the places of the eyes aren't made of numbers; they are ignored".into());
            return;
        }
        change_display(call, index, |display| display.eye_to_head = Some(eyes));
    });
}

/// The same with the matrices themselves as arguments, which is how version 5
/// has it.  On Windows that is the same as pointers to them.
#[cfg(not(windows))]
unsafe extern "system" fn tracked_device_display_transform_updated(this: This, index: u32, left: MatrixByValue, right: MatrixByValue) {
    set_display_eye_to_head::<5>(this, index, &left.0, &right.0);
}

unsafe extern "system" fn set_display_projection_raw(this: This, index: u32, left: *const Rect2, right: *const Rect2) {
    serve(this, "IVRServerDriverHost_006::SetDisplayProjectionRaw", (), |call| {
        if left.is_null() || right.is_null() {
            return;
        }
        // Left, right, top, bottom, with the signs of `GetProjectionRaw`.
        let edges = |eye: Rect2| [eye.top_left[0], eye.bottom_right[0], eye.top_left[1], eye.bottom_right[1]];
        let views = [edges(left.read_unaligned()), edges(right.read_unaligned())];
        if !views.iter().flatten().all(|value| value.is_finite()) {
            call.complain(|| "the views of the eyes aren't made of numbers; they are ignored".into());
            return;
        }
        change_display(call, index, |display| display.projection = Some(views));
    });
}

unsafe extern "system" fn set_recommended_render_target_size(this: This, index: u32, width: u32, height: u32) {
    serve(this, "IVRServerDriverHost_006::SetRecommendedRenderTargetSize", (), |call| {
        if width == 0 || height == 0 {
            call.complain(|| format!("a size of {width}x{height} to draw; it's ignored"));
            return;
        }
        change_display(call, index, |display| display.render_size = Some([width, height]));
    });
}
