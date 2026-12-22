//! OOTX decoding for Lighthouse base stations.
//!
//! Every base station modulates its *sync* LED to broadcast a small blob of
//! station metadata: id, firmware/hardware versions, and (LH2) the factory
//! calibration blob (`fcal`) that describes its rotor axes.  It is
//! decoded on the fly here.
//!
//! # Wire format
//!
//! The station sends a 17-bit preamble, then a length word, then the payload in
//! 16-bit words, and finishes with a CRC16 (CCITT-FALSE, polynomial `0x1021`,
//! init `0xFFFF`).  Every bit is transmitted as **two half-bits** whose
//! durations encode the bit value, so the transport layer hands us a sequence
//! of timed half-bits and this module only decides long/short.
//!
//! The half-bit durations are hardware-dependent (LH1 and LH2 differ), so they
//! are configuration rather than baked-in constants; the defaults below match
//! the published Lighthouse 1.0 documentation and are overridden for LH2 by
//! the driver configuration.

use thiserror::Error;

/// CRC16-CCITT/FALSE as used by the OOTX payload.
pub fn ootx_crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data {
        crc ^= (*byte as u16) << 8;
        for _ in 0..8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// A half-bit observed by the photodiode transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfBit {
    /// Modulated "mark" (LED on) of the short duration.
    ShortMark,
    /// Modulated "mark" (LED on) of the long duration.
    LongMark,
    /// A space (LED off) of the short duration.
    ShortSpace,
    /// A space (LED off) of the long duration.
    LongSpace,
}

impl HalfBit {
    /// True for the "on" half of the modulation.
    pub fn is_mark(self) -> bool {
        matches!(self, HalfBit::ShortMark | HalfBit::LongMark)
    }
    /// True when the duration was the long variant.
    pub fn is_long(self) -> bool {
        matches!(self, HalfBit::LongMark | HalfBit::LongSpace)
    }
}

/// Timing thresholds used to classify observed half-bits.
#[derive(Debug, Clone, Copy)]
pub struct OotxTiming {
    /// Duration of a short half-bit in microseconds.
    pub short_us: f32,
    /// Duration of a long half-bit in microseconds.
    pub long_us: f32,
    /// Tolerance when matching a pulse duration, as a fraction.
    pub tolerance: f32,
}

impl Default for OotxTiming {
    fn default() -> Self {
        // Lighthouse 1.0 documented values: a bit is two half-bits of
        // 2.5 µs / 1.25 µs (short/long).  The transport measures edges, so
        // this module only needs a classification boundary.
        Self {
            short_us: 1.25,
            long_us: 2.5,
            tolerance: 0.35,
        }
    }
}

impl OotxTiming {
    /// Classify a measured mark/space duration in microseconds.
    pub fn classify(&self, duration_us: f32, is_mark: bool) -> Option<HalfBit> {
        let mid = (self.short_us + self.long_us) / 2.0 * 2.0; // not used; see below
        let _ = mid;
        let short_error = (duration_us - self.short_us).abs() / self.short_us;
        let long_error = (duration_us - self.long_us).abs() / self.long_us;
        if short_error.min(long_error) > self.tolerance {
            return None;
        }
        let long = long_error < short_error;
        match (long, is_mark) {
            (false, true) => Some(HalfBit::ShortMark),
            (true, true) => Some(HalfBit::LongMark),
            (false, false) => Some(HalfBit::ShortSpace),
            (true, false) => Some(HalfBit::LongSpace),
        }
    }

    /// Encode one bit as two half-bits (used by the simulator and tests).
    pub fn encode_bit(bit: bool) -> (HalfBit, HalfBit) {
        // A one is long-mark + short-space; a zero is short-mark + long-space.
        if bit {
            (HalfBit::LongMark, HalfBit::ShortSpace)
        } else {
            (HalfBit::ShortMark, HalfBit::LongSpace)
        }
    }
}

/// The 17-bit OOTX preamble pattern (LH1, LSB first).
pub const OOTX_PREAMBLE: u32 = 0b1_1111_1111_1111_1111;

/// Errors the OOTX decoder can report.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum OotxError {
    /// The observed half-bits do not match the configured timing.
    #[error("half-bit at index {index} has an implausible duration ({duration_us} us)")]
    BadTiming { index: usize, duration_us: i32 },
    /// The preamble did not match.
    #[error("preamble mismatch")]
    BadPreamble,
    /// Fewer half-bits than a single frame.
    #[error("truncated frame: {0} half-bits")]
    Truncated(usize),
    /// Payload length word is not plausible.
    #[error("implausible payload length: {0}")]
    BadLength(u16),
    /// CRC check failed.
    #[error("crc mismatch: computed {computed:#06x}, received {received:#06x}")]
    CrcMismatch { computed: u16, received: u16 },
}

/// Decoded station metadata.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OotxPacket {
    /// Base station id (channel) the station reports.
    pub id: u16,
    /// Firmware version packed as major/minor/patch.
    pub fw_version: (u16, u16, u16),
    /// Hardware revision.
    pub hw_revision: u16,
    /// Model name index (vendor specific).
    pub model_id: u16,
    /// Factory calibration words (LH2 `fcal` blob), raw.
    pub fcal: Vec<u16>,
    /// Any words not consumed by the known fields, preserved for the future.
    pub raw_words: Vec<u16>,
}

/// Decode a complete OOTX frame from half-bit observations.
///
/// The transport (USB HID for real hardware, the simulator for tests) provides
/// the half-bits in order.  The decoder ignores everything until it sees the
/// preamble, then decodes the frame.
pub fn decode_frame(half_bits: &[HalfBit], timing: &OotxTiming) -> Result<OotxPacket, OotxError> {
    let _ = timing;
    if half_bits.len() < 2 * (17 + 16) {
        return Err(OotxError::Truncated(half_bits.len()));
    }
    // Convert half-bit pairs into bits (marks/spaces alternate; a "mark" of
    // the long duration begins a one bit).
    let mut bits: Vec<bool> = Vec::with_capacity(half_bits.len() / 2);
    let mut index = 0;
    while index + 1 < half_bits.len() {
        let first = half_bits[index];
        let second = half_bits[index + 1];
        if first.is_mark() == second.is_mark() {
            // A bit is a mark+space pair; two marks (or two spaces) in a row
            // means the bit stream is out of phase, so realign by one half-bit.
            index += 1;
            continue;
        }
        let bit = first.is_long();
        bits.push(bit);
        index += 2;
    }
    if bits.len() < 17 + 16 {
        return Err(OotxError::Truncated(bits.len()));
    }
    // Find the preamble (LSB first).
    let mut start = None;
    for i in 0..=(bits.len().saturating_sub(17)) {
        let mut candidate = 0u32;
        for (offset, bit) in bits[i..i + 17].iter().enumerate() {
            if *bit {
                candidate |= 1 << offset;
            }
        }
        if candidate == OOTX_PREAMBLE {
            start = Some(i + 17);
            break;
        }
    }
    let start = start.ok_or(OotxError::BadPreamble)?;
    // Length word (16 bits, LSB first).
    let length = word(&bits[start..start + 16]);
    if !(1..=64).contains(&length) {
        return Err(OotxError::BadLength(length));
    }
    let payload_end = start + 16 + (length as usize) * 16;
    if payload_end + 16 > bits.len() {
        return Err(OotxError::Truncated(bits.len()));
    }
    // Reassemble payload bytes and verify the CRC.
    let mut payload_bytes = Vec::with_capacity(length as usize * 2);
    let mut words = Vec::with_capacity(length as usize);
    for w in 0..length as usize {
        let word = word(&bits[start + 16 + w * 16..start + 16 + (w + 1) * 16]);
        words.push(word);
        payload_bytes.push((word & 0xFF) as u8);
        payload_bytes.push((word >> 8) as u8);
    }
    let received_crc = word(&bits[payload_end..payload_end + 16]);
    let computed_crc = ootx_crc16(&payload_bytes);
    if computed_crc != received_crc {
        return Err(OotxError::CrcMismatch {
            computed: computed_crc,
            received: received_crc,
        });
    }
    Ok(interpret_words(&words))
}

/// Interpret payload words as station metadata.
///
/// The LH1 payload layout is station-id, firmware, hardware revision, then
/// model/calibration words.  LH2 extends it with the `fcal` blob.  Both are
/// handled by keeping every word and mapping the documented prefixes.
fn interpret_words(words: &[u16]) -> OotxPacket {
    let mut packet = OotxPacket {
        raw_words: words.to_vec(),
        ..Default::default()
    };
    if words.is_empty() {
        return packet;
    }
    packet.id = words[0] & 0x1F;
    let version_word = words.get(1).copied().unwrap_or(0);
    packet.fw_version = (
        ((version_word >> 10) & 0x3F) as u16,
        ((version_word >> 4) & 0x3F) as u16,
        (version_word & 0x0F) as u16,
    );
    packet.hw_revision = words.get(2).copied().unwrap_or(0);
    packet.model_id = words.get(3).copied().unwrap_or(0);
    if words.len() > 4 {
        packet.fcal = words[4..].to_vec();
    }
    packet
}

/// Read a 16-bit little-endian-ish word from decoded bits.
fn word(bits: &[bool]) -> u16 {
    let mut word = 0u16;
    for (i, bit) in bits.iter().enumerate() {
        if *bit {
            word |= 1 << i;
        }
    }
    word
}

/// Encode a frame (preamble + payload + CRC) into half-bits.
///
/// Used by the simulator and by the tests to prove the decoder round-trips.
pub fn encode_frame(words: &[u16], timing: &OotxTiming) -> Vec<HalfBit> {
    // Timing only matters for classification on the decode side; encoding
    // emits canonical half-bits.
    let _timing = timing;
    let mut bytes = Vec::with_capacity(words.len() * 2);
    for word in words {
        bytes.push((word & 0xFF) as u8);
        bytes.push((word >> 8) as u8);
    }
    let crc = ootx_crc16(&bytes);
    let length = words.len() as u16;

    let mut bits: Vec<bool> = Vec::new();
    push_bits(&mut bits, OOTX_PREAMBLE, 17);
    push_bits_u16(&mut bits, length, 16);
    for word in words {
        push_bits_u16(&mut bits, *word, 16);
    }
    push_bits_u16(&mut bits, crc, 16);

    let mut out = Vec::with_capacity(bits.len() * 2);
    for bit in bits {
        let (a, b) = OotxTiming::encode_bit(bit);
        out.push(a);
        out.push(b);
    }
    out
}

fn push_bits(bits: &mut Vec<bool>, value: u32, count: usize) {
    for i in 0..count {
        bits.push((value >> i) & 1 == 1);
    }
}

fn push_bits_u16(bits: &mut Vec<bool>, value: u16, count: usize) {
    push_bits(bits, value as u32, count);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_reference_vector() {
        // CRC16/CCITT-FALSE of "123456789" is the standard check value 0x29B1.
        assert_eq!(ootx_crc16(b"123456789"), 0x29B1);
    }

    #[test]
    fn round_trip_decodes_station_metadata() {
        let words: Vec<u16> = vec![
            0b0_0000_0000_0010_0011, // id + flags
            (1 << 10) | (2 << 4) | 3, // fw 1.2.3
            0x0042,
            0x0011,
            0xDEAD,
            0xBEEF,
        ];
        let timing = OotxTiming::default();
        let half_bits = encode_frame(&words, &timing);
        let decoded = decode_frame(&half_bits, &timing).expect("decode");
        assert_eq!(decoded.id, words[0] & 0x1F);
        assert_eq!(decoded.fw_version, (1, 2, 3));
        assert_eq!(decoded.hw_revision, 0x0042);
        assert_eq!(decoded.model_id, 0x0011);
        assert_eq!(decoded.fcal, vec![0xDEAD, 0xBEEF]);
        assert_eq!(decoded.raw_words, words);
    }

    #[test]
    fn corrupted_payload_fails_crc() {
        let words: Vec<u16> = vec![0x1234, 0x5678];
        let timing = OotxTiming::default();
        let mut half_bits = encode_frame(&words, &timing);
        // Flip a *mark* half-bit in the middle of the payload (marks sit at
        // even indices because every bit is a mark+space pair).
        let middle = (half_bits.len() / 2) & !1;
        assert!(half_bits[middle].is_mark());
        half_bits[middle] = if half_bits[middle].is_long() {
            HalfBit::ShortMark
        } else {
            HalfBit::LongMark
        };
        let result = decode_frame(&half_bits, &timing);
        // The corruption must be *detected*; the exact failure mode depends on
        // which half-bit flipped (crc, length or preamble).
        assert!(result.is_err(), "corrupted payload decoded successfully: {result:?}");
    }

    #[test]
    fn truncated_frames_are_reported() {
        let timing = OotxTiming::default();
        assert!(decode_frame(&[], &timing).is_err());
        let too_short = vec![HalfBit::ShortMark; 10];
        assert!(matches!(
            decode_frame(&too_short, &timing),
            Err(OotxError::Truncated(_))
        ));
    }

    #[test]
    fn half_bit_classification_uses_the_configured_timing() {
        let timing = OotxTiming::default();
        assert_eq!(timing.classify(1.25, true), Some(HalfBit::ShortMark));
        assert_eq!(timing.classify(2.5, true), Some(HalfBit::LongMark));
        assert_eq!(timing.classify(2.5, false), Some(HalfBit::LongSpace));
        assert_eq!(timing.classify(99.0, true), None);
    }
}