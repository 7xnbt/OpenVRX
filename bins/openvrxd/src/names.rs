//! OpenVRX's settings under the names they have in SteamVR, for programs that
//! read and change those.
//!
//! Only settings that mean the same are here.  All others are kept as the
//! programs write them, see [`crate::host`].

use openvrx_config::RuntimeConfig;
use openvrx_ipc::session::SettingValue;

/// The value of a setting that OpenVRX has too.
pub fn read(config: &RuntimeConfig, section: &str, key: &str) -> Option<SettingValue> {
    let boundary = &config.boundary;
    let value = match (section, key) {
        // Pixels of the whole picture there, of each side here.
        ("steamvr", "supersampleScale") => SettingValue::Float(config.compositor.render_scale.powi(2)),
        ("steamvr", "supersampleManualOverride") => SettingValue::Bool(config.compositor.render_scale != 1.0),
        ("steamvr", "motionSmoothing") => SettingValue::Bool(config.compositor.motion_smoothing),
        ("steamvr", "preferredRefreshRate") if config.compositor.forced_refresh_hz != 0 => {
            SettingValue::Int(i32::try_from(config.compositor.forced_refresh_hz).unwrap_or(i32::MAX))
        }
        ("collisionBounds", "CollisionBoundsColorGammaR") => SettingValue::Int(boundary.color.0[0].into()),
        ("collisionBounds", "CollisionBoundsColorGammaG") => SettingValue::Int(boundary.color.0[1].into()),
        ("collisionBounds", "CollisionBoundsColorGammaB") => SettingValue::Int(boundary.color.0[2].into()),
        ("collisionBounds", "CollisionBoundsColorGammaA") => SettingValue::Int((boundary.opacity * 255.0).round() as i32),
        ("collisionBounds", "CollisionBoundsFadeDistance") => SettingValue::Float(boundary.fade_distance),
        ("collisionBounds", "CollisionBoundsWallHeight") => SettingValue::Float(boundary.height),
        ("collisionBounds", "CollisionBoundsGroundPerimeterOn") => SettingValue::Bool(boundary.floor_outline),
        _ => return None,
    };
    Some(value)
}

/// Change such a setting.  `None` when OpenVRX doesn't have it; an error when
/// the value makes no sense.
pub fn write(config: &mut RuntimeConfig, section: &str, key: &str, value: &SettingValue) -> Option<Result<(), String>> {
    let wrong = || format!("{section}/{key} can't be {value:?}");
    let Some(number) = number(value) else {
        return read(config, section, key).map(|_| Err(wrong()));
    };
    let byte = number.round().clamp(0.0, 255.0) as u8;
    let boundary = &mut config.boundary;
    match (section, key) {
        ("steamvr", "supersampleScale") if number > 0.0 => config.compositor.render_scale = number.sqrt(),
        ("steamvr", "supersampleScale") => return Some(Err(wrong())),
        // It is one because of the scale.
        ("steamvr", "supersampleManualOverride") if number == 0.0 => config.compositor.render_scale = 1.0,
        ("steamvr", "supersampleManualOverride") => {}
        ("steamvr", "motionSmoothing") => config.compositor.motion_smoothing = number != 0.0,
        ("steamvr", "preferredRefreshRate") => config.compositor.forced_refresh_hz = number.round().max(0.0) as u32,
        ("collisionBounds", "CollisionBoundsColorGammaR") => boundary.color.0[0] = byte,
        ("collisionBounds", "CollisionBoundsColorGammaG") => boundary.color.0[1] = byte,
        ("collisionBounds", "CollisionBoundsColorGammaB") => boundary.color.0[2] = byte,
        ("collisionBounds", "CollisionBoundsColorGammaA") => boundary.opacity = f32::from(byte) / 255.0,
        ("collisionBounds", "CollisionBoundsFadeDistance") => boundary.fade_distance = number,
        ("collisionBounds", "CollisionBoundsWallHeight") => boundary.height = number,
        ("collisionBounds", "CollisionBoundsGroundPerimeterOn") => boundary.floor_outline = number != 0.0,
        _ => return None,
    }
    Some(Ok(()))
}

fn number(value: &SettingValue) -> Option<f32> {
    match value {
        SettingValue::Bool(value) => Some(f32::from(u8::from(*value))),
        SettingValue::Int(value) => Some(*value as f32),
        SettingValue::Float(value) => Some(*value).filter(|value| value.is_finite()),
        SettingValue::Text(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read() {
        let mut config = RuntimeConfig::default();
        let cases = [
            ("steamvr", "supersampleScale", SettingValue::Float(2.25)),
            ("steamvr", "motionSmoothing", SettingValue::Bool(true)),
            ("steamvr", "preferredRefreshRate", SettingValue::Int(120)),
            ("collisionBounds", "CollisionBoundsColorGammaR", SettingValue::Int(200)),
            ("collisionBounds", "CollisionBoundsColorGammaA", SettingValue::Int(128)),
            ("collisionBounds", "CollisionBoundsFadeDistance", SettingValue::Float(1.25)),
            ("collisionBounds", "CollisionBoundsGroundPerimeterOn", SettingValue::Bool(true)),
        ];
        for (section, key, value) in &cases {
            assert_eq!(write(&mut config, section, key, value), Some(Ok(())), "{key}");
        }
        for (section, key, value) in cases {
            assert_eq!(read(&config, section, key), Some(value), "{key}");
        }
        assert_eq!((config.compositor.render_scale, config.compositor.forced_refresh_hz), (1.5, 120));
    }

    #[test]
    fn nonsense_changes_nothing() {
        let mut config = RuntimeConfig::default();
        let before = config.clone();
        for value in [SettingValue::Text("large".into()), SettingValue::Float(-1.0), SettingValue::Float(f32::NAN)] {
            assert!(write(&mut config, "steamvr", "supersampleScale", &value).unwrap().is_err(), "{value:?}");
        }
        assert_eq!(write(&mut config, "driver_lighthouse", "dbhistory", &SettingValue::Int(1)), None);
        assert_eq!((read(&config, "steamvr", "installID"), config), (None, before));
    }
}
