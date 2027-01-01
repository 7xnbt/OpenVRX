//! Formats: the runtime's protocol names them with their `DXGI_FORMAT` numbers
//! on every system, and Vulkan has its own.

use ash::vk;

/// `DXGI_FORMAT` and what Vulkan calls it.  A typeless one stands for the plain
/// member of its family: a Vulkan image has no typeless format, but other views
/// if it was made with `MUTABLE_FORMAT`.
const TABLE: &[(u32, vk::Format)] = &[
    (2, vk::Format::R32G32B32A32_SFLOAT),
    (10, vk::Format::R16G16B16A16_SFLOAT),
    (11, vk::Format::R16G16B16A16_UNORM),
    (16, vk::Format::R32G32_SFLOAT),
    (24, vk::Format::A2B10G10R10_UNORM_PACK32),
    (26, vk::Format::B10G11R11_UFLOAT_PACK32),
    (28, vk::Format::R8G8B8A8_UNORM),
    (29, vk::Format::R8G8B8A8_SRGB),
    (34, vk::Format::R16G16_SFLOAT),
    (37, vk::Format::R16G16_SNORM),
    (40, vk::Format::D32_SFLOAT),
    (41, vk::Format::R32_SFLOAT),
    (45, vk::Format::D24_UNORM_S8_UINT),
    (49, vk::Format::R8G8_UNORM),
    (54, vk::Format::R16_SFLOAT),
    (55, vk::Format::D16_UNORM),
    (56, vk::Format::R16_UNORM),
    (61, vk::Format::R8_UNORM),
    (87, vk::Format::B8G8R8A8_UNORM),
    (91, vk::Format::B8G8R8A8_SRGB),
];

/// The typeless `DXGI_FORMAT`s, and the one of [`TABLE`] an image of theirs is
/// made in.
const TYPELESS: &[(u32, u32)] = &[(9, 10), (23, 24), (27, 28), (39, 40), (53, 55), (90, 87)];

/// The format of an image or a view with this `DXGI_FORMAT`.
pub fn from_dxgi(format: u32) -> Option<vk::Format> {
    let format = TYPELESS.iter().find(|(typeless, _)| *typeless == format).map_or(format, |(_, typed)| *typed);
    TABLE.iter().find(|(dxgi, _)| *dxgi == format).map(|(_, vulkan)| *vulkan)
}

/// The `DXGI_FORMAT` of a Vulkan format.
pub fn to_dxgi(format: vk::Format) -> Option<u32> {
    TABLE.iter().find(|(_, vulkan)| *vulkan == format).map(|(dxgi, _)| *dxgi)
}

/// Bytes of a pixel.  `None` for formats nobody here copies to or from memory.
pub fn bytes(format: vk::Format) -> Option<u32> {
    Some(match format {
        vk::Format::R32G32B32A32_SFLOAT => 16,
        vk::Format::R16G16B16A16_SFLOAT | vk::Format::R16G16B16A16_UNORM | vk::Format::R32G32_SFLOAT => 8,
        vk::Format::R8G8B8A8_UNORM
        | vk::Format::R8G8B8A8_SRGB
        | vk::Format::B8G8R8A8_UNORM
        | vk::Format::B8G8R8A8_SRGB
        | vk::Format::A2B10G10R10_UNORM_PACK32
        | vk::Format::A2R10G10B10_UNORM_PACK32
        | vk::Format::B10G11R11_UFLOAT_PACK32
        | vk::Format::R16G16_SFLOAT
        | vk::Format::R16G16_SNORM
        | vk::Format::R32_SFLOAT
        | vk::Format::D32_SFLOAT => 4,
        vk::Format::R8G8_UNORM | vk::Format::R16_SFLOAT | vk::Format::R16_UNORM | vk::Format::D16_UNORM => 2,
        vk::Format::R8_UNORM => 1,
        _ => return None,
    })
}

/// Whether an image of this format holds distances.
pub fn is_depth(format: vk::Format) -> bool {
    aspects(format).contains(vk::ImageAspectFlags::DEPTH)
}

/// What a pixel of this format consists of.
pub fn aspects(format: vk::Format) -> vk::ImageAspectFlags {
    match format {
        vk::Format::D16_UNORM | vk::Format::D32_SFLOAT | vk::Format::X8_D24_UNORM_PACK32 => vk::ImageAspectFlags::DEPTH,
        vk::Format::D24_UNORM_S8_UINT | vk::Format::D32_SFLOAT_S8_UINT | vk::Format::D16_UNORM_S8_UINT => {
            vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
        }
        _ => vk::ImageAspectFlags::COLOR,
    }
}

/// The format that has the same numbers and doesn't decode or encode them.
pub fn plain(format: vk::Format) -> vk::Format {
    match format {
        vk::Format::R8G8B8A8_SRGB => vk::Format::R8G8B8A8_UNORM,
        vk::Format::B8G8R8A8_SRGB => vk::Format::B8G8R8A8_UNORM,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_found_both_ways() {
        for (dxgi, vulkan) in TABLE {
            assert_eq!((from_dxgi(*dxgi), to_dxgi(*vulkan)), (Some(*vulkan), Some(*dxgi)));
        }
        for (typeless, typed) in TYPELESS {
            assert_eq!(from_dxgi(*typeless), from_dxgi(*typed));
            assert!(from_dxgi(*typed).is_some());
        }
        assert_eq!((from_dxgi(0), from_dxgi(98)), (None, None));
    }

    /// Everything programs may ask for has a format here, of the same size.
    #[cfg(target_os = "linux")]
    #[test]
    fn everything_of_the_protocol_is_known() {
        for format in &openvrx_ipc::formats::FORMATS {
            let (image, view) = (from_dxgi(format.texture).unwrap(), from_dxgi(format.format).unwrap());
            assert_eq!((bytes(image), bytes(view)), (Some(format.bytes), Some(format.bytes)), "{format:?}");
            assert_eq!((is_depth(image), is_depth(view)), (format.depth, format.depth), "{format:?}");
            assert_eq!(plain(view), plain(image), "{format:?}");
        }
    }
}
