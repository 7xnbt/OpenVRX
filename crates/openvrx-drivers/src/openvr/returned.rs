//! The two functions of drivers that return a structure.  C++ compilers for
//! Windows and for Linux do that in different ways, so each has its own
//! types here, and the same functions to call them with.

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use linux::*;
#[cfg(windows)]
pub use windows::*;
