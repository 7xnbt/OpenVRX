//! What is the same whatever draws.

use openvrx_ipc::formats::{self, Format};
use openvrx_ipc::session::{AppErrorCode, SwapchainRequest, USAGE_ALL_MIPS};

use crate::api::ApiError;

/// Largest texture side: a Direct3D 11 limit, which other systems keep to.
const MAX_SIZE: u32 = 16384;
/// Most array slices a program may ask for; two eyes need two.
const MAX_SLICES: u32 = 8;
/// Most images a program may ask for.
const MAX_IMAGES: u32 = 8;

/// Who made a graphics card, by its PCI vendor number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    /// NVIDIA.
    Nvidia,
    /// AMD, ATI's cards included.
    Amd,
    /// Intel.
    Intel,
    /// Anybody else, Microsoft's software renderer included.
    Other(u32),
}

impl Vendor {
    /// The maker with this PCI vendor number.
    pub fn from_pci(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            // ATI's number, which AMD's cards carry, and AMD's own.
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            other => Self::Other(other),
        }
    }

    /// Its name, for the user.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
            Self::Intel => "Intel",
            Self::Other(_) => "another maker",
        }
    }
}

/// Whether a fence reached a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceState {
    /// The work is done.
    Reached,
    /// Not yet.
    Pending,
    /// The program that signals the fence died; nothing it left unfinished
    /// will ever be.
    Lost,
}

/// What a program asks for, if it makes sense: the format of the textures, and
/// how many mip levels they get.
pub(super) fn checked(request: &SwapchainRequest) -> Result<(&'static Format, u32), ApiError> {
    let invalid = |message: String| ApiError::new(AppErrorCode::Invalid, message);
    let format = formats::find(request.format)
        .ok_or_else(|| ApiError::new(AppErrorCode::UnsupportedFormat, format!("textures of format {} can't be shared", request.format)))?;
    if !(1..=MAX_SIZE).contains(&request.width) || !(1..=MAX_SIZE).contains(&request.height) {
        return Err(invalid(format!("textures of {}x{} pixels", request.width, request.height)));
    }
    let most_mips = 32 - request.width.max(request.height).leading_zeros();
    if !(1..=MAX_SLICES).contains(&request.array_size)
        || !(1..=most_mips).contains(&request.mip_count)
        || !(1..=MAX_IMAGES).contains(&request.images)
    {
        return Err(invalid(format!("{} images with {} slices and {} mip levels", request.images, request.array_size, request.mip_count)));
    }
    Ok((format, if request.usage & USAGE_ALL_MIPS != 0 { most_mips } else { request.mip_count }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_known_by_their_numbers() {
        assert_eq!([0x10DE, 0x1002, 0x1022, 0x8086].map(Vendor::from_pci), [Vendor::Nvidia, Vendor::Amd, Vendor::Amd, Vendor::Intel]);
        assert_eq!(Vendor::from_pci(0x1414), Vendor::Other(0x1414));
    }
}
