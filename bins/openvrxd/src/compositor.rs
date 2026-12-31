//! Starts what draws: the compositor, which puts the pictures of all programs
//! together and shows them in the headset.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{draws_on_a_card, start};
#[cfg(target_os = "macos")]
pub use macos::{draws_on_a_card, start};
#[cfg(windows)]
pub use windows::{draws_on_a_card, start};

/// What the user is told while the processor draws.
pub const NO_CARD: &str = "No graphics card can be used, so the processor draws, which is too slow for most games.";
