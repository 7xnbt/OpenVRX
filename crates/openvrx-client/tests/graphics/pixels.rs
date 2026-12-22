//! What the bytes of a pixel mean.

use openvrx_ipc::formats;

/// Red, green, blue and alpha as a program clears with them: linear light,
/// 0 to 1.  Of depth only the first number counts.
pub type Colour = [f32; 4];

/// The `n`th of 27 colours that are easy to tell apart.
pub fn colour(n: u32) -> Colour {
    let digit = |place: u32| [0.0, 1.0, 0.5][(n / place % 3) as usize];
    [digit(1), digit(3), digit(9), 1.0]
}

/// The `n`th of 27 depths.
pub fn depth(n: u32) -> Colour {
    [(n % 27 + 1) as f32 / 32.0, 0.0, 0.0, 0.0]
}

/// The `n`th colour or depth, whichever `format` has.
pub fn shade(format: u32, n: u32) -> Colour {
    if formats::find(format).expect("a format of the list").depth {
        depth(n)
    } else {
        colour(n)
    }
}

/// A float without a sign and with an exponent of five bits.
fn small_float(bits: u32, mantissa_bits: u32) -> f32 {
    let mantissa = (bits & ((1 << mantissa_bits) - 1)) as f32 / (1 << mantissa_bits) as f32;
    match bits >> mantissa_bits & 31 {
        0 => mantissa * 2f32.powi(-14),
        exponent => (1.0 + mantissa) * 2f32.powi(exponent as i32 - 15),
    }
}

fn from_srgb(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// What a shader would read from the bytes of a pixel.
pub fn decode(format: u32, bytes: &[u8]) -> Colour {
    let byte = |i: usize| f32::from(bytes[i]) / 255.0;
    let word = || u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let half = |i: usize| small_float(u32::from(u16::from_le_bytes(bytes[2 * i..2 * i + 2].try_into().unwrap())), 10);
    match format {
        formats::RGBA8 => [byte(0), byte(1), byte(2), byte(3)],
        formats::RGBA8_SRGB => [from_srgb(byte(0)), from_srgb(byte(1)), from_srgb(byte(2)), byte(3)],
        formats::BGRA8 => [byte(2), byte(1), byte(0), byte(3)],
        formats::BGRA8_SRGB => [from_srgb(byte(2)), from_srgb(byte(1)), from_srgb(byte(0)), byte(3)],
        formats::RGBA16F => [half(0), half(1), half(2), half(3)],
        formats::RGB10A2 => {
            let ten = |shift: u32| (word() >> shift & 1023) as f32 / 1023.0;
            [ten(0), ten(10), ten(20), (word() >> 30) as f32 / 3.0]
        }
        formats::RG11B10F => [small_float(word() & 2047, 6), small_float(word() >> 11 & 2047, 6), small_float(word() >> 22, 5), 1.0],
        formats::D32F => [f32::from_le_bytes(bytes[..4].try_into().unwrap()), 0.0, 0.0, 0.0],
        formats::D16 => [f32::from(u16::from_le_bytes(bytes[..2].try_into().unwrap())) / 65535.0, 0.0, 0.0, 0.0],
        other => panic!("format {other} is not in the list"),
    }
}

/// How far a number may be off because the format has no room for it.
fn tolerance(format: u32) -> f32 {
    match format {
        formats::RGBA8 | formats::BGRA8 => 0.0021,
        formats::RGBA8_SRGB | formats::BGRA8_SRGB => 0.006,
        formats::RG11B10F => 0.016,
        formats::RGB10A2 => 0.0006,
        // Half floats have a 0.5.  The whole numbers of 16 bits that can be
        // converted to them don't.
        formats::RGBA16F => 0.00025,
        formats::D32F => 0.0,
        formats::D16 => 0.00001,
        other => panic!("format {other} is not in the list"),
    }
}

/// True when `bytes` are what `wanted` looks like in `format`.  Zeros and
/// ones have to be exact.
pub fn is(format: u32, bytes: &[u8], wanted: Colour) -> bool {
    decode(format, bytes).iter().zip(wanted).all(|(found, wanted)| {
        let allowed = if wanted == 0.0 || wanted == 1.0 { 0.0 } else { tolerance(format) };
        (found - wanted).abs() <= allowed
    })
}

#[test]
fn bytes_are_read_as_the_formats_define_them() {
    let halves = [0x00, 0x38, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x3C];
    assert_eq!(decode(formats::RGBA16F, &halves), [0.5, 1.0, 0.0, 1.0]);
    assert_eq!(decode(formats::BGRA8, &[255, 0, 51, 255]), [0.2, 0.0, 1.0, 1.0]);
    // Red 1, green 0.5, blue 1: exponents 15, 14, 15 without a mantissa.
    let packed = (15u32 << 6) | (14 << 6) << 11 | (15 << 5) << 22;
    assert_eq!(decode(formats::RG11B10F, &packed.to_le_bytes()), [1.0, 0.5, 1.0, 1.0]);
    assert!(is(formats::RGBA8_SRGB, &[188, 0, 255, 255], [0.5, 0.0, 1.0, 1.0]));
    assert!(!is(formats::RGBA8_SRGB, &[128, 0, 255, 255], [0.5, 0.0, 1.0, 1.0]), "that would be the plain view");
    assert!(!is(formats::RGBA8, &[128, 1, 255, 255], [0.5, 0.0, 1.0, 1.0]), "a zero is a zero");
}
