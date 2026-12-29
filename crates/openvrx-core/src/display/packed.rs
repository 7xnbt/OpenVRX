//! The points of a lens correction in messages: as one text with eight
//! hexadecimal digits for every number.
//!
//! There are ten thousands of numbers.  Written and read one by one they took
//! a game 20 ms, on the thread that draws.

use std::fmt;

use serde::de::{Deserializer, Error, Visitor};
use serde::Serializer;

use super::DistortionPoint;

/// Bytes of text for a point: six numbers.
const LENGTH: usize = 6 * 8;

pub(super) fn serialize<S: Serializer>(points: &[DistortionPoint], serializer: S) -> Result<S::Ok, S::Error> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(points.len() * LENGTH);
    for point in points {
        for number in [point.red, point.green, point.blue].as_flattened() {
            for byte in number.to_bits().to_be_bytes() {
                text.push(DIGITS[usize::from(byte >> 4)].into());
                text.push(DIGITS[usize::from(byte & 15)].into());
            }
        }
    }
    serializer.serialize_str(&text)
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<DistortionPoint>, D::Error> {
    struct Text;
    impl Visitor<'_> for Text {
        type Value = Vec<DistortionPoint>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("hexadecimal digits, six numbers for every point")
        }

        fn visit_str<E: Error>(self, text: &str) -> Result<Self::Value, E> {
            read(text.as_bytes()).ok_or_else(|| E::custom("a lens correction that isn't six numbers for every point"))
        }
    }
    deserializer.deserialize_str(Text)
}

fn read(text: &[u8]) -> Option<Vec<DistortionPoint>> {
    let number = |digits: &[u8]| {
        let mut bits = 0;
        for digit in digits {
            bits = bits << 4 | char::from(*digit).to_digit(16)?;
        }
        Some(f32::from_bits(bits))
    };
    let points = text.chunks_exact(LENGTH);
    if !points.remainder().is_empty() {
        return None;
    }
    let pair = |digits: &[u8]| Some([number(&digits[..8])?, number(&digits[8..])?]);
    points.map(|point| Some(DistortionPoint { red: pair(&point[..16])?, green: pair(&point[16..32])?, blue: pair(&point[32..])? })).collect()
}

#[cfg(test)]
mod tests {
    use super::super::DistortionGrid;
    use super::*;

    #[test]
    fn a_lens_correction_arrives_as_it_was_sent() {
        let sent = DistortionGrid::sample(43, 43, |[u, v]| DistortionPoint { red: [u * 0.1, -v], green: [1e-30, v / 3.0], blue: [-0.0, u * v] });
        let text = serde_json::to_string(&sent).unwrap();
        assert!(text.len() < 100_000, "{} bytes", text.len());
        assert_eq!(serde_json::from_str::<DistortionGrid>(&text).unwrap(), sent);
        // What isn't whole is an error, and no wrong picture.
        assert!(serde_json::from_str::<DistortionGrid>(r#"{"columns": 1, "rows": 1, "points": "3f800000"}"#).is_err());
        assert!(serde_json::from_str::<DistortionGrid>(&text.replacen("bd", "xy", 1)).is_err());
        assert_eq!(read(b""), Some(Vec::new()));
    }
}
