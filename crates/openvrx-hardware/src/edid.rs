//! The identification data of displays (EDID).
//!
//! Only what helps to find a headset's display: the manufacturer's letters and
//! the product number, and a block that Microsoft defined for headsets. That
//! block can hold the same container id as the headset's USB devices, which
//! makes it the one certain link between a display and a USB device.
//!
//! Layout: VESA E-EDID 1.4, and CTA-861 for the extension blocks. Microsoft's
//! block is described in "Windows specialized displays, EDID extension (VSDB)".

use openvrx_core::display::EdidId;

use crate::ids::ContainerId;

const BLOCK: usize = 128;
const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];

/// What a display says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edid {
    /// Manufacturer and product.
    pub id: EdidId,
    /// The housing it's in, when Microsoft's block says so. Headsets may leave
    /// it empty: PlayStation VR2 does.
    pub container: Option<ContainerId>,
    /// Microsoft's block is there and says that this is a headset.
    pub headset: bool,
}

impl Edid {
    /// `None` when this isn't identification data. Damaged extension blocks
    /// are left out; the first block alone still names the display.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let base = data.get(..BLOCK)?;
        if base[..8] != HEADER {
            return None;
        }
        // OpenVR and Windows read both numbers little endian, and so does `EdidId`.
        let id = EdidId { vendor: u16::from_le_bytes([base[8], base[9]]), product: u16::from_le_bytes([base[10], base[11]]) };
        let microsoft = data[BLOCK..].chunks_exact(BLOCK).find_map(microsoft_block);
        Some(Self {
            id,
            container: microsoft.and_then(|block| ContainerId::new(block.container)),
            headset: microsoft.is_some_and(|block| block.headset),
        })
    }
}

/// What identifies one display among those of its kind.
#[cfg(not(windows))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Unit {
    /// The serial number as a number. 0 when there is none.
    pub serial: u32,
    /// The serial number that is written out.
    pub serial_text: Option<String>,
    /// The name of the model.
    pub model: Option<String>,
}

/// Read them from identification data that [`Edid::parse`] takes.
#[cfg(not(windows))]
pub(crate) fn unit(data: &[u8]) -> Unit {
    const SERIAL: u8 = 0xff;
    const MODEL: u8 = 0xfc;
    let Some(base) = data.get(..BLOCK) else { return Unit::default() };
    // Four places of 18 bytes for timings or texts. A text begins with three
    // zeros and its kind, and ends with a new line if it's short.
    let written = |kind: u8| {
        let text = base[54..126].chunks_exact(18).find(|place| place[..3] == [0; 3] && place[3] == kind)?;
        crate::ids::readable(&String::from_utf8_lossy(text[5..].split(|&byte| byte == b'\n').next()?))
    };
    Unit {
        serial: u32::from_le_bytes([base[12], base[13], base[14], base[15]]),
        serial_text: written(SERIAL),
        model: written(MODEL),
    }
}

#[derive(Clone, Copy)]
struct MicrosoftBlock {
    container: u128,
    headset: bool,
}

/// Microsoft's data block in a CTA-861 extension.
fn microsoft_block(extension: &[u8]) -> Option<MicrosoftBlock> {
    const CTA: u8 = 0x02;
    const VENDOR_SPECIFIC: u8 = 3;
    /// CA-12-5C, lowest byte first.
    const MICROSOFT: [u8; 3] = [0x5c, 0x12, 0xca];
    const LENGTH: usize = 21;

    if *extension.first()? != CTA {
        return None;
    }
    // The data blocks start at byte 4 and end where byte 2 says.
    let mut rest = extension.get(4..usize::from(*extension.get(2)?))?;
    while let [head, tail @ ..] = rest {
        let length = usize::from(head & 0x1f);
        let content = tail.get(..length)?;
        if head >> 5 == VENDOR_SPECIFIC && length >= LENGTH && content.starts_with(&MICROSOFT) {
            let (version, usage) = (content[3], content[4]);
            let container: [u8; 16] = content[5..LENGTH].try_into().ok()?;
            return Some(MicrosoftBlock {
                // The digits are in the order in which the id is written down.
                // Checked with a Dell Visor, whose display and USB devices agree.
                container: u128::from_be_bytes(container),
                // Versions 1 and 2 are only for headsets. Version 3 is for every
                // display the desktop should stay off: 7 is virtual, 8 augmented reality.
                headset: version < 3 || matches!(usage & 0x1f, 7 | 8),
            });
        }
        rest = &tail[length..];
    }
    None
}

/// Manufacturer and product from the name Windows gives a display, `DEL7FCE`.
#[cfg(any(windows, test))]
pub(crate) fn from_windows_name(name: &str) -> Option<EdidId> {
    let (letters, digits) = name.split_at_checked(3)?;
    let letters: [u8; 3] = letters.to_ascii_uppercase().as_bytes().try_into().ok()?;
    if !letters.iter().all(u8::is_ascii_uppercase) || digits.len() != 4 {
        return None;
    }
    Some(EdidId { vendor: maker(&letters), product: u16::from_str_radix(digits, 16).ok()? })
}

/// The manufacturer's number from its three capital letters.
pub(crate) const fn maker(letters: &[u8; 3]) -> u16 {
    let packed = ((letters[0] - b'@') as u16) << 10 | ((letters[1] - b'@') as u16) << 5 | (letters[2] - b'@') as u16;
    packed.swap_bytes()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Identification data with made-up content. `container` adds a second
    /// block with Microsoft's data.
    pub fn sample(letters: &[u8; 3], product: u16, container: Option<u128>) -> Vec<u8> {
        let mut data = vec![0u8; BLOCK];
        data[..8].copy_from_slice(&HEADER);
        data[8..10].copy_from_slice(&maker(letters).to_le_bytes());
        data[10..12].copy_from_slice(&product.to_le_bytes());
        if let Some(container) = container {
            data[126] = 1;
            data.extend(extension(2, 7, container));
        }
        data
    }

    fn extension(version: u8, usage: u8, container: u128) -> Vec<u8> {
        // Another block comes first, as in real headsets.
        let mut blocks = vec![0x23, 0x09, 0x07, 0x07];
        blocks.extend([3 << 5 | 21, 0x5c, 0x12, 0xca, version, usage]);
        blocks.extend(container.to_be_bytes());
        let mut data = vec![0x02, 0x03, 4 + blocks.len() as u8, 0x00];
        data.extend(blocks);
        data.resize(BLOCK, 0);
        data
    }

    const HOUSING: u128 = 0x00112233_4455_6677_8899_aabbccddeeff;

    #[test]
    fn manufacturer_and_product_are_read() {
        let edid = Edid::parse(&sample(b"HVR", 0xaa01, None)).unwrap();
        assert_eq!(edid.id, EdidId { vendor: 0xd222, product: 0xaa01 }, "the numbers SteamVR uses for the Vive");
        assert_eq!(edid.id.to_string(), "HVR:AA01");
        assert_eq!((edid.container, edid.headset), (None, false));
    }

    #[test]
    fn a_headset_names_its_housing() {
        let edid = Edid::parse(&sample(b"DEL", 0x7fce, Some(HOUSING))).unwrap();
        assert_eq!(edid.container, ContainerId::new(HOUSING));
        assert!(edid.headset);
    }

    #[test]
    fn a_headset_may_leave_its_housing_empty() {
        let edid = Edid::parse(&sample(b"SNY", 0xc207, Some(0))).unwrap();
        assert_eq!((edid.container, edid.headset), (None, true));
    }

    #[test]
    fn displays_for_other_uses_are_not_headsets() {
        let video_wall = [sample(b"ABC", 1, None), extension(3, 0x10, HOUSING)].concat();
        assert!(!Edid::parse(&video_wall).unwrap().headset);
        let headset = [sample(b"ABC", 1, None), extension(3, 0x47, HOUSING)].concat();
        assert!(Edid::parse(&headset).unwrap().headset);
    }

    #[test]
    fn damaged_data_is_refused_or_cut_short() {
        assert_eq!(Edid::parse(&[]), None);
        assert_eq!(Edid::parse(&[0; 256]), None);
        let good = sample(b"DEL", 0x7fce, Some(HOUSING));
        assert_eq!(Edid::parse(&good[..127]), None);
        assert_eq!(Edid::parse(&good[..200]).unwrap().container, None);
        // Any single byte may be wrong: nothing to find then, but no crash.
        for position in 0..good.len() {
            for value in [0x00, 0x1f, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[position] = value;
                Edid::parse(&bad);
            }
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn the_unit_is_read_too() {
        let mut data = sample(b"HVR", 0xaa01, None);
        assert_eq!(unit(&data), Unit::default());
        data[12..16].copy_from_slice(&7u32.to_le_bytes());
        data[54..56].copy_from_slice(&[0x01, 0xff]); // a timing
        data[72..90].copy_from_slice(b"\0\0\0\xfc\0HTC-VIVE\n    ");
        data[90..108].copy_from_slice(b"\0\0\0\xff\0UNIT-00000001");
        let wanted = Unit { serial: 7, serial_text: Some("UNIT-00000001".into()), model: Some("HTC-VIVE".into()) };
        assert_eq!(unit(&data), wanted);
        assert_eq!(unit(&data[..100]), Unit::default());
    }

    #[test]
    fn windows_names_give_the_same_numbers() {
        assert_eq!(from_windows_name("DEL7FCE"), Edid::parse(&sample(b"DEL", 0x7fce, None)).map(|edid| edid.id));
        for odd in ["", "DE", "DEL", "DEL7FC", "DEL7FCE1", "D3L7FCE", "DEL7FCX", "é7FCE"] {
            assert_eq!(from_windows_name(odd), None, "{odd}");
        }
    }
}
