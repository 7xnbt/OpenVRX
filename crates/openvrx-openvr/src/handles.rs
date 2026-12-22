//! The 64-bit numbers under which programs know things.
//!
//! Every kind has an upper half of its own, so that a handle of one kind
//! that is used for another, or a number that never was a handle, is noticed.
//! The lower half is the number the runtime uses, which is why the same
//! thing has the same handle in every program.

const OVERLAY: u64 = 0x4f56;
const CONTAINER: u64 = 0x4350;
const PATH: u64 = 0x5054;

fn make(kind: u64, number: u32) -> u64 {
    kind << 32 | u64::from(number)
}

fn number(kind: u64, handle: u64) -> Option<u32> {
    (handle >> 32 == kind).then_some(handle as u32)
}

/// The handle of an overlay (`VROverlayHandle_t`); 0 for none.
pub fn overlay(id: u32) -> u64 {
    if id == 0 {
        0
    } else {
        make(OVERLAY, id)
    }
}

/// The overlay with this handle.
pub fn overlay_id(handle: u64) -> Option<u32> {
    number(OVERLAY, handle).filter(|id| *id != 0)
}

/// The handle of a device's properties (`PropertyContainerHandle_t`).
pub fn container(device: u32) -> u64 {
    make(CONTAINER, device)
}

/// The device whose properties have this handle.
pub fn container_device(handle: u64) -> Option<u32> {
    number(CONTAINER, handle)
}

/// The handle of the path with this number, for [`crate::paths`].
pub(crate) fn path(index: u32) -> u64 {
    make(PATH, index)
}

/// The number of the path with this handle.
pub(crate) fn path_index(handle: u64) -> Option<u32> {
    number(PATH, handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_lead_back_to_what_they_are_for() {
        assert_eq!(overlay_id(overlay(7)), Some(7));
        assert_eq!(container_device(container(0)), Some(0));
        assert_eq!(path_index(path(0)), Some(0));
        assert_ne!(path(0), 0, "0 means no handle");
    }

    #[test]
    fn other_numbers_are_no_handles() {
        assert_eq!(overlay(0), 0);
        for wrong in [0, 7, u64::MAX, container(7), path(7), overlay(0)] {
            assert_eq!(overlay_id(wrong), None, "{wrong:#x}");
        }
        assert_eq!(container_device(overlay(7)), None);
    }
}
