//! Calculations with the bones of a hand.
//!
//! OpenVR's hand has 31 bones, each relative to the one before it: the root,
//! the wrist, four for the thumb, five for each finger, and then the last
//! bones of the fingers once more, relative to the root.

use glam::{Quat, Vec3};
use openvrx_core::components::{BoneTransform, BONE_COUNT};

/// All bones of a hand.
pub type Hand = [BoneTransform; BONE_COUNT];

/// The bone each one hangs on; -1 for none.
pub const PARENTS: [i32; BONE_COUNT] = {
    let mut parents = [0; BONE_COUNT];
    parents[0] = -1;
    let mut bone = 2;
    while bone <= 25 {
        // The first bones of the fingers hang on the wrist.
        parents[bone] = if bone == 2 || (bone > 5 && (bone - 6) % 5 == 0) { 1 } else { bone as i32 - 1 };
        bone += 1;
    }
    parents
};

const FINGERS: [&str; 5] = ["thumb", "index", "middle", "ring", "pinky"];

/// The name of a bone, as the models of hands that come with SteamVR have it.
pub fn bone_name(bone: usize, left: bool) -> Option<String> {
    let side = if left { 'l' } else { 'r' };
    Some(match bone {
        0 => "Root".to_owned(),
        1 => format!("wrist_{side}"),
        5 => format!("finger_thumb_{side}_end"),
        2..=4 => format!("finger_thumb_{}_{side}", bone - 2),
        6..=25 => {
            let finger = FINGERS[1 + (bone - 6) / 5];
            match (bone - 6) % 5 {
                0 => format!("finger_{finger}_meta_{side}"),
                4 => format!("finger_{finger}_{side}_end"),
                joint => format!("finger_{finger}_{}_{side}", joint - 1),
            }
        }
        26..=30 => format!("finger_{}_{side}_aux", FINGERS[bone - 26]),
        _ => return None,
    })
}

fn rotation(bone: &BoneTransform) -> Quat {
    let rotation = Quat::from_array(bone.rotation);
    if rotation.is_finite() && rotation.length_squared() > 1e-6 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// The bones relative to where the hand is instead of to each other.
pub fn to_model(bones: &Hand) -> Hand {
    let mut model = *bones;
    for bone in 1..BONE_COUNT {
        // Every bone comes after the one it hangs on.
        let parent = model[PARENTS[bone] as usize];
        let turned = rotation(&parent);
        let position = Vec3::from_array(parent.position) + turned * Vec3::from_array(bones[bone].position);
        model[bone] = BoneTransform { position: position.to_array(), rotation: (turned * rotation(&bones[bone])).to_array() };
    }
    model
}

/// How far fingers are closed and spread.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Summary {
    /// From the thumb to the little finger: 0 straight, 1 closed.
    pub curl: [f32; 5],
    /// Between one finger and the next: 0 together, 1 as far as it goes.
    pub splay: [f32; 4],
}

/// All joints of a finger together bend about this far in a fist, in radians.
const FIST: f32 = 4.0;
/// The same for the thumb.
const THUMB_FIST: f32 = 1.6;
/// Angle between fingers that are spread, in radians.
const SPREAD: f32 = 0.5;
/// The same between thumb and index finger.
const THUMB_SPREAD: f32 = 1.2;

/// Measure a hand.  The scale is this function's own: OpenVR only says that
/// the numbers go from 0 to 1.
pub fn summarize(bones: &Hand) -> Summary {
    let model = to_model(bones);
    let at = |bone: usize| Vec3::from_array(model[bone].position);
    let along = |bone: usize| (at(bone + 1) - at(bone)).normalize_or_zero();
    let angle = |a: Vec3, b: Vec3| if a == Vec3::ZERO || b == Vec3::ZERO { 0.0 } else { a.angle_between(b) };
    let mut summary = Summary::default();
    for (finger, curl) in summary.curl.iter_mut().enumerate() {
        let (first, last, fist) = if finger == 0 { (2, 4, THUMB_FIST) } else { (1 + 5 * finger, 4 + 5 * finger, FIST) };
        let bend: f32 = (first..last).map(|bone| angle(along(bone), along(bone + 1))).sum();
        *curl = (bend / fist).clamp(0.0, 1.0);
    }
    // The bone after the knuckle shows best where a finger points.
    let direction = |finger: usize| if finger == 0 { along(3) } else { along(2 + 5 * finger) };
    for (gap, splay) in summary.splay.iter_mut().enumerate() {
        let spread = if gap == 0 { THUMB_SPREAD } else { SPREAD };
        *splay = (angle(direction(gap), direction(gap + 1)) / spread).clamp(0.0, 1.0);
    }
    summary
}

/// What packed hands begin with: the name and the version of the format.
const MAGIC: [u8; 4] = *b"OVH1";
/// Bytes of a packed bone.
const PACKED_BONE: usize = 12;
/// Bytes of a packed hand.
pub const PACKED_SIZE: usize = MAGIC.len() + BONE_COUNT * PACKED_BONE;
/// Positions are kept in units of this many metres.
const STEP: f32 = 0.000_05;

/// Pack the bones for sending them to another PC, precisely enough for
/// drawing: positions to a twentieth of a millimetre.  SteamVR's own format
/// is not known, so hands packed here can only be read by OpenVRX.
pub fn pack(bones: &Hand) -> Vec<u8> {
    let mut packed = MAGIC.to_vec();
    for bone in bones {
        let turn = rotation(bone);
        // One number can be left out: the four squares make 1.
        let turn = if turn.w < 0.0 { -turn } else { turn };
        let places = bone.position.map(|metres| (metres / STEP).round() as i16);
        let turns = [turn.x, turn.y, turn.z].map(|part| (part * 32767.0).round() as i16);
        packed.extend(places.into_iter().chain(turns).flat_map(i16::to_le_bytes));
    }
    packed
}

/// Read what [`pack`] made.  `None` for anything else.
pub fn unpack(packed: &[u8]) -> Option<Hand> {
    let bytes = packed.strip_prefix(&MAGIC).filter(|bytes| bytes.len() >= BONE_COUNT * PACKED_BONE)?;
    let mut bones = [BoneTransform::default(); BONE_COUNT];
    for (bone, bytes) in bones.iter_mut().zip(bytes.chunks_exact(PACKED_BONE)) {
        let number = |i: usize| f32::from(i16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]));
        let [x, y, z] = [3, 4, 5].map(|i| number(i) / 32767.0);
        let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
        *bone = BoneTransform { position: [0, 1, 2].map(|i| number(i) * STEP), rotation: rotation_of([x, y, z, w]) };
    }
    Some(bones)
}

fn rotation_of(numbers: [f32; 4]) -> [f32; 4] {
    rotation(&BoneTransform { position: [0.0; 3], rotation: numbers }).to_array()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hand along +x whose joints all bend by `bend` about z.
    fn hand(bend: f32) -> Hand {
        let mut bones = [BoneTransform::default(); BONE_COUNT];
        for (number, bone) in bones.iter_mut().enumerate().take(26).skip(2) {
            let first = PARENTS[number] == 1;
            bone.position = if first { [0.02, 0.01 * number as f32, 0.0] } else { [0.03, 0.0, 0.0] };
            bone.rotation = Quat::from_rotation_z(if first { 0.0 } else { bend }).to_array();
        }
        bones
    }

    #[test]
    fn bones_hang_on_each_other() {
        assert_eq!(PARENTS[..12], [-1, 0, 1, 2, 3, 4, 1, 6, 7, 8, 9, 1]);
        assert_eq!((PARENTS[21], PARENTS[25], PARENTS[26], PARENTS[30]), (1, 24, 0, 0));
        let names = [0, 1, 2, 5, 6, 7, 10, 25, 26, 30, 31].map(|bone| bone_name(bone, true).unwrap_or_default());
        let expected = [
            "Root",
            "wrist_l",
            "finger_thumb_0_l",
            "finger_thumb_l_end",
            "finger_index_meta_l",
            "finger_index_0_l",
            "finger_index_l_end",
            "finger_pinky_l_end",
            "finger_thumb_l_aux",
            "finger_pinky_l_aux",
            "",
        ];
        assert_eq!(names, expected);
        let model = to_model(&hand(0.0));
        assert!((model[10].position[0] - 0.14).abs() < 1e-6, "four bones of 3 cm after one of 2 cm: {:?}", model[10]);
        // A quarter turn at the first joint turns all that follow.
        let mut bent = hand(0.0);
        bent[7].rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array();
        let model = to_model(&bent);
        assert!((model[10].position[0] - 0.05).abs() < 1e-6 && (model[10].position[1] - 0.15).abs() < 1e-6, "{:?}", model[10]);
    }

    #[test]
    fn a_fist_is_closed_and_a_flat_hand_is_not() {
        let flat = summarize(&hand(0.0));
        assert!(flat.curl.iter().chain(&flat.splay).all(|number| *number < 0.01), "{flat:?}");
        let fist = summarize(&hand(1.4));
        assert!(fist.curl.iter().all(|curl| *curl > 0.9), "{fist:?}");
        let half = summarize(&hand(0.6));
        assert!(half.curl.iter().all(|curl| (0.3..0.8).contains(curl)), "{half:?}");
    }

    #[test]
    fn packed_hands_stay_the_same() {
        let bones = hand(0.7);
        let packed = pack(&bones);
        assert_eq!(packed.len(), PACKED_SIZE);
        for (bone, again) in bones.iter().zip(unpack(&packed).unwrap()) {
            assert!(Vec3::from(bone.position).abs_diff_eq(Vec3::from(again.position), 1e-4));
            assert!(rotation(bone).angle_between(rotation(&again)) < 2e-3);
        }
        assert_eq!((unpack(&packed[..200]), unpack(b"something else")), (None, None));
    }
}
