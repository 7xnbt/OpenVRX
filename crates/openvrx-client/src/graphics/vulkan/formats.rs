//! Vulkan's names for the formats that can be shared.

use ash::vk;
use openvrx_ipc::formats::{BGRA8, BGRA8_SRGB, D16, D32F, RG11B10F, RGB10A2, RGBA16F, RGBA8, RGBA8_SRGB};

/// `DXGI_FORMAT`, and the `VkFormat` with the same bits in the same places.
/// Names of packed formats begin with the highest bits, the others with the
/// first byte.
const TABLE: [(u32, vk::Format); 9] = [
    (RGBA8, vk::Format::R8G8B8A8_UNORM),
    (RGBA8_SRGB, vk::Format::R8G8B8A8_SRGB),
    (BGRA8, vk::Format::B8G8R8A8_UNORM),
    (BGRA8_SRGB, vk::Format::B8G8R8A8_SRGB),
    (RGB10A2, vk::Format::A2B10G10R10_UNORM_PACK32),
    (RGBA16F, vk::Format::R16G16B16A16_SFLOAT),
    (RG11B10F, vk::Format::B10G11R11_UFLOAT_PACK32),
    (D32F, vk::Format::D32_SFLOAT),
    (D16, vk::Format::D16_UNORM),
];

/// The `VkFormat` for a `DXGI_FORMAT`.
pub(super) fn to_vulkan(format: u32) -> Option<vk::Format> {
    TABLE.iter().find(|(dxgi, _)| *dxgi == format).map(|(_, vulkan)| *vulkan)
}

/// The `DXGI_FORMAT` for the `VkFormat` of a program's image.
pub(super) fn from_vulkan(format: vk::Format) -> Option<u32> {
    let format = match format {
        // The same bytes under another name.
        vk::Format::A8B8G8R8_UNORM_PACK32 => vk::Format::R8G8B8A8_UNORM,
        vk::Format::A8B8G8R8_SRGB_PACK32 => vk::Format::R8G8B8A8_SRGB,
        other => other,
    };
    TABLE.iter().find(|(_, vulkan)| *vulkan == format).map(|(dxgi, _)| *dxgi)
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::formats::FORMATS;
    #[cfg(windows)]
    use windows::Win32::Graphics::Dxgi::Common as dxgi;

    use super::*;

    /// What a name like `A2B10G10R10_UNORM_PACK32` says: channels with their
    /// sizes from the lowest bit up, and the kind of numbers.
    fn parse(name: &str) -> (Vec<(char, u32)>, String) {
        let (channels, rest) = name.split_once('_').expect("a name of two parts");
        let mut parsed: Vec<(char, u32)> = Vec::new();
        for c in channels.chars() {
            match c.to_digit(10) {
                Some(digit) => parsed.last_mut().expect("a channel first").1 = parsed.last().unwrap().1 * 10 + digit,
                None => parsed.push((c, 0)),
            }
        }
        if rest.contains("PACK") {
            parsed.reverse();
        }
        let kind = rest.split('_').next().unwrap().replace("SFLOAT", "FLOAT").replace("UFLOAT", "FLOAT");
        (parsed, kind)
    }

    #[cfg(windows)] // for the numbers
    #[test]
    fn both_names_mean_the_same_bits() {
        // As in Microsoft's documentation: the lowest bits first.
        let names = [
            (dxgi::DXGI_FORMAT_R8G8B8A8_UNORM, "R8G8B8A8_UNORM"),
            (dxgi::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, "R8G8B8A8_SRGB"),
            (dxgi::DXGI_FORMAT_B8G8R8A8_UNORM, "B8G8R8A8_UNORM"),
            (dxgi::DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, "B8G8R8A8_SRGB"),
            (dxgi::DXGI_FORMAT_R10G10B10A2_UNORM, "R10G10B10A2_UNORM"),
            (dxgi::DXGI_FORMAT_R16G16B16A16_FLOAT, "R16G16B16A16_FLOAT"),
            (dxgi::DXGI_FORMAT_R11G11B10_FLOAT, "R11G11B10_FLOAT"),
            (dxgi::DXGI_FORMAT_D32_FLOAT, "D32_FLOAT"),
            (dxgi::DXGI_FORMAT_D16_UNORM, "D16_UNORM"),
        ];
        assert_eq!(names.len(), TABLE.len());
        for (number, name) in names {
            let vulkan = to_vulkan(number.0 as u32).expect(name);
            assert_eq!(parse(&format!("{vulkan:?}")), parse(name), "{vulkan:?} and {name}");
        }
    }

    #[test]
    fn every_shared_format_has_a_name_of_the_same_size() {
        for format in &FORMATS {
            let vulkan = to_vulkan(format.format).expect("a VkFormat");
            assert_eq!(from_vulkan(vulkan), Some(format.format));
            let name = format!("{vulkan:?}");
            let bits: u32 = parse(&name).0.iter().map(|(_, bits)| bits).sum();
            assert_eq!(bits, format.bytes * 8, "{name}");
            assert_eq!(name.starts_with('D'), format.depth, "{name}");
            assert_eq!(name.contains("SRGB"), matches!(format.format, RGBA8_SRGB | BGRA8_SRGB), "{name}");
        }
        assert_eq!(from_vulkan(vk::Format::A8B8G8R8_SRGB_PACK32), Some(RGBA8_SRGB));
        assert_eq!(from_vulkan(vk::Format::A2R10G10B10_UNORM_PACK32), None, "red and blue are the other way round there");
    }
}
