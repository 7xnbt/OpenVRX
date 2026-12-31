//! The tracking filters in the settings file, written now and long ago.

use openvrx_config::{parse, RuntimeConfig};
use openvrx_tracking::filters::{FilterConfig, FilterKind, FilterNumbers, FilterPreset, FilterSettings, FilterTarget};

#[test]
fn filters_of_single_devices_survive_the_file() {
    let mut config = RuntimeConfig::default();
    let filters = &mut config.tracking.filters;
    *filters = FilterConfig::all(FilterSettings::of(FilterPreset::Light));
    filters.set_kind(FilterKind::Controllers, Some(FilterSettings::of(FilterPreset::Balanced)));
    let own = FilterNumbers { position: 0.33, hold_still: true, hold_mm: 2.4, lookahead_ms: 3.3, ..FilterNumbers::nothing() };
    filters.set_device("LHR-00000001", "Tracker", FilterKind::Trackers, FilterSettings::custom(own));
    filters.set_device("a.b \"c\"", "Odd serial number", FilterKind::Trackers, FilterSettings::of(FilterPreset::Off));
    let text = toml::to_string_pretty(&config).unwrap();
    let read = parse(&text).unwrap_or_else(|error| panic!("{error}\n{text}"));
    assert_eq!(read.tracking, config.tracking, "{text}");
}

#[test]
fn a_file_of_the_last_version_keeps_its_filter() {
    let old = "[tracking]\nmotion_model = \"constant_velocity\"\nprocess_spectral_density = 0.05\nmeasurement_variance = 1e-6\nhistory_capacity = 64\n\
        use_imu_fusion = true\ndriver_devices = true\ndriver_lookahead_secs = 0.0055556\n\
        [tracking.smoothing]\nenabled = true\nmin_cutoff = 1.5\nbeta = 0.01\n";
    let config = parse(old).unwrap();
    for kind in FilterKind::ALL {
        let numbers = config.tracking.filters.effective(kind, "LHR-00000001").numbers().expect("it was on");
        assert!((numbers.lookahead_ms - 5.5556).abs() < 1e-3 && numbers.by_hand && numbers.raw.position_cutoff == 1.5, "{numbers:?}");
    }
    // The switch off, or no such section at all, is still off.
    for text in ["", "[tracking]\n", "[tracking]\ndriver_devices = false\ndriver_lookahead_secs = 0.02\n"] {
        assert_eq!(parse(text).unwrap().tracking.filters, FilterConfig::default(), "{text:?}");
    }
}

#[test]
fn a_file_only_has_to_say_what_is_chosen() {
    let text = "[tracking.filters.all]\npreset = \"light\"\n[tracking.filters.devices.LHR-00000001]\npreset = \"custom\"\n\
        [tracking.filters.devices.LHR-00000001.custom]\nhold_still = true\n";
    let filters = parse(text).unwrap().tracking.filters;
    assert_eq!(filters.effective(FilterKind::Controllers, "").settings.preset, FilterPreset::Light);
    let own = filters.effective(FilterKind::Trackers, "LHR-00000001");
    assert_eq!(own.from, FilterTarget::Device("LHR-00000001".into()));
    assert_eq!(own.numbers(), Some(FilterNumbers { hold_still: true, ..FilterNumbers::nothing() }));
    let wrong = parse("[tracking.filters.all]\npreset = \"custom\"\n[tracking.filters.all.custom]\nposition = 4.0\n").unwrap_err().to_string();
    assert!(wrong.contains("all devices") && wrong.contains("position strength"), "{wrong}");
}
