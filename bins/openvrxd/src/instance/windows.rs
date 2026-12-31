//! A named object of Windows says that there is a runtime.

use openvrx_ipc::protocol::only_runtime_name;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;

/// Held by the process that is the runtime.  It is only the existence of the
/// named object that counts, and Windows removes it with the process.
pub struct OnlyRuntime(HANDLE);

// SAFETY: a handle may be closed from any thread.
unsafe impl Send for OnlyRuntime {}

impl OnlyRuntime {
    /// Become the runtime if nobody else is.
    pub(super) fn try_claim() -> Result<Option<Self>, String> {
        let name: Vec<u16> = only_runtime_name().encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero and outlives the call; the last
        // error is read before anything else can change it.
        let (handle, error) = unsafe { (CreateMutexW(std::ptr::null(), 0, name.as_ptr()), GetLastError()) };
        if handle.is_null() {
            // Somebody with other rights has it.
            tracing::debug!(error, "the runtime's name can't be claimed");
            return Ok(None);
        }
        let claim = Self(handle);
        Ok((error != ERROR_ALREADY_EXISTS).then_some(claim))
    }
}

impl Drop for OnlyRuntime {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this object alone.
        unsafe { CloseHandle(self.0) };
    }
}
