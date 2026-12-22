//! A blocking named pipe with deadlines.
//!
//! The pipe is opened for overlapped access, because that is the only way a
//! read can be given up after a while: a program must not hang because the
//! runtime does.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// The client's end of a named pipe.
#[derive(Debug)]
pub struct Pipe {
    handle: OwnedHandle,
    /// Signalled when a transfer ends.
    done: OwnedHandle,
}

fn left(deadline: Instant) -> u32 {
    deadline.saturating_duration_since(Instant::now()).as_millis().min(u128::from(u32::MAX - 1)) as u32
}

impl Pipe {
    /// Connect to the pipe `name`.  Fails at once when there is none, and
    /// waits until `deadline` when all its instances are busy.
    pub fn connect(name: &str, deadline: Instant) -> io::Result<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let handle = loop {
            // "Identification" keeps whoever serves the pipe from acting in
            // the name of a program that runs as administrator.
            // SAFETY: plain Win32 call with valid arguments.
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    std::ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                // SAFETY: just opened, owned by nobody else.
                break unsafe { OwnedHandle::from_raw_handle(handle) };
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) || Instant::now() >= deadline {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // SAFETY: plain Win32 call with valid arguments.
        let done = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if done.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: just created, owned by nobody else.
        Ok(Self { handle, done: unsafe { OwnedHandle::from_raw_handle(done) } })
    }

    /// Process id of the server.
    pub fn server_pid(&self) -> io::Result<u32> {
        let mut pid = 0;
        // SAFETY: the handle is valid and `pid` is writable.
        match unsafe { GetNamedPipeServerProcessId(self.handle.as_raw_handle(), &mut pid) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(pid),
        }
    }

    /// Run one transfer to its end, or cancel it at the deadline.  Returns
    /// the number of bytes.
    ///
    /// # Safety
    /// `start` must begin one overlapped operation on the pipe with the
    /// structure it is given, and the operation's buffer must live as long
    /// as this call.
    unsafe fn transfer(&self, deadline: Instant, start: impl FnOnce(*mut OVERLAPPED) -> i32) -> io::Result<usize> {
        let mut overlapped: OVERLAPPED = std::mem::zeroed();
        overlapped.hEvent = self.done.as_raw_handle();
        let pipe = self.handle.as_raw_handle();
        let mut bytes = 0;
        if start(&mut overlapped) == 0 {
            let error = GetLastError();
            if error != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            if WaitForSingleObject(self.done.as_raw_handle(), left(deadline)) != WAIT_OBJECT_0 {
                CancelIoEx(pipe, &overlapped);
                // The kernel may write to the buffer until the cancellation
                // is complete, so wait for that.  If the data arrived just
                // before, it counts.
                if GetOverlappedResult(pipe, &overlapped, &mut bytes, 1) != 0 {
                    return Ok(bytes as usize);
                }
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
        }
        match GetOverlappedResult(pipe, &overlapped, &mut bytes, 1) {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(bytes as usize),
        }
    }

    /// Read what there is, at least one byte.  Returns 0 when the server
    /// closed the pipe.
    pub fn read(&self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let length = buffer.len().min(1 << 20) as u32;
        // SAFETY: the buffer outlives the call, which ends the operation.
        let result = unsafe {
            self.transfer(deadline, |overlapped| {
                ReadFile(self.handle.as_raw_handle(), buffer.as_mut_ptr(), length, std::ptr::null_mut(), overlapped)
            })
        };
        match result {
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            other => other,
        }
    }

    /// Write all of `data`.
    pub fn write_all(&self, mut data: &[u8], deadline: Instant) -> io::Result<()> {
        while !data.is_empty() {
            let length = data.len().min(1 << 20) as u32;
            // SAFETY: the data outlives the call, which ends the operation.
            let written = unsafe {
                self.transfer(deadline, |overlapped| {
                    WriteFile(self.handle.as_raw_handle(), data.as_ptr(), length, std::ptr::null_mut(), overlapped)
                })?
            };
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[written..];
        }
        Ok(())
    }
}
