//! Device properties, in OpenVR's terms.
//!
//! A SteamVR driver describes its devices through numbered, typed properties
//! (serial number, render model, refresh rate, icon paths, ...) and
//! applications read them back by the same numbers.  The store keeps what was
//! written byte for byte together with its type tag, so a property nobody in
//! OpenVRX knows about still reaches the application that asks for it.
//!
//! The numbers in [`id`] and [`tag`] are part of OpenVR's public interface
//! (`openvr.h`, `openvr_driver.h`) and never change once released.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Number of a property (`ETrackedDeviceProperty`).
pub type PropertyId = u32;

/// Type tags (`PropertyTypeTag_t`).
pub mod tag {
    /// 32-bit float, or an array of them.
    pub const FLOAT: u32 = 1;
    /// 32-bit signed integer, or an array of them.
    pub const INT32: u32 = 2;
    /// 64-bit unsigned integer.
    pub const UINT64: u32 = 3;
    /// One byte, 0 or 1.
    pub const BOOL: u32 = 4;
    /// UTF-8 text with its terminating zero.
    pub const STRING: u32 = 5;
    /// A `ETrackedPropertyError` a driver set instead of a value.
    pub const ERROR: u32 = 6;
    /// 64-bit float.
    pub const DOUBLE: u32 = 7;
    /// Row-major 3x4 matrix of floats, or an array of them.
    pub const MATRIX34: u32 = 20;
    /// Row-major 4x4 matrix of floats.
    pub const MATRIX44: u32 = 21;
    /// Three floats.
    pub const VECTOR3: u32 = 22;
    /// Four floats, or an array of them.
    pub const VECTOR4: u32 = 23;
    /// Two floats, or an array of them.
    pub const VECTOR2: u32 = 24;
    /// Triangles of a hidden-area mesh.
    pub const HIDDEN_AREA: u32 = 30;
}

/// Property numbers OpenVRX itself reads or writes.
pub mod id {
    #![allow(missing_docs)]
    pub const TRACKING_SYSTEM_NAME: u32 = 1000;
    pub const MODEL_NUMBER: u32 = 1001;
    pub const SERIAL_NUMBER: u32 = 1002;
    pub const RENDER_MODEL_NAME: u32 = 1003;
    pub const WILL_DRIFT_IN_YAW: u32 = 1004;
    pub const MANUFACTURER_NAME: u32 = 1005;
    pub const TRACKING_FIRMWARE_VERSION: u32 = 1006;
    pub const HARDWARE_REVISION: u32 = 1007;
    pub const DEVICE_IS_WIRELESS: u32 = 1010;
    pub const DEVICE_IS_CHARGING: u32 = 1011;
    pub const DEVICE_BATTERY_PERCENTAGE: u32 = 1012;
    pub const FIRMWARE_UPDATE_AVAILABLE: u32 = 1014;
    pub const HARDWARE_REVISION_U64: u32 = 1017;
    pub const FIRMWARE_VERSION: u32 = 1018;
    pub const BLOCK_SERVER_SHUTDOWN: u32 = 1023;
    pub const CAN_UNIFY_COORDINATE_SYSTEM_WITH_HMD: u32 = 1024;
    pub const CONTAINS_PROXIMITY_SENSOR: u32 = 1025;
    pub const DEVICE_PROVIDES_BATTERY_STATUS: u32 = 1026;
    pub const DEVICE_CAN_POWER_OFF: u32 = 1027;
    pub const DEVICE_CLASS: u32 = 1029;
    pub const HAS_CAMERA: u32 = 1030;
    pub const DRIVER_VERSION: u32 = 1031;
    pub const PARENT_DRIVER: u32 = 1034;
    pub const RESOURCE_ROOT: u32 = 1035;
    pub const REGISTERED_DEVICE_TYPE: u32 = 1036;
    pub const INPUT_PROFILE_PATH: u32 = 1037;
    pub const NEVER_TRACKED: u32 = 1038;
    pub const IDENTIFIABLE: u32 = 1043;
    pub const ACTUAL_TRACKING_SYSTEM_NAME: u32 = 1054;
    pub const REPORTS_TIME_SINCE_VSYNC: u32 = 2000;
    pub const SECONDS_FROM_VSYNC_TO_PHOTONS: u32 = 2001;
    pub const DISPLAY_FREQUENCY: u32 = 2002;
    /// `Prop_SecondsFromPhotonsToVblank_Float`.
    pub const SECONDS_FROM_PHOTONS_TO_VBLANK: u32 = 2042;
    pub const USER_IPD_METERS: u32 = 2003;
    pub const CURRENT_UNIVERSE_ID: u32 = 2004;
    pub const IS_ON_DESKTOP: u32 = 2007;
    pub const EDID_VENDOR_ID: u32 = 2011;
    pub const EDID_PRODUCT_ID: u32 = 2015;
    pub const LENS_CENTER_LEFT_U: u32 = 2022;
    pub const LENS_CENTER_LEFT_V: u32 = 2023;
    pub const LENS_CENTER_RIGHT_U: u32 = 2024;
    pub const LENS_CENTER_RIGHT_V: u32 = 2025;
    pub const USER_HEAD_TO_EYE_DEPTH_METERS: u32 = 2026;
    pub const DISPLAY_SUPPRESSED: u32 = 2036;
    pub const DISPLAY_DEBUG_MODE: u32 = 2044;
    pub const DRIVER_DIRECT_MODE_SENDS_VSYNC_EVENTS: u32 = 2043;
    pub const GRAPHICS_ADAPTER_LUID: u32 = 2045;
    pub const DRIVER_PROVIDED_CHAPERONE_PATH: u32 = 2048;
    pub const EXPECTED_TRACKING_REFERENCE_COUNT: u32 = 2049;
    pub const EXPECTED_CONTROLLER_COUNT: u32 = 2050;
    pub const NAMED_ICON_PATH_CONTROLLER_LEFT_OFF: u32 = 2051;
    pub const NAMED_ICON_PATH_CONTROLLER_RIGHT_OFF: u32 = 2052;
    pub const NAMED_ICON_PATH_TRACKING_REFERENCE_OFF: u32 = 2053;
    pub const DO_NOT_APPLY_PREDICTION: u32 = 2054;
    pub const DISTORTION_MESH_RESOLUTION: u32 = 2056;
    pub const EXPECTED_CONTROLLER_TYPE: u32 = 2074;
    pub const HMD_TRACKING_STYLE: u32 = 2075;
    pub const DISPLAY_AVAILABLE_FRAME_RATES: u32 = 2080;
    pub const DISPLAY_SUPPORTS_MULTIPLE_FRAMERATES: u32 = 2081;
    pub const DASHBOARD_SCALE: u32 = 2091;
    pub const HMD_SUPPORTS_APP_THROTTLING: u32 = 2106;
    pub const ATTACHED_DEVICE_ID: u32 = 3000;
    pub const SUPPORTED_BUTTONS: u32 = 3001;
    pub const AXIS0_TYPE: u32 = 3002;
    pub const AXIS1_TYPE: u32 = 3003;
    pub const AXIS2_TYPE: u32 = 3004;
    pub const AXIS3_TYPE: u32 = 3005;
    pub const AXIS4_TYPE: u32 = 3006;
    pub const CONTROLLER_ROLE_HINT: u32 = 3007;
    pub const FIELD_OF_VIEW_LEFT_DEGREES: u32 = 4000;
    pub const FIELD_OF_VIEW_RIGHT_DEGREES: u32 = 4001;
    pub const FIELD_OF_VIEW_TOP_DEGREES: u32 = 4002;
    pub const FIELD_OF_VIEW_BOTTOM_DEGREES: u32 = 4003;
    pub const TRACKING_RANGE_MINIMUM_METERS: u32 = 4004;
    pub const TRACKING_RANGE_MAXIMUM_METERS: u32 = 4005;
    pub const MODE_LABEL: u32 = 4006;
    pub const ICON_PATH_NAME: u32 = 5000;
    pub const NAMED_ICON_PATH_OFF: u32 = 5001;
    pub const NAMED_ICON_PATH_SEARCHING: u32 = 5002;
    pub const NAMED_ICON_PATH_SEARCHING_ALERT: u32 = 5003;
    pub const NAMED_ICON_PATH_READY: u32 = 5004;
    pub const NAMED_ICON_PATH_READY_ALERT: u32 = 5005;
    pub const NAMED_ICON_PATH_NOT_READY: u32 = 5006;
    pub const NAMED_ICON_PATH_STANDBY: u32 = 5007;
    pub const NAMED_ICON_PATH_ALERT_LOW: u32 = 5008;
    pub const NAMED_ICON_PATH_STANDBY_ALERT: u32 = 5009;
    /// First of the hidden-area meshes: `START + 2 * kind + eye`.
    pub const DISPLAY_HIDDEN_AREA_START: u32 = 5100;
    pub const USER_CONFIG_PATH: u32 = 6000;
    pub const INSTALL_PATH: u32 = 6001;
    pub const HAS_DISPLAY_COMPONENT: u32 = 6002;
    pub const HAS_CONTROLLER_COMPONENT: u32 = 6003;
    pub const HAS_CAMERA_COMPONENT: u32 = 6004;
    pub const HAS_DRIVER_DIRECT_MODE_COMPONENT: u32 = 6005;
    pub const HAS_VIRTUAL_DISPLAY_COMPONENT: u32 = 6006;
    pub const CONTROLLER_TYPE: u32 = 7000;
    pub const LEGACY_INPUT_PROFILE: u32 = 7001;
    pub const CONTROLLER_HAND_SELECTION_PRIORITY: u32 = 7002;
}

/// One property value: a type tag and the bytes, as the driver wrote them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyValue {
    /// One of [`tag`], or a tag this version doesn't know.
    pub tag: u32,
    /// The value in memory order (little endian on every platform OpenVR
    /// supports).
    #[serde(with = "hex_bytes")]
    pub data: Vec<u8>,
}

impl PropertyValue {
    /// Keep `data` under `tag` as it is.
    pub fn raw(tag: u32, data: impl Into<Vec<u8>>) -> Self {
        Self { tag, data: data.into() }
    }

    /// A boolean.
    pub fn bool(value: bool) -> Self {
        Self::raw(tag::BOOL, [value as u8])
    }

    /// A 32-bit integer.
    pub fn int32(value: i32) -> Self {
        Self::raw(tag::INT32, value.to_le_bytes())
    }

    /// A 64-bit unsigned integer.
    pub fn uint64(value: u64) -> Self {
        Self::raw(tag::UINT64, value.to_le_bytes())
    }

    /// A float.
    pub fn float(value: f32) -> Self {
        Self::raw(tag::FLOAT, value.to_le_bytes())
    }

    /// An array of floats.
    pub fn floats(values: &[f32]) -> Self {
        Self::raw(tag::FLOAT, values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())
    }

    /// Text.  Anything after an embedded zero would be unreachable for the
    /// C strings OpenVR hands out, so it is dropped.
    pub fn string(value: &str) -> Self {
        let text = value.split('\0').next().unwrap_or_default();
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        Self::raw(tag::STRING, data)
    }

    /// A row-major 3x4 matrix.
    pub fn matrix34(rows: [[f32; 4]; 3]) -> Self {
        Self::raw(tag::MATRIX34, rows.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())
    }

    /// The value as a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        (self.tag == tag::BOOL).then(|| self.data.first().map(|b| *b != 0)).flatten()
    }

    /// The value as a 32-bit integer.
    pub fn as_int32(&self) -> Option<i32> {
        (self.tag == tag::INT32).then(|| read::<4>(&self.data).map(i32::from_le_bytes)).flatten()
    }

    /// The value as a 64-bit unsigned integer.
    pub fn as_uint64(&self) -> Option<u64> {
        (self.tag == tag::UINT64).then(|| read::<8>(&self.data).map(u64::from_le_bytes)).flatten()
    }

    /// The value as a float (a double is narrowed).
    pub fn as_float(&self) -> Option<f32> {
        match self.tag {
            tag::FLOAT => read::<4>(&self.data).map(f32::from_le_bytes),
            tag::DOUBLE => read::<8>(&self.data).map(|b| f64::from_le_bytes(b) as f32),
            _ => None,
        }
    }

    /// The value as an array of floats.
    pub fn as_floats(&self) -> Option<Vec<f32>> {
        matches!(self.tag, tag::FLOAT | tag::VECTOR2 | tag::VECTOR3 | tag::VECTOR4 | tag::MATRIX34 | tag::MATRIX44)
            .then(|| self.data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }

    /// The value as text, without its terminating zero.
    pub fn as_str(&self) -> Option<&str> {
        if self.tag != tag::STRING {
            return None;
        }
        let end = self.data.iter().position(|b| *b == 0).unwrap_or(self.data.len());
        std::str::from_utf8(&self.data[..end]).ok()
    }

    /// The value as a row-major 3x4 matrix.
    pub fn as_matrix34(&self) -> Option<[[f32; 4]; 3]> {
        if self.tag != tag::MATRIX34 || self.data.len() < 48 {
            return None;
        }
        let v = self.as_floats()?;
        Some([[v[0], v[1], v[2], v[3]], [v[4], v[5], v[6], v[7]], [v[8], v[9], v[10], v[11]]])
    }
}

impl std::fmt::Display for PropertyValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.tag {
            tag::BOOL => write!(f, "{}", self.as_bool().unwrap_or_default()),
            tag::INT32 if self.data.len() == 4 => write!(f, "{}", self.as_int32().unwrap_or_default()),
            tag::UINT64 => write!(f, "{}", self.as_uint64().unwrap_or_default()),
            tag::DOUBLE => write!(f, "{}", self.as_float().unwrap_or_default()),
            tag::STRING => write!(f, "{}", self.as_str().unwrap_or("<not text>")),
            _ => match self.as_floats() {
                Some(values) if values.len() == 1 => write!(f, "{}", values[0]),
                Some(values) => write!(f, "{values:?}"),
                None => write!(f, "<type {}, {} bytes>", self.tag, self.data.len()),
            },
        }
    }
}

fn read<const N: usize>(data: &[u8]) -> Option<[u8; N]> {
    data.get(..N)?.try_into().ok()
}

/// The properties of one device (or of a driver).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<(PropertyId, PropertyValue)>", into = "Vec<(PropertyId, PropertyValue)>")]
pub struct PropertyStore {
    values: BTreeMap<PropertyId, PropertyValue>,
}

// As pairs, because a map's numeric keys become strings in JSON and don't
// come back as numbers from inside a tagged message.
impl From<Vec<(PropertyId, PropertyValue)>> for PropertyStore {
    fn from(pairs: Vec<(PropertyId, PropertyValue)>) -> Self {
        pairs.into_iter().collect()
    }
}

impl From<PropertyStore> for Vec<(PropertyId, PropertyValue)> {
    fn from(store: PropertyStore) -> Self {
        store.values.into_iter().collect()
    }
}

impl PropertyStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// The value of `id`, if it was set.
    pub fn get(&self, id: PropertyId) -> Option<&PropertyValue> {
        self.values.get(&id)
    }

    /// Set `id`.  Returns whether that changed anything.
    pub fn set(&mut self, id: PropertyId, value: PropertyValue) -> bool {
        match self.values.get(&id) {
            Some(current) if *current == value => false,
            _ => {
                self.values.insert(id, value);
                true
            }
        }
    }

    /// Forget `id`.  Returns whether it was set.
    pub fn erase(&mut self, id: PropertyId) -> bool {
        self.values.remove(&id).is_some()
    }

    /// Every property in numeric order.
    pub fn iter(&self) -> impl Iterator<Item = (PropertyId, &PropertyValue)> {
        self.values.iter().map(|(id, value)| (*id, value))
    }

    /// Number of properties set.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// True when nothing is set.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Text of `id`; `None` where it is unset, empty or not text.
    pub fn string(&self, id: PropertyId) -> Option<&str> {
        self.get(id)?.as_str().filter(|s| !s.is_empty())
    }

    /// Float value of `id`.
    pub fn float(&self, id: PropertyId) -> Option<f32> {
        self.get(id)?.as_float()
    }

    /// Integer value of `id`.
    pub fn int32(&self, id: PropertyId) -> Option<i32> {
        self.get(id)?.as_int32()
    }

    /// 64-bit value of `id`.
    pub fn uint64(&self, id: PropertyId) -> Option<u64> {
        self.get(id)?.as_uint64()
    }

    /// Boolean value of `id`.
    pub fn bool(&self, id: PropertyId) -> Option<bool> {
        self.get(id)?.as_bool()
    }
}

impl FromIterator<(PropertyId, PropertyValue)> for PropertyStore {
    fn from_iter<T: IntoIterator<Item = (PropertyId, PropertyValue)>>(iter: T) -> Self {
        Self { values: iter.into_iter().collect() }
    }
}

/// Bytes as a hex string, to keep the IPC messages short and readable.
mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            text.push(char::from_digit((byte >> 4) as u32, 16).expect("a nibble"));
            text.push(char::from_digit((byte & 15) as u32, 16).expect("a nibble"));
        }
        serializer.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        let nibbles: Option<Vec<u8>> = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
        match nibbles {
            Some(nibbles) if nibbles.len() % 2 == 0 => Ok(nibbles.chunks_exact(2).map(|p| p[0] << 4 | p[1]).collect()),
            _ => Err(serde::de::Error::custom("a property value is not valid hex")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values_read_back() {
        assert_eq!(PropertyValue::bool(true).as_bool(), Some(true));
        assert_eq!(PropertyValue::int32(-7).as_int32(), Some(-7));
        assert_eq!(PropertyValue::uint64(u64::MAX - 1).as_uint64(), Some(u64::MAX - 1));
        assert_eq!(PropertyValue::float(90.0).as_float(), Some(90.0));
        assert_eq!(PropertyValue::floats(&[72.0, 90.0]).as_floats(), Some(vec![72.0, 90.0]));
        assert_eq!(PropertyValue::string("Vive MV").as_str(), Some("Vive MV"));
        let m = [[1.0, 0.0, 0.0, 0.5], [0.0, 1.0, 0.0, 1.5], [0.0, 0.0, 1.0, -2.0]];
        assert_eq!(PropertyValue::matrix34(m).as_matrix34(), Some(m));
    }

    #[test]
    fn the_wrong_type_is_not_converted() {
        // `TrackedProp_WrongDataType` is the application's business.
        assert_eq!(PropertyValue::int32(1).as_bool(), None);
        assert_eq!(PropertyValue::string("1").as_int32(), None);
        assert_eq!(PropertyValue::float(1.0).as_matrix34(), None);
    }

    #[test]
    fn strings_end_at_their_zero() {
        assert_eq!(PropertyValue::string("LHR").data, b"LHR\0");
        assert_eq!(PropertyValue::raw(tag::STRING, *b"LHR\0junk").as_str(), Some("LHR"));
        assert_eq!(PropertyValue::raw(tag::STRING, *b"LHR").as_str(), Some("LHR"));
        assert_eq!(PropertyValue::string("a\0b").data, b"a\0");
    }

    #[test]
    fn setting_reports_changes() {
        let mut store = PropertyStore::new();
        assert!(store.set(id::DISPLAY_FREQUENCY, PropertyValue::float(90.0)));
        assert!(!store.set(id::DISPLAY_FREQUENCY, PropertyValue::float(90.0)));
        assert!(store.set(id::DISPLAY_FREQUENCY, PropertyValue::float(60.0)));
        assert_eq!(store.float(id::DISPLAY_FREQUENCY), Some(60.0));
        assert!(store.erase(id::DISPLAY_FREQUENCY));
        assert!(!store.erase(id::DISPLAY_FREQUENCY));
    }

    #[test]
    fn json_keeps_unknown_types() {
        let mut store = PropertyStore::new();
        store.set(id::MODEL_NUMBER, PropertyValue::string("Vive"));
        store.set(10_500, PropertyValue::raw(1234, vec![0, 255, 16]));
        let text = serde_json::to_string(&store).unwrap();
        let back: PropertyStore = serde_json::from_str(&text).unwrap();
        assert_eq!(back, store);
        assert!(serde_json::from_str::<PropertyValue>(r#"{"tag":1,"data":"0"}"#).is_err());
    }
}
