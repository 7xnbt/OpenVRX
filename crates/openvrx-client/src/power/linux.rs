//! Nothing holds a game back on Linux while it uses VR.
//!
//! Windows gives a program whose window is behind others or minimised a coarse
//! timer and a lower speed, and has to be told not to.  The Linux kernel doesn't
//! know about windows: how exactly a program is woken and how fast it runs is
//! the same wherever its window is.  So there is nothing to ask for.

/// Does nothing on Linux: programs keep their speed anyway.
pub fn keep_full_speed() {}
