//! There is one runtime at a time.

use std::time::{Duration, Instant};

use openvrx_core::runtime::RuntimeState;
use openvrx_ipc::protocol::only_runtime_name;
use openvrx_ipc::{ClientKind, Request, Response};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;

/// How long another runtime may take to get ready or to end.
const PATIENCE: Duration = Duration::from_secs(15);

/// Held by the process that is the runtime.  It is only the existence of the
/// named object that counts, and Windows removes it with the process.
pub struct OnlyRuntime(HANDLE);

// SAFETY: a handle may be closed from any thread.
unsafe impl Send for OnlyRuntime {}

impl OnlyRuntime {
    fn try_claim() -> Option<Self> {
        let name: Vec<u16> = only_runtime_name().encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero and outlives the call; the last
        // error is read before anything else can change it.
        let (handle, error) = unsafe { (CreateMutexW(std::ptr::null(), 0, name.as_ptr()), GetLastError()) };
        if handle.is_null() {
            // Somebody with other rights has it.
            tracing::debug!(error, "the runtime's name can't be claimed");
            return None;
        }
        let claim = Self(handle);
        (error != ERROR_ALREADY_EXISTS).then_some(claim)
    }

    /// Become the runtime.  One that is just starting or ending is waited
    /// for; the error says why this process can't be it.
    pub async fn claim() -> Result<Self, String> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(claim) = Self::try_claim() {
                return Ok(claim);
            }
            if let Some(pid) = running().await {
                return Err(format!("the OpenVRX runtime is already running (process {pid})"));
            }
            if Instant::now() >= deadline {
                return Err("another OpenVRX runtime exists, but it doesn't answer".into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

impl Drop for OnlyRuntime {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this object alone.
        unsafe { CloseHandle(self.0) };
    }
}

/// The process of a runtime that answers and isn't ending.
async fn running() -> Option<u32> {
    let client = openvrx_ipc::connect_with_timeout(ClientKind::ControlPanel, "openvrxd".into(), Duration::from_millis(500)).await.ok()?;
    let ending = match client.request(Request::GetStatus).await {
        Ok(Response::Status { state, .. }) => matches!(state, RuntimeState::Stopping | RuntimeState::Stopped),
        _ => true,
    };
    let pid = match client.request(Request::GetRuntimeInfo).await {
        Ok(Response::RuntimeInfo { info }) => Some(info.pid),
        _ => None,
    };
    client.close().await;
    pid.filter(|_| !ending)
}
