//! What base stations understand over Bluetooth LE.
//!
//! Valve doesn't publish this.  It is what SteamVR sends, as written down by
//! the projects that turn base stations on and off without SteamVR
//! (ShayBox's `lighthouse`, `lighthouse-manager`, Monado's `lighthouse`
//! command), which agree on all of it:
//!
//! * Base stations 2.0 call themselves `LHB-…`.  One byte written to their
//!   power characteristic says what to do: 1 on, 0 asleep, 2 standby.
//! * Base stations 1.0 call themselves `HTC BS …`, the last four characters
//!   being the end of their ID, printed on their back and used by SteamVR as
//!   their serial (`LHB-12345678`).  They take a 20-byte frame naming that ID,
//!   and have no standby: only on and asleep.
//!
//! Both are written without waiting for an answer.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The characteristic base stations 1.0 take their frames on.
pub const V1_CHARACTERISTIC: u128 = 0x0000_cb01_0000_1000_8000_0080_5f9b_34fb;
/// The power characteristic of base stations 2.0.
pub const V2_POWER: u128 = 0x0000_1525_1212_efde_1523_785f_eabc_d124;
/// The mode characteristic of base stations 2.0: the channel, 1 to 16, as
/// one byte.  SteamVR's `vivelinklib.dll` writes it and reads it back.
pub const V2_MODE: u128 = 0x0000_1524_1212_efde_1523_785f_eabc_d124;
/// The identify characteristic of base stations 2.0: writing 1 makes the
/// light on the front blink for a while (also from `vivelinklib.dll`).
pub const V2_IDENTIFY: u128 = 0x0000_8421_1212_efde_1523_785f_eabc_d124;
/// The channels a base station 2.0 can be on.
pub const CHANNELS: std::ops::RangeInclusive<u8> = 1..=16;

/// Which kind of base station.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Model {
    /// Base station 1.0 (HTC).  Asleep or on, nothing in between.
    #[serde(rename = "1.0")]
    V1,
    /// Base station 2.0 (Valve).  Asleep, in standby or on.
    #[serde(rename = "2.0")]
    V2,
}

impl Model {
    /// The kind of a base station from the name it calls itself by, or
    /// `None` for anything that isn't one.
    pub fn from_name(name: &str) -> Option<Self> {
        if name.starts_with("LHB-") {
            Some(Self::V2)
        } else if name.starts_with("HTC BS") {
            Some(Self::V1)
        } else {
            None
        }
    }

    /// What it is called: "1.0" or "2.0".
    pub fn label(self) -> &'static str {
        match self {
            Self::V1 => "1.0",
            Self::V2 => "2.0",
        }
    }

    /// The characteristic that commands are written to.
    pub fn characteristic(self) -> u128 {
        match self {
            Self::V1 => V1_CHARACTERISTIC,
            Self::V2 => V2_POWER,
        }
    }

    /// What it can do of `wanted`: base stations 1.0 have no standby, so
    /// they go to sleep instead.
    pub fn can(self, wanted: Power) -> Power {
        match (self, wanted) {
            (Self::V1, Power::Standby) => Power::Sleep,
            (_, wanted) => wanted,
        }
    }
}

/// What a base station is told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    /// Spin up and send light.
    On,
    /// Turn the motors and lasers off.  Back on in about ten seconds.
    Sleep,
    /// Keep the motor spinning without light (2.0 only).  Back on in a
    /// second.
    Standby,
}

impl Power {
    /// In words.
    pub fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Sleep => "asleep",
            Self::Standby => "in standby",
        }
    }
}

/// The ID of a base station 1.0: printed on its back, and its serial in
/// SteamVR without the `LHB-`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StationId(pub u32);

impl StationId {
    /// From a serial as SteamVR's lighthouse driver reports it
    /// (`LHB-12345678`) or the eight hexadecimal digits alone.
    pub fn from_serial(serial: &str) -> Option<Self> {
        let digits = serial.trim();
        let digits = digits.strip_prefix("LHB-").or_else(|| digits.strip_prefix("lhb-")).unwrap_or(digits);
        (digits.len() == 8 && digits.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(digits, 16).ok().map(Self))
            .flatten()
    }

    /// Whether a base station 1.0 calling itself `name` (`HTC BS 5678`) can
    /// be the one with this ID: the name ends with the last four digits.
    pub fn fits_name(self, name: &str) -> bool {
        let end: String = name.trim().chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        end.len() == 4 && end.eq_ignore_ascii_case(&format!("{:04X}", self.0 & 0xFFFF))
    }
}

impl fmt::Display for StationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08X}", self.0)
    }
}

/// Why no command can be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// A base station 1.0 is only told what to do with its ID.
    NoId,
    /// Only base stations 2.0 can do that over Bluetooth.
    OnlyV2,
    /// Not a channel of base stations 2.0.
    NoSuchChannel(u8),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoId => f.write_str("its ID isn't known yet; it is learned while the base station is on and seen by the headset"),
            Self::OnlyV2 => f.write_str("only base stations 2.0 can do that over Bluetooth"),
            Self::NoSuchChannel(channel) => write!(f, "{channel} isn't a channel; base stations 2.0 have channels 1 to 16"),
        }
    }
}

/// The writes, in order, that put a base station into `power`.
pub fn commands(model: Model, power: Power, id: Option<StationId>) -> Result<Vec<Vec<u8>>, CommandError> {
    match model {
        Model::V2 => Ok(vec![vec![match power {
            Power::On => 0x01,
            Power::Sleep => 0x00,
            Power::Standby => 0x02,
        }]]),
        Model::V1 => {
            let id = id.ok_or(CommandError::NoId)?;
            Ok(match model.can(power) {
                // Mode 0: on, and no sleeping by itself.
                Power::On => vec![v1_frame(0x00, 0, id)],
                // A station whose power management is off ignores the sleep
                // command, and waking turned it off: turn it on (mode 1),
                // then sleep (mode 2) after the shortest time.
                _ => vec![v1_frame(0x01, 0, id), v1_frame(0x02, 1, id)],
            })
        }
    }
}

/// The write that makes a base station 2.0 blink.
pub fn identify_command(model: Model) -> Result<Vec<u8>, CommandError> {
    match model {
        Model::V2 => Ok(vec![0x01]),
        Model::V1 => Err(CommandError::OnlyV2),
    }
}

/// The write that puts a base station 2.0 on another channel.
pub fn channel_command(model: Model, channel: u8) -> Result<Vec<u8>, CommandError> {
    match model {
        Model::V1 => Err(CommandError::OnlyV2),
        Model::V2 if CHANNELS.contains(&channel) => Ok(vec![channel]),
        Model::V2 => Err(CommandError::NoSuchChannel(channel)),
    }
}

/// The channel in what was read from the mode characteristic, if it is one.
pub fn channel_from(value: &[u8]) -> Option<u8> {
    value.first().copied().filter(|channel| CHANNELS.contains(channel))
}

/// `12 <mode> <timeout, big-endian> <ID, little-endian> 00 × 12`.
fn v1_frame(mode: u8, timeout: u16, id: StationId) -> Vec<u8> {
    let mut frame = vec![0x12, mode];
    frame.extend_from_slice(&timeout.to_be_bytes());
    frame.extend_from_slice(&id.0.to_le_bytes());
    frame.resize(20, 0);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_is_known_by_the_name() {
        assert_eq!(Model::from_name("LHB-C0FFEE01"), Some(Model::V2));
        assert_eq!(Model::from_name("HTC BS 5678"), Some(Model::V1));
        assert_eq!(Model::from_name("HTC BS-AABBCCDD"), Some(Model::V1));
        assert_eq!(Model::from_name("Vive Tracker"), None);
        assert_eq!(Model::from_name(""), None);
    }

    #[test]
    fn base_stations_2_get_one_byte() {
        assert_eq!(commands(Model::V2, Power::On, None).unwrap(), vec![vec![1]]);
        assert_eq!(commands(Model::V2, Power::Sleep, None).unwrap(), vec![vec![0]]);
        assert_eq!(commands(Model::V2, Power::Standby, None).unwrap(), vec![vec![2]]);
    }

    #[test]
    fn base_stations_1_get_frames_with_their_id_backwards() {
        let id = StationId::from_serial("AABBCCDD").unwrap();
        let on = commands(Model::V1, Power::On, Some(id)).unwrap();
        assert_eq!(on.len(), 1);
        assert_eq!(on[0][..8], [0x12, 0x00, 0x00, 0x00, 0xDD, 0xCC, 0xBB, 0xAA]);
        assert_eq!(on[0].len(), 20);
        assert!(on[0][8..].iter().all(|&b| b == 0));
        let sleep = commands(Model::V1, Power::Sleep, Some(id)).unwrap();
        assert_eq!(sleep.len(), 2);
        assert_eq!(sleep[0][..8], [0x12, 0x01, 0x00, 0x00, 0xDD, 0xCC, 0xBB, 0xAA]);
        assert_eq!(sleep[1][..8], [0x12, 0x02, 0x00, 0x01, 0xDD, 0xCC, 0xBB, 0xAA]);
    }

    #[test]
    fn base_stations_1_sleep_when_standby_is_wanted_and_need_their_id() {
        let id = StationId(0x1234_5678);
        assert_eq!(Model::V1.can(Power::Standby), Power::Sleep);
        assert_eq!(Model::V2.can(Power::Standby), Power::Standby);
        assert_eq!(commands(Model::V1, Power::Standby, Some(id)), commands(Model::V1, Power::Sleep, Some(id)));
        assert_eq!(commands(Model::V1, Power::On, None), Err(CommandError::NoId));
    }

    #[test]
    fn only_base_stations_2_blink_and_change_channels() {
        assert_eq!(identify_command(Model::V2).unwrap(), vec![1]);
        assert_eq!(identify_command(Model::V1), Err(CommandError::OnlyV2));
        assert_eq!(channel_command(Model::V2, 1).unwrap(), vec![1]);
        assert_eq!(channel_command(Model::V2, 16).unwrap(), vec![16]);
        assert_eq!(channel_command(Model::V2, 0), Err(CommandError::NoSuchChannel(0)));
        assert_eq!(channel_command(Model::V2, 17), Err(CommandError::NoSuchChannel(17)));
        assert_eq!(channel_command(Model::V1, 3), Err(CommandError::OnlyV2));
        assert_eq!(channel_from(&[7]), Some(7));
        assert_eq!(channel_from(&[0, 1]), None);
        assert_eq!(channel_from(&[]), None);
    }

    #[test]
    fn ids_come_from_steamvr_serials_and_fit_the_names() {
        let id = StationId::from_serial("LHB-12345678").unwrap();
        assert_eq!(id, StationId(0x1234_5678));
        assert_eq!(id.to_string(), "12345678");
        assert!(id.fits_name("HTC BS 5678"));
        assert!(StationId(0x1234_ABCD).fits_name("HTC BS abcd"));
        assert!(!id.fits_name("HTC BS 9ABC"));
        assert!(!id.fits_name("F2"));
        // Some advertise six digits, of which only the last four are the ID's.
        let id = StationId::from_serial("LHB-3C5EABCD").unwrap();
        assert!(id.fits_name("HTC BS 12ABCD"));
        assert_eq!(Model::from_name("HTC BS 12ABCD"), Some(Model::V1));
        assert_eq!(StationId::from_serial("LHB-1234"), None);
        assert_eq!(StationId::from_serial("LHR-00000001").map(|_| ()), None, "a controller's serial");
        assert_eq!(StationId::from_serial("GGGGGGGG"), None);
    }
}
