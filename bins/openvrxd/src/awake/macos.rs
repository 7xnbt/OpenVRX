//! Only a real headset keeps the PC on, and macOS has no drivers for one.

/// Nothing is ever asked for.
#[derive(Default)]
pub struct Awake;

impl Awake {
    /// Nothing to do.
    pub fn set(&mut self, _on: bool) {}
}
