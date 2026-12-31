use super::*;
use crate::TrackingConfig;

fn preset(preset: FilterPreset) -> FilterSettings {
    FilterSettings::of(preset)
}

#[test]
fn nothing_is_filtered_unless_asked() {
    let config = TrackingConfig::default();
    for kind in FilterKind::ALL {
        assert_eq!(config.filters.effective(kind, "LHR-00000001").numbers(), None);
    }
    // Neither with a file from before there was a choice.
    let old: TrackingConfig = serde_json::from_str(r#"{"motion_model":"constant_velocity","driver_devices":false}"#).unwrap();
    assert_eq!(old, config);
}

#[test]
fn a_file_with_the_old_switch_filters_as_before() {
    let old = r#"{"driver_devices":true,"driver_lookahead_secs":0.012,"measurement_variance":4e-6,"process_spectral_density":0.2,
        "smoothing":{"enabled":true,"min_cutoff":2.5,"beta":0.03},"gate":{"max_position_delta":0.8,"max_rotation_delta":1.5,"max_mahalanobis":12.0,"max_age":0.25}}"#;
    let config: TrackingConfig = serde_json::from_str(old).unwrap();
    config.validate().unwrap();
    for kind in FilterKind::ALL {
        let filter = config.filters.effective(kind, "LHR-00000001");
        assert!(!filter.limited, "{kind:?} got less than before");
        let params = filter.numbers().expect("it was filtered").params();
        assert_eq!(params.position, Some(crate::reported::LowPass { cutoff: 2.5, speed: 0.03 }));
        assert_eq!(params.rotation, params.position);
        assert!((params.lookahead_secs - 0.012).abs() < 1e-6 && !params.kalman);
        assert_eq!((params.gate.max_position_delta, params.gate.max_mahalanobis), (0.8, 12.0));
        assert!((params.gate.max_rotation_delta - 1.5).abs() < 1e-6);
    }
    // Without smoothing the Kalman filter did it, and rotation was left alone.
    let config: TrackingConfig = serde_json::from_str(r#"{"driver_devices":true,"measurement_variance":4e-6,"process_spectral_density":0.2}"#).unwrap();
    let params = config.filters.all.numbers().unwrap().params();
    assert!(params.kalman && params.position.is_none() && params.rotation.is_none());
    assert_eq!((params.measurement_noise, params.process_noise), (4e-6, 0.2));
    // The old names aren't written again, or the old switch would come back.
    let written = serde_json::to_string(&config).unwrap();
    assert!(!written.contains("driver_devices") && !written.contains("driver_lookahead"), "{written}");
    assert_eq!(serde_json::from_str::<TrackingConfig>(&written).unwrap(), config);
}

#[test]
fn a_device_uses_the_closest_settings_there_are() {
    let mut filters = FilterConfig::all(preset(FilterPreset::Light));
    filters.set_kind(FilterKind::Trackers, Some(preset(FilterPreset::Strong)));
    filters.set_device("LHR-00000001", "Tracker", FilterKind::Trackers, preset(FilterPreset::Off));
    let used = |kind, serial| {
        let filter = filters.effective(kind, serial);
        (filter.settings.preset, filter.from)
    };
    assert_eq!(used(FilterKind::Controllers, "LHR-00000002"), (FilterPreset::Light, FilterTarget::All));
    assert_eq!(used(FilterKind::Trackers, "LHR-00000003"), (FilterPreset::Strong, FilterTarget::Kind(FilterKind::Trackers)));
    assert_eq!(used(FilterKind::Trackers, "LHR-00000001"), (FilterPreset::Off, FilterTarget::Device("LHR-00000001".into())));
    filters.forget_device("LHR-00000001");
    filters.set_kind(FilterKind::Trackers, None);
    assert_eq!(filters, FilterConfig::all(preset(FilterPreset::Light)));
}

#[test]
fn the_headset_gets_light_at_most_from_the_settings_for_all() {
    let light = FilterPreset::Light.numbers();
    for (chosen, limited) in [(FilterPreset::Off, false), (FilterPreset::Light, false), (FilterPreset::Balanced, true), (FilterPreset::Strong, true)] {
        let filters = FilterConfig::all(preset(chosen));
        let headset = filters.effective(FilterKind::Headset, "LHR-00000001");
        assert_eq!(headset.limited, limited, "{chosen:?}");
        assert_eq!(headset.numbers(), if chosen == FilterPreset::Off { None } else { light });
        assert_eq!(filters.effective(FilterKind::Controllers, "LHR-00000002").settings.preset, chosen);
    }
    // The user's own numbers too, and nothing that delays or predicts.
    let own = FilterNumbers { position: 0.1, hold_still: true, lookahead_ms: 20.0, ..FilterNumbers::nothing() };
    let headset = FilterConfig::all(FilterSettings::custom(own)).effective(FilterKind::Headset, "LHR-00000001");
    assert_eq!(headset.numbers(), Some(FilterNumbers { position: 0.1, ..FilterNumbers::nothing() }));
    assert!(headset.limited);
    // What is chosen for the headset itself is used as it is.
    let mut filters = FilterConfig::default();
    filters.set_kind(FilterKind::Headset, Some(preset(FilterPreset::Strong)));
    assert_eq!(filters.effective(FilterKind::Headset, "LHR-00000001").numbers(), FilterPreset::Strong.numbers());
}

#[test]
fn custom_begins_with_what_was_used_and_is_kept() {
    let mut settings = preset(FilterPreset::Balanced);
    settings.choose(FilterPreset::Custom);
    assert_eq!(settings.numbers(), FilterPreset::Balanced.numbers());
    settings.custom.as_mut().unwrap().position = 0.9;
    settings.choose(FilterPreset::Light);
    assert_eq!(settings.numbers(), FilterPreset::Light.numbers());
    settings.choose(FilterPreset::Custom);
    assert_eq!(settings.numbers().unwrap().position, 0.9);
    // Custom with nothing turned on is off, and costs nothing.
    assert_eq!(FilterSettings::custom(FilterNumbers::nothing()).numbers(), None);
}

#[test]
fn taking_the_numbers_over_by_hand_changes_nothing_yet() {
    let mut numbers = FilterNumbers { rotation: 0.3, ..FilterPreset::Strong.numbers().unwrap() };
    let before = numbers.params();
    numbers.take_over_by_hand();
    let after = numbers.params();
    assert_eq!((after.position, after.rotation, after.hold), (before.position, before.rotation, before.hold));
}

#[test]
fn settings_out_of_range_are_refused() {
    let with = |change: fn(&mut FilterNumbers)| {
        let mut numbers = FilterNumbers::nothing();
        change(&mut numbers);
        let mut filters = FilterConfig::default();
        filters.set_device("LHR-00000001", "Tracker", FilterKind::Trackers, FilterSettings::custom(numbers));
        TrackingConfig { filters, ..TrackingConfig::default() }.validate()
    };
    with(|_| ()).unwrap();
    assert!(with(|n| n.position = 1.5).unwrap_err().contains("LHR-00000001"));
    assert!(with(|n| n.bridge_ms = 9000.0).is_err());
    assert!(with(|n| n.lookahead_ms = -5.0).is_err(), "nobody can predict backwards");
    assert!(with(|n| n.raw.rotation_cutoff = f32::NAN).is_err());
    for preset in FilterPreset::ALL {
        let mut filters = FilterConfig::all(FilterSettings::of(preset));
        filters.all.choose(FilterPreset::Custom);
        filters.validate().unwrap();
    }
}
