//! There is one runtime at a time.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
#[cfg(windows)]
mod windows;

use std::time::{Duration, Instant};

use openvrx_core::runtime::RuntimeState;
use openvrx_ipc::{ClientKind, Request, Response};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use linux::OnlyRuntime;
#[cfg(windows)]
pub use windows::OnlyRuntime;

/// How long another runtime may take to get ready or to end.
const PATIENCE: Duration = Duration::from_secs(15);

impl OnlyRuntime {
    /// Become the runtime.  One that is just starting or ending is waited
    /// for; the error says why this process can't be it.
    pub async fn claim() -> Result<Self, String> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(claim) = Self::try_claim()? {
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
