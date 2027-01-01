//! Holds the graphics card up, for tests of what others do meanwhile.

#[cfg_attr(windows, path = "brake/windows.rs")]
#[cfg_attr(target_os = "linux", path = "brake/linux.rs")]
mod system;

pub use system::Brake;
