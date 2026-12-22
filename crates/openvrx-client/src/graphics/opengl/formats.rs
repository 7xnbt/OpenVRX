//! OpenGL's names for the formats that can be shared, and for similar ones.

use openvrx_ipc::formats::{D16, D32F, RG11B10F, RGB10A2, RGBA16F, RGBA8, RGBA8_SRGB};

/// Make constants of internal formats, and for the tests a list of them.
macro_rules! internal_formats {
    ($($name:ident = $number:literal,)*) => {
        /// Numbers of internal formats from Khronos' registry (`gl.xml`),
        /// without the `GL_` in front.
        mod gl {
            $(pub const $name: u32 = $number;)*
        }

        #[cfg(test)]
        const NAMES: &[(&str, u32)] = &[$((stringify!($name), $number),)*];
    };
}

internal_formats! {
    RGB = 0x1907,
    RGBA = 0x1908,
    RGB8 = 0x8051,
    RGB10 = 0x8052,
    RGB16 = 0x8054,
    RGBA8 = 0x8058,
    RGB10_A2 = 0x8059,
    RGBA16 = 0x805B,
    DEPTH_COMPONENT16 = 0x81A5,
    RGBA32F = 0x8814,
    RGB32F = 0x8815,
    RGBA16F = 0x881A,
    RGB16F = 0x881B,
    R11F_G11F_B10F = 0x8C3A,
    SRGB = 0x8C40,
    SRGB8 = 0x8C41,
    SRGB_ALPHA = 0x8C42,
    SRGB8_ALPHA8 = 0x8C43,
    DEPTH_COMPONENT32F = 0x8CAC,
}

/// `DXGI_FORMAT`, and the internal format with the same bits.  OpenGL has
/// none whose first byte is blue.
const TABLE: [(u32, u32); 7] = [
    (RGBA8, gl::RGBA8),
    (RGBA8_SRGB, gl::SRGB8_ALPHA8),
    (RGB10A2, gl::RGB10_A2),
    (RGBA16F, gl::RGBA16F),
    (RG11B10F, gl::R11F_G11F_B10F),
    (D32F, gl::DEPTH_COMPONENT32F),
    (D16, gl::DEPTH_COMPONENT16),
];

/// Other internal formats that programs draw into, and the `DXGI_FORMAT` that
/// takes their numbers.  Copying converts them.  Without a size in the name
/// the driver chooses one; eight bits are what programs that ask like this
/// count on.
const SIMILAR: [(u32, u32); 12] = [
    (RGBA8, gl::RGBA),
    (RGBA8, gl::RGB),
    (RGBA8, gl::RGB8),
    (RGBA8_SRGB, gl::SRGB_ALPHA),
    (RGBA8_SRGB, gl::SRGB),
    (RGBA8_SRGB, gl::SRGB8),
    (RGB10A2, gl::RGB10),
    (RGBA16F, gl::RGB16F),
    // More than half floats can hold, and more than any display shows.
    (RGBA16F, gl::RGBA16),
    (RGBA16F, gl::RGB16),
    (RGBA16F, gl::RGBA32F),
    (RGBA16F, gl::RGB32F),
];

/// The internal format for a `DXGI_FORMAT`.
pub(super) fn to_opengl(format: u32) -> Option<u32> {
    TABLE.iter().find(|(dxgi, _)| *dxgi == format).map(|(_, internal)| *internal)
}

/// The `DXGI_FORMAT` for the internal format of a program's texture.
pub(super) fn from_opengl(internal: u32) -> Option<u32> {
    TABLE.iter().chain(&SIMILAR).find(|(_, opengl)| *opengl == internal).map(|(dxgi, _)| *dxgi)
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::formats::FORMATS;
    use windows::Win32::Graphics::Dxgi::Common as dxgi;
    use windows::Win32::Graphics::OpenGL as old;

    use super::*;

    /// Channels with their sizes, 0 where the name has none, and the kind of
    /// numbers.
    type Meaning = (Vec<(char, u32)>, &'static str);

    /// What a name like `RGB10_A2`, `SRGB8_ALPHA8` or `DEPTH_COMPONENT32F`
    /// says.
    fn parse_opengl(name: &str) -> Meaning {
        let kind = match name {
            _ if name.contains("SRGB") => "SRGB",
            _ if name.ends_with('F') => "FLOAT",
            _ => "UNORM",
        };
        let name = name.replace("SRGB", "RGB").replace("ALPHA", "A").replace("DEPTH_COMPONENT", "D");
        let mut channels: Vec<(char, u32)> = Vec::new();
        for part in name.split('_') {
            let letters: String = part.chars().take_while(char::is_ascii_alphabetic).collect();
            let size = part[letters.len()..].trim_end_matches('F').parse().unwrap_or(0);
            channels.extend(letters.chars().map(|channel| (channel, size)));
        }
        (channels, kind)
    }

    /// The same for the first part of a name like `R10G10B10A2_UNORM`.
    fn parse_dxgi(name: &str, kind: &'static str) -> Meaning {
        let mut channels: Vec<(char, u32)> = Vec::new();
        for c in name.chars() {
            match c.to_digit(10) {
                Some(digit) => channels.last_mut().expect("a channel first").1 = channels.last().unwrap().1 * 10 + digit,
                None => channels.push((c, 0)),
            }
        }
        (channels, kind)
    }

    /// What Microsoft's names say.
    fn meaning(format: u32) -> Meaning {
        let (channels, kind) = match dxgi::DXGI_FORMAT(format as i32) {
            dxgi::DXGI_FORMAT_R8G8B8A8_UNORM => ("R8G8B8A8", "UNORM"),
            dxgi::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => ("R8G8B8A8", "SRGB"),
            dxgi::DXGI_FORMAT_R10G10B10A2_UNORM => ("R10G10B10A2", "UNORM"),
            dxgi::DXGI_FORMAT_R16G16B16A16_FLOAT => ("R16G16B16A16", "FLOAT"),
            dxgi::DXGI_FORMAT_R11G11B10_FLOAT => ("R11G11B10", "FLOAT"),
            dxgi::DXGI_FORMAT_D32_FLOAT => ("D32", "FLOAT"),
            dxgi::DXGI_FORMAT_D16_UNORM => ("D16", "UNORM"),
            other => panic!("{other:?} isn't in the table"),
        };
        parse_dxgi(channels, kind)
    }

    fn name(internal: u32) -> &'static str {
        NAMES.iter().find(|(_, number)| *number == internal).expect("a name").0
    }

    #[test]
    fn both_names_mean_the_same_bits() {
        assert_eq!(parse_opengl("RGB10_A2").0, [('R', 10), ('G', 10), ('B', 10), ('A', 2)]);
        for (format, internal) in TABLE {
            assert_eq!(parse_opengl(name(internal)), meaning(format), "{} and {format}", name(internal));
        }
    }

    #[test]
    fn similar_formats_lose_no_channel_and_no_bit_that_matters() {
        for (format, internal) in SIMILAR {
            let ((has, kind), (takes, takes_kind)) = (parse_opengl(name(internal)), meaning(format));
            for (channel, bits) in has {
                let room = takes.iter().find(|(c, _)| *c == channel).expect("a channel for every channel").1;
                assert!(bits <= room || format == RGBA16F, "{} in {format}", name(internal));
            }
            assert!(kind == takes_kind || format == RGBA16F, "{} in {format}", name(internal));
        }
    }

    #[test]
    fn every_shared_format_but_bgra_has_a_name_of_the_same_size() {
        for format in &FORMATS {
            let Some(internal) = to_opengl(format.format) else {
                assert!(matches!(format.format, openvrx_ipc::formats::BGRA8 | openvrx_ipc::formats::BGRA8_SRGB));
                continue;
            };
            assert_eq!(from_opengl(internal), Some(format.format));
            let (channels, kind) = parse_opengl(name(internal));
            assert_eq!(channels.iter().map(|(_, bits)| bits).sum::<u32>(), format.bytes * 8);
            assert_eq!(channels[0].0 == 'D', format.depth);
            assert_eq!(kind == "SRGB", format.format == RGBA8_SRGB);
        }
        // GL_DEPTH24_STENCIL8 and GL_RGBA8UI.
        assert_eq!((from_opengl(0x88F0), from_opengl(0x8D7C)), (None, None));
    }

    #[test]
    fn the_numbers_are_those_of_microsofts_headers() {
        for (name, number) in [
            ("RGB", old::GL_RGB),
            ("RGBA", old::GL_RGBA),
            ("RGB8", old::GL_RGB8),
            ("RGB10", old::GL_RGB10),
            ("RGB16", old::GL_RGB16),
            ("RGBA8", old::GL_RGBA8),
            ("RGB10_A2", old::GL_RGB10_A2),
            ("RGBA16", old::GL_RGBA16),
        ] {
            assert!(NAMES.contains(&(name, number)), "{name}");
        }
        // The newer ones aren't in there.  No number is there twice.
        let mut numbers: Vec<_> = NAMES.iter().map(|(_, number)| number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), TABLE.len() + SIMILAR.len());
    }
}
