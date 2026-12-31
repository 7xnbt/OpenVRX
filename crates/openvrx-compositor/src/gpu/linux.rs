//! What stands in for the graphics card on Linux until OpenVRX can draw there.
//! Only [`crate::headless`] uses it: programs get their tickets, but neither a
//! texture nor a fence.

use openvrx_ipc::session::{AppErrorCode, SwapchainRequest};

use crate::api::{ApiError, NO_HANDLE};

/// Which graphics adapter to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterChoice {
    /// None, for tests.
    Software,
}

/// The graphics device that isn't there.
pub struct Gpu {
    /// Its name.
    pub name: String,
}

impl Gpu {
    /// "Open" it.
    pub fn new(_choice: AdapterChoice, _debug: bool) -> Result<Self, ApiError> {
        Ok(Self { name: "none (OpenVRX can't use a graphics card on Linux yet)".into() })
    }

    /// Always refused.
    pub fn create_shared_images(&self, _request: &SwapchainRequest) -> Result<Vec<SharedTexture>, ApiError> {
        Err(ApiError::new(AppErrorCode::NotImplemented, "OpenVRX can't share textures with programs on Linux yet"))
    }

    /// What a session has instead of a fence.
    pub fn create_shared_fence(&self) -> Result<SharedFence, ApiError> {
        Ok(SharedFence)
    }
}

/// A texture that a program draws into.  There are none on Linux yet.
pub enum SharedTexture {}

impl SharedTexture {
    /// Its handle.
    pub fn handle(&self) -> u64 {
        match *self {}
    }
}

/// Whether a fence reached a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceState {
    /// The work is done.
    Reached,
    /// Not yet.
    Pending,
    /// The program that signals the fence died.  Without a fence only the end
    /// of its connection tells that.
    Lost,
}

/// Stands where a session has its fence.  Nobody can signal it.
pub struct SharedFence;

impl SharedFence {
    /// There is none.
    pub fn handle(&self) -> u64 {
        NO_HANDLE
    }

    /// Only what needs no graphics card (0) is done.
    pub fn state(&self, value: u64) -> FenceState {
        if value == 0 {
            FenceState::Reached
        } else {
            FenceState::Pending
        }
    }
}
