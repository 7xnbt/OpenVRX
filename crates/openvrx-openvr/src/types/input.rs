//! Structures of `IVRInput`.

use openvrx_core::components::BoneTransform;

use super::{layouts, TrackedPose, Vector3};

/// A set of actions that is to be used (`VRActiveActionSet_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ActiveActionSet {
    /// The set.
    pub set: u64,
    /// Only with this device; 0 for all.
    pub restrict: u64,
    /// The set for all other devices then.
    pub secondary: u64,
    /// Unused.
    pub padding: u32,
    /// Which set gets an input that several want.  Older programs don't have
    /// it.
    pub priority: i32,
}

/// `InputDigitalActionData_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DigitalAction {
    /// Something could do it.
    pub active: bool,
    /// What did it.
    pub origin: u64,
    /// Yes or no.
    pub state: bool,
    /// It is new.
    pub changed: bool,
    /// When it changed, in seconds from now: 0 or less.
    pub time: f32,
}

/// `InputAnalogActionData_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AnalogAction {
    /// Something could do it.
    pub active: bool,
    /// What does it.
    pub origin: u64,
    /// The numbers.
    pub value: Vector3,
    /// How much they changed.
    pub delta: Vector3,
    /// When they changed, in seconds from now: 0 or less.
    pub time: f32,
}

/// `InputPoseActionData_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseAction {
    /// There is something with this pose.
    pub active: bool,
    /// What it is.
    pub origin: u64,
    /// The pose.
    pub pose: TrackedPose,
}

/// `InputSkeletalActionData_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkeletalAction {
    /// There is a hand.
    pub active: bool,
    /// Where it comes from.
    pub origin: u64,
}

/// The same in the fourth version of `IVRInput`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkeletalActionUntil4 {
    /// There is a hand.
    pub active: bool,
    /// Where it comes from.
    pub origin: u64,
    /// How many bones it has.
    pub bones: u32,
}

/// A bone (`VRBoneTransform_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bone {
    /// Where it is; the last number is 1.
    pub position: [f32; 4],
    /// Its rotation, with the real part first.
    pub orientation: [f32; 4],
}

impl From<BoneTransform> for Bone {
    fn from(bone: BoneTransform) -> Self {
        let ([px, py, pz], [x, y, z, w]) = (bone.position, bone.rotation);
        Self { position: [px, py, pz, 1.0], orientation: [w, x, y, z] }
    }
}

/// `VRSkeletalSummaryData_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkeletalSummary {
    /// From the thumb to the little finger: 0 straight, 1 closed.
    pub curl: [f32; 5],
    /// Between two fingers: 0 together, 1 spread.
    pub splay: [f32; 4],
}

/// `VREyeTrackingData_t`, as large as in the twelfth version.  Nobody knows
/// what the end of it means.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EyeTracking {
    /// There is something that follows the eyes.
    pub active: bool,
    /// It can be used.
    pub valid: bool,
    /// The eyes are seen.
    pub tracked: bool,
    /// Where the eyes are.
    pub origin: Vector3,
    /// What they look at.
    pub target: Vector3,
    /// Unknown.
    pub rest: Vector3,
}

/// The device behind an origin (`InputOriginInfo_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputOrigin {
    /// Its path, such as `/user/hand/left`.
    pub place: u64,
    /// Its number.
    pub device: u32,
    /// The part of its model, as text with a zero at the end.
    pub part: [u8; 128],
}

/// How an action is bound (`InputBindingInfo_t`): texts with a zero at the
/// end.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputBinding {
    /// The device, such as `/user/hand/left`.
    pub place: [u8; 128],
    /// The part of it, such as `/input/trigger`.
    pub part: [u8; 128],
    /// How it is used, such as `trigger`.
    pub mode: [u8; 128],
    /// What has to be done, such as `pull`.
    pub slot: [u8; 128],
    /// What the part is, such as `trigger`.
    pub source_type: [u8; 32],
}

/// Text in an array, cut off if it has to be.
pub fn fixed<const N: usize>(text: &str) -> [u8; N] {
    let mut bytes = [0; N];
    let mut length = text.len().min(N - 1);
    while !text.is_char_boundary(length) {
        length -= 1;
    }
    bytes[..length].copy_from_slice(&text.as_bytes()[..length]);
    bytes
}

/// The text in an array.
pub fn unfixed(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

layouts! {
    ActiveActionSet = 32,
    DigitalAction = 24,
    AnalogAction = 48,
    PoseAction = 96,
    SkeletalAction = 16,
    SkeletalActionUntil4 = 24,
    Bone = 32,
    SkeletalSummary = 36,
    EyeTracking = 40,
    InputOrigin = 144,
    InputBinding = 544,
}

const _: () = assert!(std::mem::offset_of!(DigitalAction, changed) == 17 && std::mem::offset_of!(DigitalAction, time) == 20);
const _: () = assert!(std::mem::offset_of!(AnalogAction, value) == 16 && std::mem::offset_of!(AnalogAction, time) == 40);
const _: () = assert!(std::mem::offset_of!(PoseAction, pose) == 16 && std::mem::offset_of!(InputOrigin, part) == 12);
const _: () = assert!(std::mem::offset_of!(EyeTracking, origin) == 4 && std::mem::offset_of!(EyeTracking, target) == 16);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_off_between_characters() {
        assert_eq!(fixed::<4>("abcdef"), *b"abc\0");
        assert_eq!(fixed::<4>("abä"), *b"ab\0\0");
        assert_eq!((unfixed(b"ab\0cd"), unfixed(b"ab")), ("ab".to_owned(), "ab".to_owned()));
    }
}
