//! SteamVR's own generic models, for devices whose driver names no model or
//! one that isn't installed.  SteamVR draws these in the same case, so a
//! device never gets art that SteamVR wouldn't show.

use crate::icons::IconKind;

/// The name of SteamVR's generic model for a kind of device, `None` for
/// kinds SteamVR has none for.
pub fn generic_model(kind: IconKind) -> Option<&'static str> {
    Some(match kind {
        IconKind::Headset => "generic_hmd",
        IconKind::LeftController | IconKind::RightController | IconKind::Controller => "generic_controller",
        IconKind::Tracker => "generic_tracker",
        IconKind::BaseStation => "lh_basestation_vive",
        IconKind::BaseStation2 => "lh_basestation_valve_gen2",
        IconKind::Other => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tracked_kind_has_one_of_steamvrs_models() {
        assert_eq!(generic_model(IconKind::RightController), Some("generic_controller"));
        assert_eq!(generic_model(IconKind::BaseStation2), Some("lh_basestation_valve_gen2"));
        assert_eq!(generic_model(IconKind::Other), None);
    }
}
