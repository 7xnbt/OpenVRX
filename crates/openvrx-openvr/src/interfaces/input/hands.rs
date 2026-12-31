//! Hands with fingers.

use std::ffi::{c_char, c_void};

use openvrx_client::Inputs;
use openvrx_core::components::BONE_COUNT;
use openvrx_input::skeleton::{self, Hand};
use openvrx_input::{ActionKind, Reading, SkeletonSource};

use super::{action_of, answer, devices, origin_handle, with_actions, write_name, InputError};
use crate::abi::{In, Out};
use crate::program::Program;
use crate::types::input::{Bone, SkeletalAction, SkeletalActionUntil4, SkeletalSummary};

/// `EVRSkeletalTransformSpace`: relative to the hand instead of to the bone
/// before.
const SPACE_MODEL: i32 = 0;
const SPACE_PARENT: i32 = 1;
/// `EVRSkeletalMotionRange`: the fingers go as far as the controller in the
/// hand lets them.  The other one closes the hand altogether.
const WITH_CONTROLLER: i32 = 0;
const WITHOUT_CONTROLLER: i32 = 1;
/// `EVRSummaryType`: from the device instead of from the bones.
const FROM_DEVICE: i32 = 1;

/// What a skeleton action is bound to, if there are bones.
fn source(program: &Program, action: u64) -> Result<Option<(SkeletonSource, u64)>, InputError> {
    with_actions(program, |actions| {
        let action = action_of(actions, action, |kind| kind == ActionKind::Skeleton)?;
        let Some(source) = actions.engine.skeletal(action) else { return Ok(None) };
        let readings = devices::readings(program, source.device, source.component + 1);
        let has_bones = readings.get(source.component).is_some_and(|reading| reading.active);
        Ok(has_bones.then(|| (source, origin_handle(actions, Some(source.origin)))))
    })
}

/// The bones of an action's hand, each relative to the one before.
fn bones(program: &Program, action: u64, range: i32) -> Result<Hand, InputError> {
    if !matches!(range, WITH_CONTROLLER | WITHOUT_CONTROLLER) {
        return Err(InputError::INVALID_PARAM);
    }
    let (source, _) = source(program, action)?.ok_or(InputError::NO_DATA)?;
    let device = program.link().block().devices.get(source.device as usize).ok_or(InputError::NO_DATA)?;
    Ok(device.hands[usize::from(range == WITH_CONTROLLER)].load().0)
}

/// Write bones the way the program wants them.
fn write_bones(bones: &Hand, space: i32, out: &Out<Bone>, count: u32) -> Result<(), InputError> {
    if !out.is_wanted() {
        return Err(InputError::INVALID_PARAM);
    }
    if count as usize != BONE_COUNT {
        return Err(InputError::INVALID_BONE_COUNT);
    }
    let bones = match space {
        SPACE_MODEL => skeleton::to_model(bones),
        SPACE_PARENT => *bones,
        _ => return Err(InputError::INVALID_PARAM),
    };
    out.write_all(bones.into_iter().map(Bone::from), count as usize);
    Ok(())
}

pub fn get_skeletal_action_data(program: &Program, action: u64, out: Out<SkeletalAction>, size: u32) -> InputError {
    if !out.is_wanted() || size as usize != size_of::<SkeletalAction>() {
        return InputError::INVALID_PARAM;
    }
    answer(source(program, action).map(|source| {
        out.write(SkeletalAction { active: source.is_some(), origin: source.map_or(0, |(_, origin)| origin) });
    }))
}

pub fn get_skeletal_action_data_until_4(
    program: &Program,
    action: u64,
    out: Out<SkeletalActionUntil4>,
    size: u32,
    _restrict: u64,
) -> InputError {
    if !out.is_wanted() || size as usize != size_of::<SkeletalActionUntil4>() {
        return InputError::INVALID_PARAM;
    }
    answer(source(program, action).map(|source| {
        let bones = if source.is_some() { BONE_COUNT as u32 } else { 0 };
        out.write(SkeletalActionUntil4 { active: source.is_some(), origin: source.map_or(0, |(_, origin)| origin), bones });
    }))
}

/// The answer when no hand is behind an action.  SteamVR has another one
/// here for programs without actions.
fn needs_skeleton(program: &Program, action: u64) -> Result<(), InputError> {
    match source(program, action) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(InputError::INVALID_SKELETON),
        Err(InputError::NO_DATA) => Err(InputError::INVALID_HANDLE),
        Err(error) => Err(error),
    }
}

pub fn get_bone_count(program: &Program, action: u64, count: Out<u32>) -> InputError {
    answer(needs_skeleton(program, action).map(|()| count.write(BONE_COUNT as u32)))
}

pub fn get_bone_hierarchy(program: &Program, action: u64, parents: Out<i32>, count: u32) -> InputError {
    answer(needs_skeleton(program, action).and_then(|()| {
        if count as usize != BONE_COUNT {
            return Err(InputError::INVALID_BONE_COUNT);
        }
        parents.write_all(skeleton::PARENTS, BONE_COUNT);
        Ok(())
    }))
}

pub fn get_bone_name(program: &Program, action: u64, bone: i32, name: Out<c_char>, room: u32) -> InputError {
    answer(needs_skeleton(program, action).and_then(|()| {
        let left = with_actions(program, |actions| {
            let action = action_of(actions, action, |kind| kind == ActionKind::Skeleton)?;
            Ok(actions.engine.manifest().actions[action].skeleton.as_deref() != Some("/skeleton/hand/right"))
        })?;
        let text = usize::try_from(bone).ok().and_then(|bone| skeleton::bone_name(bone, left));
        write_name(&name, &text.ok_or(InputError::INVALID_BONE_INDEX)?, room)
    }))
}

/// The poses to compare a hand with are in SteamVR's own files, and OpenVRX
/// has none of its own.
pub fn get_skeletal_reference_transforms(program: &Program, action: u64, _space: i32, _pose: i32, _out: Out<Bone>, count: u32) -> InputError {
    let problem = if count as usize == BONE_COUNT { InputError::MISSING_SKELETON_DATA } else { InputError::INVALID_BONE_COUNT };
    answer(needs_skeleton(program, action).and(Err(problem)))
}

/// The runtime doesn't pass on what the driver says about this.  The Index
/// controllers are known to feel each finger (`Partial`); for the others the
/// least is promised (`Estimated`).
pub fn get_skeletal_tracking_level(program: &Program, action: u64, level: Out<i32>) -> InputError {
    answer(source(program, action).and_then(|found| {
        let (source, _) = found.ok_or(InputError::NO_DATA)?;
        let feels_fingers = program.link().device(source.device).is_some_and(|detail| devices::controller_type(&detail).starts_with("knuckles"));
        level.write(i32::from(feels_fingers));
        Ok(())
    }))
}

pub fn get_skeletal_bone_data(program: &Program, action: u64, space: i32, range: i32, out: Out<Bone>, count: u32) -> InputError {
    answer(bones(program, action, range).and_then(|bones| write_bones(&bones, space, &out, count)))
}

#[allow(clippy::too_many_arguments, reason = "the method has them")]
pub fn get_skeletal_bone_data_until_4(
    program: &Program,
    action: u64,
    space: i32,
    range: i32,
    out: Out<Bone>,
    count: u32,
    _restrict: u64,
) -> InputError {
    get_skeletal_bone_data(program, action, space, range, out, count)
}

/// How far each finger is bent, if the controller feels it.  That is what the
/// hand looks like, so it goes on when the dashboard uses a button.
fn felt(program: &Program, device: u32) -> Option<[f32; 5]> {
    let detail = program.link().device(device)?;
    let block = program.link().block().devices.get(device as usize)?;
    let readings = devices::read_all(Inputs::whole(block), detail.components.len());
    let finger = |name: &str| {
        let path = format!("/input/finger/{name}");
        let index = detail.components.iter().position(|component| component.path == path)?;
        readings.get(index).filter(|reading: &&Reading| reading.active).map(|reading| reading.value.clamp(0.0, 1.0))
    };
    let [index, middle, ring, pinky] = ["index", "middle", "ring", "pinky"].map(finger);
    // No controller feels the thumb itself.
    Some([0.0, index?, middle?, ring?, pinky?])
}

pub fn get_skeletal_summary_data(program: &Program, action: u64, kind: i32, out: Out<SkeletalSummary>) -> InputError {
    answer(bones(program, action, WITHOUT_CONTROLLER).and_then(|bones| {
        if !out.is_wanted() {
            return Err(InputError::INVALID_PARAM);
        }
        let mut summary = skeleton::summarize(&bones);
        if kind == FROM_DEVICE {
            let device = source(program, action)?.map(|(source, _)| source.device);
            if let Some(felt) = device.and_then(|device| felt(program, device)) {
                summary.curl[1..].copy_from_slice(&felt[1..]);
            }
        }
        out.write(SkeletalSummary { curl: summary.curl, splay: summary.splay });
        Ok(())
    }))
}

pub fn get_skeletal_summary_data_until_5(program: &Program, action: u64, out: Out<SkeletalSummary>) -> InputError {
    get_skeletal_summary_data(program, action, 0, out)
}

pub fn get_skeletal_bone_data_compressed(
    program: &Program,
    action: u64,
    range: i32,
    out: *mut c_void,
    room: u32,
    needed: Out<u32>,
) -> InputError {
    answer(bones(program, action, range).and_then(|bones| {
        needed.write(skeleton::PACKED_SIZE as u32);
        if out.is_null() || (room as usize) < skeleton::PACKED_SIZE {
            return Err(InputError::BUFFER_TOO_SMALL);
        }
        // SAFETY: the program has room for `room` bytes there, which is
        // enough for all of them.
        let out = unsafe { Out::new(out.cast::<u8>()) };
        out.write_all(skeleton::pack(&bones), room as usize);
        Ok(())
    }))
}

#[allow(clippy::too_many_arguments, reason = "the method has them")]
pub fn get_skeletal_bone_data_compressed_until_4(
    program: &Program,
    action: u64,
    _space: i32,
    range: i32,
    out: *mut c_void,
    room: u32,
    needed: Out<u32>,
    _restrict: u64,
) -> InputError {
    get_skeletal_bone_data_compressed(program, action, range, out, room, needed)
}

fn unpack(packed: &In<u8>, size: u32) -> Result<Hand, InputError> {
    if packed.address().is_null() {
        return Err(InputError::INVALID_PARAM);
    }
    // More than this can't belong to a hand, whatever the program says.
    let bytes = packed.read_all((size as usize).min(skeleton::PACKED_SIZE));
    skeleton::unpack(&bytes).ok_or(InputError::INVALID_COMPRESSED_DATA)
}

pub fn decompress_skeletal_bone_data(_: &Program, packed: In<u8>, size: u32, space: i32, out: Out<Bone>, count: u32) -> InputError {
    answer(unpack(&packed, size).and_then(|bones| write_bones(&bones, space, &out, count)))
}

/// Once the bones were packed in the space they were wanted in, and this
/// says which one it was.  Here it is always the same one.
pub fn decompress_skeletal_bone_data_until_4(
    _: &Program,
    packed: In<u8>,
    size: u32,
    space: Out<i32>,
    out: Out<Bone>,
    count: u32,
) -> InputError {
    answer(unpack(&packed, size).and_then(|bones| {
        space.write(SPACE_PARENT);
        write_bones(&bones, SPACE_PARENT, &out, count)
    }))
}
