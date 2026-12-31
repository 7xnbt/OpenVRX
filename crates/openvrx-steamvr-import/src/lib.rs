//! What SteamVR has on this PC that OpenVRX can take over: the play areas
//! with their boundary ([`boundary`]) and the controller bindings that the
//! user chose or made ([`bindings`]).
//!
//! Files of SteamVR and Steam are only ever read, and nothing here writes
//! any file at all: whoever uses this gets a room or the text of a binding
//! and keeps it in OpenVRX's own folder.  SteamVR needn't run.

pub mod bindings;
pub mod boundary;
mod files;
mod names;
mod places;
#[cfg(test)]
mod testing;
mod vpk;
mod workshop;

pub use places::Places;
