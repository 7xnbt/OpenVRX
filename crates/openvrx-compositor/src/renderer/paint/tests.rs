//! Pixel tests: pictures written by hand, drawn and read back.
//!
//! They run on Microsoft's software renderer, whose results are exact and the
//! same everywhere, and some of them once more on the first real graphics
//! card.

pub mod bench;
pub mod brake;
mod layers;
mod places;
mod scenes;
mod walls;
