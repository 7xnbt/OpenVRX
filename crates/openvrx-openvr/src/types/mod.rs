//! OpenVR's structures, the way programs have them in memory.
//!
//! Only those that more than one interface uses are here; the others are
//! next to the methods that use them.  Names of fields follow what they mean
//! rather than the headers; the layouts are checked against what the headers
//! give with Visual C++ (64 bit), and on Linux against what they give there:
//! a few structures are packed more tightly, and have been since the first
//! Linux version.

mod event;
pub mod input;
pub mod overlay;
mod pose;
mod texture;

use glam::Vec3;
use openvrx_ipc::shared::Placement;

use crate::abi::{Argument, StructAnswer};

pub use event::{ControllerAxis, ControllerState, Event};
pub use pose::{attached, TrackedPose};
pub use texture::{color_space, kind as texture_kind, DepthInfo, Direct3D12Texture, MotionInfo, Texture, TextureBounds, VulkanTexture, VulkanTextureArray};

/// Refuse to compile when a structure has another size than in OpenVR's
/// headers.
macro_rules! layouts {
    ($($type:ty = $size:expr),* $(,)?) => {$(
        const _: () = assert!(size_of::<$type>() == $size, concat!(stringify!($type), " has the wrong size"));
    )*};
}
pub(crate) use layouts;

/// No device (`k_unTrackedDeviceIndexInvalid`).
pub const NO_DEVICE: u32 = u32::MAX;
/// `k_unMaxTrackedDeviceCount`.
pub const DEVICE_COUNT: u32 = openvrx_ipc::shared::MAX_DEVICES as u32;

/// `ETrackedDeviceClass`.
pub mod class {
    /// No device.
    pub const NONE: i32 = 0;
    /// A headset.
    pub const HEADSET: i32 = 1;
    /// A controller.
    pub const CONTROLLER: i32 = 2;
    /// A tracker.
    pub const TRACKER: i32 = 3;
    /// A base station or camera.
    pub const REFERENCE: i32 = 4;
}

/// `ETrackedControllerRole`.
pub mod role {
    /// None, or any.
    pub const NONE: i32 = 0;
    /// Left hand.
    pub const LEFT_HAND: i32 = 1;
    /// Right hand.
    pub const RIGHT_HAND: i32 = 2;
}

/// Two floats (`HmdVector2_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector2(pub [f32; 2]);

// SAFETY: a structure of eight bytes is passed in one integer register.
#[cfg(windows)]
unsafe impl Argument for Vector2 {
    type Raw = u64;
    unsafe fn from_raw(raw: u64) -> Self {
        Self([f32::from_bits(raw as u32), f32::from_bits((raw >> 32) as u32)])
    }
}

/// Three floats (`HmdVector3_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector3(pub [f32; 3]);

impl From<Vec3> for Vector3 {
    fn from(v: Vec3) -> Self {
        Self(v.to_array())
    }
}

impl From<Vector3> for Vec3 {
    fn from(v: Vector3) -> Self {
        Self::from_array(v.0)
    }
}

/// Four floats (`HmdVector4_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector4(pub [f32; 4]);

/// A colour with opacity (`HmdColor_t`), not multiplied with each other.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Color(pub [f32; 4]);

impl StructAnswer for Color {
    fn failed() -> Self {
        Self::default()
    }
}

/// The upper left and the lower right corner (`HmdRect2_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect2(pub [Vector2; 2]);

/// The corners of a flat shape (`HmdQuad_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Quad(pub [Vector3; 4]);

#[cfg(windows)]
macro_rules! passed_by_address {
    ($($type:ty),*) => {$(
        // SAFETY: the calling convention passes structures of more than
        // eight bytes as the address of a copy.
        unsafe impl Argument for $type {
            type Raw = *const Self;
            unsafe fn from_raw(raw: *const Self) -> Self {
                if raw.is_null() {
                    return Self::default();
                }
                // SAFETY: the caller made the copy.
                unsafe { raw.read_unaligned() }
            }
        }
    )*};
}
#[cfg(windows)]
passed_by_address!(Color, Rect2);

/// On Linux a structure of up to 16 bytes is passed in registers chosen by the
/// types of its fields.  The compiler does that for `repr(C)` structures.
#[cfg(not(windows))]
macro_rules! passed_in_registers {
    ($($type:ty),*) => {$(
        const _: () = assert!(size_of::<$type>() <= 16);
        // SAFETY: it is the structure of the header.
        unsafe impl Argument for $type {
            type Raw = Self;
            unsafe fn from_raw(raw: Self) -> Self {
                raw
            }
        }
    )*};
}
#[cfg(not(windows))]
passed_in_registers!(Vector2, Color, Rect2);

/// The upper three rows of a matrix (`HmdMatrix34_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix34(pub [[f32; 4]; 3]);

impl Matrix34 {
    /// Changes nothing.
    pub const IDENTITY: Self = Self([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);

    /// The position in it.
    pub fn position(&self) -> Vec3 {
        Vec3::new(self.0[0][3], self.0[1][3], self.0[2][3])
    }

    /// Both one after the other: what `other` says, seen from here.  Works
    /// with any numbers, not only with rotations.
    pub fn times(&self, other: &Self) -> Self {
        let mut product = *self;
        for (row, left) in product.0.iter_mut().zip(&self.0) {
            for (column, value) in row.iter_mut().enumerate() {
                *value = (0..3).map(|i| left[i] * other.0[i][column]).sum::<f32>() + if column == 3 { left[3] } else { 0.0 };
            }
        }
        product
    }

    /// As a position and a rotation; `None` when there are numbers in it that
    /// aren't any.  Scale and shear are dropped.
    pub fn placement(&self) -> Option<Placement> {
        self.0.iter().flatten().all(|v| v.is_finite()).then(|| Placement::from_rows(&self.0))
    }
}

impl Default for Matrix34 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl From<Placement> for Matrix34 {
    fn from(placement: Placement) -> Self {
        Self(placement.rows())
    }
}

impl StructAnswer for Matrix34 {
    fn failed() -> Self {
        Self::IDENTITY
    }
}

/// A whole matrix, row by row (`HmdMatrix44_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix44(pub [[f32; 4]; 4]);

impl From<glam::Mat4> for Matrix44 {
    fn from(matrix: glam::Mat4) -> Self {
        Self(matrix.transpose().to_cols_array_2d())
    }
}

impl From<Matrix44> for glam::Mat4 {
    fn from(matrix: Matrix44) -> Self {
        Self::from_cols_array_2d(&matrix.0).transpose()
    }
}

impl StructAnswer for Matrix44 {
    fn failed() -> Self {
        Self::from(glam::Mat4::IDENTITY)
    }
}

layouts! {
    Vector2 = 8,
    Vector3 = 12,
    Vector4 = 16,
    Color = 16,
    Rect2 = 16,
    Quad = 48,
    Matrix34 = 48,
    Matrix44 = 64,
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Quat};

    use super::*;

    #[test]
    fn matrices_are_row_by_row_with_the_position_last() {
        let placement = Placement::new(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let matrix = Matrix34::from(placement);
        assert_eq!([matrix.0[0][3], matrix.0[1][3], matrix.0[2][3]], [1.0, 2.0, 3.0]);
        // A quarter turn to the left: what was ahead (-z) is at -x.
        let ahead: Vec<f32> = matrix.0.iter().map(|row| -row[2]).collect();
        assert!((ahead[0] + 1.0).abs() < 1e-6 && ahead[1].abs() < 1e-6 && ahead[2].abs() < 1e-6, "{ahead:?}");
        let back = matrix.placement().unwrap();
        assert!(back.rotation().angle_between(placement.rotation()) < 1e-3 && back.position == placement.position);

        let projection = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0);
        let rows = Matrix44::from(projection);
        assert_eq!(rows.0[3], [0.0, 0.0, -1.0, 0.0]);
        assert_eq!(Mat4::from(rows), projection);
    }

    #[test]
    fn matrices_that_are_no_poses_are_noticed() {
        let mut matrix = Matrix34::IDENTITY;
        matrix.0[1][2] = f32::NAN;
        assert_eq!(matrix.placement(), None);
        assert_eq!(Matrix34::IDENTITY.placement(), Some(Placement::default()));
    }

    #[cfg(windows)]
    #[test]
    fn two_floats_come_in_one_register() {
        let raw = u64::from(0.25f32.to_bits()) | u64::from((-2.0f32).to_bits()) << 32;
        // SAFETY: that is how the calling convention passes it.
        assert_eq!(unsafe { Vector2::from_raw(raw) }, Vector2([0.25, -2.0]));
    }
}
