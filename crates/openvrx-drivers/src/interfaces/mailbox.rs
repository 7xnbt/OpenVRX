//! `IVRMailbox_002`: named queues of JSON messages ([`crate::mailbox`]).
//!
//! No header describes it.  What is here comes from Valve's `lighthouse`
//! driver of SteamVR 2.19, which uses four functions, in this order in the
//! table:
//!
//! 0. open a mailbox: `(name, *handle, actual name buffer, its size)`;
//! 1. close it: `(handle)`;
//! 2. send: `(from handle, to name, message)`;
//! 3. read: `(handle, buffer, its size, *size needed)`, which answers 2 when
//!    the buffer is too small, after which the driver tries again with as
//!    much room as it was told.
//!
//! Each returns 0 when it worked.  The driver reads until it gets anything
//! but 0, and sees 1 as "no message".

use std::ffi::c_char;

use super::{give, give_text, serve, text};
use crate::mailbox::MailboxError;
use crate::openvr::host_side::This;

/// The functions of `IVRMailbox_002`.
#[repr(C)]
pub(crate) struct MailboxVtable {
    open: unsafe extern "system" fn(This, *const c_char, *mut u64, *mut c_char, u32) -> u32,
    close: unsafe extern "system" fn(This, u64) -> u32,
    send: unsafe extern "system" fn(This, u64, *const c_char, *const c_char) -> u32,
    read: unsafe extern "system" fn(This, u64, *mut c_char, u32, *mut u32) -> u32,
}

const _: () = assert!(size_of::<MailboxVtable>() == 32);

pub(super) static TABLE: MailboxVtable = MailboxVtable { open, close, send, read };

/// What is answered when OpenVRX itself can't serve the call.
const FAILED: u32 = MailboxError::InvalidHandle as u32;

unsafe extern "system" fn open(this: This, name: *const c_char, handle: *mut u64, actual: *mut c_char, size: u32) -> u32 {
    serve(this, "IVRMailbox::RegisterMailbox", FAILED, |call| {
        // SAFETY: the driver passes a text or null.
        let name = unsafe { text(name) }.unwrap_or_default();
        match call.shared.mailboxes.open(&name) {
            Ok(opened) => {
                tracing::debug!(driver = call.driver.name(), name = %name, "a driver opened a mailbox");
                // SAFETY: the places are the driver's, with the room it says.
                unsafe {
                    give(handle, opened);
                    give_text(&name, actual, size);
                }
                0
            }
            Err(error) => {
                call.complain(|| format!("it can't open the mailbox \"{name}\": {error}"));
                error as u32
            }
        }
    })
}

unsafe extern "system" fn close(this: This, handle: u64) -> u32 {
    serve(this, "IVRMailbox::UndoRegisterMailbox", FAILED, |call| match call.shared.mailboxes.close(handle) {
        Ok(()) => 0,
        Err(error) => error as u32,
    })
}

unsafe extern "system" fn send(this: This, from: u64, to: *const c_char, message: *const c_char) -> u32 {
    serve(this, "IVRMailbox::PostMessage", FAILED, |call| {
        // SAFETY: the driver passes texts or null.
        let (to, message) = unsafe { (text(to).unwrap_or_default(), text(message).unwrap_or_default()) };
        match call.shared.mailboxes.send(from, &to, &message) {
            Ok(()) => 0,
            Err(error) => {
                tracing::debug!(driver = call.driver.name(), to = %to, %error, "a driver's message couldn't be delivered");
                error as u32
            }
        }
    })
}

unsafe extern "system" fn read(this: This, handle: u64, buffer: *mut c_char, size: u32, needed: *mut u32) -> u32 {
    serve(this, "IVRMailbox::ReadMessage", FAILED, |call| {
        let room = if buffer.is_null() { 0 } else { size as usize };
        match call.shared.mailboxes.take_fitting(handle, room) {
            Ok(message) => {
                // SAFETY: the buffer has `size` bytes, which is enough.
                let length = unsafe { give_text(&message, buffer, size) };
                // SAFETY: as above.
                unsafe { give(needed, length) };
                0
            }
            Err((error, length)) => {
                // SAFETY: the place is the driver's, or null.
                unsafe { give(needed, u32::try_from(length).unwrap_or(u32::MAX)) };
                error as u32
            }
        }
    })
}
