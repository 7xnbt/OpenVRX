//! Texture formats that applications and the compositor can share.
//!
//! Direct3D 11 shares a texture between processes only in some formats, and
//! whoever draws into it may want a gamma-encoded (`_SRGB`) or a plain view
//! of the same image.  The compositor therefore creates textures in the
//! typeless format of a family, and both sides make the views they need.
//!
//! The list is what was measured to work with
//! `D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE`.
//! Depth formats with a stencil part, multisampling and cube maps can't be
//! shared that way.

/// `DXGI_FORMAT_R8G8B8A8_UNORM`.
pub const RGBA8: u32 = 28;
/// `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB`.
pub const RGBA8_SRGB: u32 = 29;
/// `DXGI_FORMAT_B8G8R8A8_UNORM`.
pub const BGRA8: u32 = 87;
/// `DXGI_FORMAT_B8G8R8A8_UNORM_SRGB`.
pub const BGRA8_SRGB: u32 = 91;
/// `DXGI_FORMAT_R10G10B10A2_UNORM`.
pub const RGB10A2: u32 = 24;
/// `DXGI_FORMAT_R16G16B16A16_FLOAT`.
pub const RGBA16F: u32 = 10;
/// `DXGI_FORMAT_R11G11B10_FLOAT`.
pub const RG11B10F: u32 = 26;
/// `DXGI_FORMAT_D32_FLOAT`.
pub const D32F: u32 = 40;
/// `DXGI_FORMAT_D16_UNORM`.
pub const D16: u32 = 55;

/// One format an application may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// The `DXGI_FORMAT` asked for; also the view to draw through.
    pub format: u32,
    /// Format the texture is created in.
    pub texture: u32,
    /// Format to sample it in.  For gamma-encoded images this is the
    /// `_SRGB` one, so that the shader sees linear light.
    pub sample: u32,
    /// Bytes per pixel.
    pub bytes: u32,
    /// Depth instead of colour.
    pub depth: bool,
    /// The stored numbers are linear light (or depth), not gamma-encoded.
    pub linear: bool,
}

const fn colour(format: u32, texture: u32, sample: u32, bytes: u32, linear: bool) -> Format {
    Format { format, texture, sample, bytes, depth: false, linear }
}

const fn depth(format: u32, texture: u32, sample: u32, bytes: u32) -> Format {
    Format { format, texture, sample, bytes, depth: true, linear: true }
}

/// Every format that can be shared, the most useful ones first.
pub const FORMATS: [Format; 9] = [
    colour(RGBA8_SRGB, 27, RGBA8_SRGB, 4, false),
    colour(BGRA8_SRGB, 90, BGRA8_SRGB, 4, false),
    colour(RGBA16F, 9, RGBA16F, 8, true),
    colour(RGB10A2, 23, RGB10A2, 4, false),
    colour(RG11B10F, RG11B10F, RG11B10F, 4, true),
    colour(RGBA8, 27, RGBA8, 4, false),
    colour(BGRA8, 90, BGRA8, 4, false),
    depth(D32F, 39, 41, 4),
    depth(D16, 53, 56, 2),
];

/// Look up a `DXGI_FORMAT`.
pub fn find(format: u32) -> Option<&'static Format> {
    FORMATS.iter().find(|f| f.format == format)
}

/// The format of a swapchain that takes plain copies of a program's texture.
///
/// `texture` is the format the program's texture was created with, and
/// `gamma` says whether its numbers are gamma-encoded.  `None` when there is
/// no such format; the image would have to be drawn instead of copied.
pub fn for_copies_of(texture: u32, gamma: bool) -> Option<&'static Format> {
    find(match texture {
        27..=29 if gamma => RGBA8_SRGB,
        27..=29 => RGBA8,
        87 | 90 | 91 if gamma => BGRA8_SRGB,
        87 | 90 | 91 => BGRA8,
        9 | 10 => RGBA16F,
        23 | 24 => RGB10A2,
        RG11B10F => RG11B10F,
        39..=41 => D32F,
        53 | 55 | 56 => D16,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_stay_within_a_family() {
        for format in &FORMATS {
            // Both the typed and the typeless form of every format.
            for texture in [format.format, format.texture] {
                let target = for_copies_of(texture, !format.linear).unwrap();
                assert_eq!(target.texture, format.texture, "{texture}");
            }
        }
        assert_eq!(for_copies_of(28, true).unwrap().format, RGBA8_SRGB);
        assert_eq!(for_copies_of(29, false).unwrap().format, RGBA8);
        // 32-bit floats, and BGRX, which only looks like BGRA.
        assert!(for_copies_of(2, false).is_none() && for_copies_of(88, true).is_none());
    }

    #[test]
    fn both_views_of_a_family_share_one_texture_format() {
        assert_eq!(find(RGBA8).unwrap().texture, find(RGBA8_SRGB).unwrap().texture);
        assert_eq!(find(BGRA8).unwrap().texture, find(BGRA8_SRGB).unwrap().texture);
        assert!(find(D32F).unwrap().depth);
        // D24S8 and D32S8 can't be shared.
        assert!(find(45).is_none() && find(20).is_none());
    }
}
