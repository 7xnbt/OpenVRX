//! Being told by Windows when something is plugged in or out.
//!
//! Windows calls a function on a thread of its own. No window and no message
//! loop are needed. The function only wakes the watcher, which then looks for
//! itself.

use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::panic::catch_unwind;
use std::ptr::null_mut;

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_MapCrToWin32Err, CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
    CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CR_SUCCESS,
    HCMNOTIFICATION,
};
use windows_sys::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_SUCCESS};

use crate::watcher::Nudge;

// From Windows' `usbiodef.h`, `hidclass.h` and `ntddvdeo.h`.
const USB_DEVICE: GUID = GUID::from_u128(0xa5dcbf10_6530_11d2_901f_00c04fb951ed);
const HID: GUID = GUID::from_u128(0x4d1e55b2_f16f_11cf_88cb_001111000030);
const MONITOR: GUID = GUID::from_u128(0xe6f07b5f_ee97_4a90_b076_33f57bf4eaa7);

/// Whom to wake.
struct Context {
    nudge: Nudge,
    displays: bool,
}

/// Windows uses it from threads of its own, perhaps from two at once.
const _: () = {
    const fn can_be_shared<T: Send + Sync>() {}
    can_be_shared::<Context>();
};

/// Reports one kind of device for as long as it exists.
pub(super) struct Notification {
    handle: HCMNOTIFICATION,
    /// Belongs to this. A plain pointer, because Windows' thread uses it too.
    context: *mut Context,
}

/// Have USB devices, input devices and monitors reported. Without one of them
/// the watcher still works, only slower, so an error goes to the log.
pub(super) fn all(nudge: &Nudge) -> Vec<Notification> {
    let classes = [("USB devices", USB_DEVICE, false), ("input devices", HID, false), ("monitors", MONITOR, true)];
    let register = |(name, class, displays)| {
        let context = Context { nudge: nudge.clone(), displays };
        Notification::new(class, context)
            .inspect_err(|error| tracing::warn!(%error, "Windows doesn't report {name}; plugging one in is noticed a few seconds later"))
            .ok()
    };
    classes.into_iter().filter_map(register).collect()
}

impl Notification {
    fn new(class: GUID, context: Context) -> io::Result<Self> {
        // SAFETY: plain numbers, for which zero is a value like any other.
        let mut filter: CM_NOTIFY_FILTER = unsafe { zeroed() };
        filter.cbSize = size_of::<CM_NOTIFY_FILTER>() as u32;
        filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
        filter.u.DeviceInterface.ClassGuid = class;

        let mut this = Self { handle: null_mut(), context: Box::into_raw(Box::new(context)) };
        // SAFETY: the filter is complete. The context lives until `drop` has
        // ended the notification.
        let result = unsafe { CM_Register_Notification(&filter, this.context.cast::<c_void>(), Some(changed), &mut this.handle) };
        if result != CR_SUCCESS {
            this.handle = null_mut();
            // SAFETY: translates one number into another.
            let code = unsafe { CM_MapCrToWin32Err(result, ERROR_GEN_FAILURE) };
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        Ok(this)
    }
}

impl Drop for Notification {
    fn drop(&mut self) {
        // SAFETY: the handle is Windows', and is given back once. This waits until
        // `changed` has returned. It never runs inside `changed`, which would wait
        // for itself.
        let ended = self.handle.is_null() || unsafe { CM_Unregister_Notification(self.handle) } == CR_SUCCESS;
        if ended {
            // SAFETY: from `Box::into_raw`, and Windows doesn't use it any more.
            drop(unsafe { Box::from_raw(self.context) });
        } else {
            // Windows may still call, so the context has to stay.
            tracing::warn!("Windows doesn't stop reporting what is plugged in");
        }
    }
}

/// Called by Windows.
unsafe extern "system" fn changed(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    if matches!(action, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL | CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL) {
        // SAFETY: the context was given to Windows in `new` and is alive.
        let context = unsafe { &*context.cast::<Context>() };
        // A panic must not reach Windows, and has been printed by now.
        let _ = catch_unwind(std::panic::AssertUnwindSafe(|| context.nudge.changed(context.displays)));
    }
    ERROR_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_accepts_all_three() {
        let (nudge, _inbox) = Nudge::for_tests();
        let notifications = all(&nudge);
        assert_eq!(notifications.len(), 3);
    }

    #[test]
    fn a_report_wakes_the_watcher() {
        let (nudge, inbox) = Nudge::for_tests();
        let context = Context { nudge, displays: true };
        // SAFETY: the context outlives the call, as it would with Windows calling.
        let result = unsafe {
            changed(null_mut(), (&raw const context).cast(), CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, std::ptr::null(), 0)
        };
        assert_eq!(result, ERROR_SUCCESS);
        assert!(inbox.try_recv().is_ok());
    }
}
