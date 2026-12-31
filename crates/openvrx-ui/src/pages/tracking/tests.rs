use egui::{pos2, vec2, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};
use openvrx_core::device::DeviceClass;
use openvrx_tracking::filters::{FilterConfig, FilterKind, FilterPreset, FilterSettings, FilterTarget, HEADSET_NOTE, HEADSET_WARNING};

use super::{filter, targets};
use crate::model::{test_device, Model};

const CONTROLLER: &str = "LHR-00000001";
const TRACKERS: [&str; 2] = ["LHR-00000002", "LHR-00000003"];

/// A headset, a controller, two trackers of which one is off, and a station.
fn model() -> Model {
    let device = |id, class, serial: &str, name: &str| {
        let mut device = test_device(id, class);
        (device.descriptor.serial, device.descriptor.model) = (serial.into(), name.into());
        device
    };
    let mut off = device(4, DeviceClass::GenericTracker, TRACKERS[1], "Tracker");
    off.connected = false;
    let mut model = Model::default();
    model.devices = vec![
        off,
        device(5, DeviceClass::TrackingReference, "LHB-00000001", "Base station"),
        device(3, DeviceClass::GenericTracker, TRACKERS[0], "Tracker"),
        device(1, DeviceClass::Controller, CONTROLLER, "Controller"),
        device(0, DeviceClass::HeadMountedDisplay, "LHR-00000000", "Headset"),
    ];
    model
}

fn of(preset: FilterPreset) -> FilterSettings {
    FilterSettings::of(preset)
}

fn device(serial: &str) -> FilterTarget {
    FilterTarget::Device(serial.into())
}

/// The part of the card with the settings, without a page around it.
struct Settings {
    ctx: egui::Context,
    now: f64,
    model: Model,
    advanced: bool,
}

impl Settings {
    fn new() -> Self {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        Self { ctx, now: 1.0, model: model(), advanced: false }
    }

    /// Draw it for one device; what is written, and where.
    fn frame(&mut self, filters: &mut FilterConfig, target: &FilterTarget, events: Vec<Event>) -> Vec<(String, Rect)> {
        fn write_down(shape: &Shape, texts: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Text(text) => {
                    assert!(!text.galley.elided, "{} is cut", text.galley.text());
                    texts.push((text.galley.text().to_owned(), text.visual_bounding_rect()));
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| write_down(shape, texts)),
                _ => {}
            }
        }
        self.now += 0.1;
        // As wide as the page in the smallest Settings window.
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(520.0, 2400.0)));
        let (model, advanced) = (&self.model, &mut self.advanced);
        let output = self.ctx.run(RawInput { screen_rect, time: Some(self.now), events, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let list = targets::list(model, filters);
                let entry = list.iter().find(|entry| entry.target == *target).expect("it is in the list");
                filter::settings(ui, advanced, filters, entry);
            });
        });
        let mut texts = Vec::new();
        output.shapes.iter().for_each(|clipped| write_down(&clipped.shape, &mut texts));
        texts
    }

    fn texts(&mut self, filters: &FilterConfig, target: &FilterTarget) -> Vec<String> {
        let mut kept = filters.clone();
        self.frame(&mut kept, target, Vec::new());
        let texts = self.frame(&mut kept, target, Vec::new());
        assert_eq!(kept, *filters, "looking at it changed something");
        texts.into_iter().map(|(text, _)| text).collect()
    }

    /// Click `name`, on the line of `row` unless that is empty.
    fn click(&mut self, filters: &mut FilterConfig, target: &FilterTarget, row: &str, name: &str) {
        self.frame(filters, target, Vec::new());
        let texts = self.frame(filters, target, Vec::new());
        let line = texts.iter().find(|(text, _)| text == row).map(|(_, place)| place.center().y);
        assert!(line.is_some() || row.is_empty(), "there is no {row}");
        let near = |place: &Rect| line.is_none_or(|y| (place.center().y - y).abs() < 20.0);
        let at = texts.iter().find(|(text, place)| text == name && near(place)).unwrap_or_else(|| panic!("no {name} at {row} in {texts:?}")).1.center();
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(filters, target, vec![Event::PointerMoved(at), press(true)]);
        self.frame(filters, target, vec![press(false), Event::PointerMoved(pos2(2.0, 2.0))]);
    }
}

#[test]
fn the_list_has_everybody_and_says_how_they_are_filtered() {
    let mut filters = FilterConfig::all(of(FilterPreset::Balanced));
    filters.set_kind(FilterKind::Trackers, Some(of(FilterPreset::Strong)));
    filters.set_device(CONTROLLER, "Controller", FilterKind::Controllers, of(FilterPreset::Off));
    // One that isn't there but has settings.
    filters.set_device("LHR-00000009", "Old tracker", FilterKind::Trackers, of(FilterPreset::Light));
    let model = model();
    let list = targets::list(&model, &filters);
    let lines: Vec<(&str, String, bool)> = list.iter().map(|entry| (entry.name.as_str(), entry.line(), entry.filtered())).collect();
    let expected = [
        ("All devices", "Balanced", true),
        ("Headset", "Light · headset limit", true),
        ("Controllers", "Balanced · as all", true),
        ("Trackers", "Strong · own settings", true),
        ("Headset", "Light · headset limit", true),
        ("Controller", "Off · own settings", false),
        ("Tracker 0002", "Strong · as trackers", true),
        ("Tracker 0003", "Strong · as trackers · switched off", true),
        ("Old tracker", "Light · own settings · switched off", true),
    ];
    assert_eq!(lines.iter().map(|(name, line, on)| (*name, line.as_str(), *on)).collect::<Vec<_>>(), expected);
}

#[test]
fn simulated_devices_are_said_to_be_left_out() {
    use openvrx_ipc::protocol::{ProviderSummary, RuntimeInfo};
    let mut model = model();
    let provider = ProviderSummary { id: "test".into(), name: "Test".into(), version: "1".into(), simulation: true, devices: 5 };
    model.info = Some(RuntimeInfo { providers: vec![provider], ..Default::default() });
    let filters = FilterConfig::all(of(FilterPreset::Strong));
    let list = targets::list(&model, &filters);
    let controller = list.iter().find(|entry| entry.target == device(CONTROLLER)).unwrap();
    assert!(!controller.filtered() && controller.line() == "Simulated, never filtered");
}

#[test]
fn a_device_gets_its_own_settings_and_gives_them_back() {
    let (mut page, mut filters) = (Settings::new(), FilterConfig::all(of(FilterPreset::Light)));
    let target = device(TRACKERS[0]);
    assert!(!page.texts(&filters, &target).iter().any(|text| text.starts_with("Use the settings")), "it has none to give back");
    page.click(&mut filters, &target, "Filter tracking", "Strong");
    let own = &filters.devices[TRACKERS[0]];
    assert_eq!((own.settings.preset, own.name.as_str(), own.kind), (FilterPreset::Strong, "Tracker", Some(FilterKind::Trackers)));
    assert_eq!((filters.all, filters.devices.len()), (of(FilterPreset::Light), 1), "only it changed");
    // Off is a choice of its own, too.
    page.click(&mut filters, &target, "Filter tracking", "Off");
    assert_eq!(filters.effective(FilterKind::Trackers, TRACKERS[0]).numbers(), None);
    page.click(&mut filters, &target, "", "Use the settings for all devices");
    assert_eq!(filters, FilterConfig::all(of(FilterPreset::Light)));
    // The same for a kind, which its devices then go back to.
    page.click(&mut filters, &FilterTarget::Kind(FilterKind::Trackers), "Filter tracking", "Balanced");
    page.click(&mut filters, &target, "Filter tracking", "Strong");
    page.click(&mut filters, &target, "", "Use the settings for trackers");
    assert_eq!(filters.effective(FilterKind::Trackers, TRACKERS[0]).settings.preset, FilterPreset::Balanced);
}

#[test]
fn every_switch_of_a_custom_filter_does_what_it_says() {
    let (mut page, mut filters) = (Settings::new(), FilterConfig::all(of(FilterPreset::Balanced)));
    page.click(&mut filters, &FilterTarget::All, "Filter tracking", "Custom");
    assert_eq!(filters.all.custom, FilterPreset::Balanced.numbers(), "it begins with what was used");
    for (row, read) in [
        ("Reduce tremor", (|n| n.reduce_tremor) as fn(&openvrx_tracking::filters::FilterNumbers) -> bool),
        ("Hold still", |n| n.hold_still),
        ("Ignore jumps", |n| n.ignore_jumps),
        ("Steadier when tracking is weak", |n| n.steady_when_weak),
    ] {
        let before = read(&filters.all.custom.unwrap());
        page.click(&mut filters, &FilterTarget::All, row, if before { "Off" } else { "On" });
        assert_ne!(read(&filters.all.custom.unwrap()), before, "{row}");
    }
    page.click(&mut filters, &FilterTarget::All, "", "Show advanced");
    page.click(&mut filters, &FilterTarget::All, "Set the numbers yourself", "On");
    page.click(&mut filters, &FilterTarget::All, "Position filter", "Kalman");
    let numbers = filters.all.custom.unwrap();
    assert!(numbers.by_hand && numbers.params().kalman);
    filters.validate().unwrap();
}

#[test]
fn what_smoothing_the_headset_costs_is_said() {
    let mut page = Settings::new();
    let says = |page: &mut Settings, filters: &FilterConfig, target: &FilterTarget, words: &str| page.texts(filters, target).iter().any(|text| text == words);
    let strong = FilterConfig::all(of(FilterPreset::Strong));
    assert!(says(&mut page, &strong, &FilterTarget::All, HEADSET_NOTE));
    assert!(!says(&mut page, &FilterConfig::all(of(FilterPreset::Light)), &FilterTarget::All, HEADSET_NOTE));
    let headset = FilterTarget::Kind(FilterKind::Headset);
    assert!(!says(&mut page, &strong, &headset, HEADSET_WARNING), "it gets Light");
    let mut own = strong.clone();
    own.set_kind(FilterKind::Headset, Some(of(FilterPreset::Balanced)));
    assert!(says(&mut page, &own, &headset, HEADSET_WARNING) && !says(&mut page, &own, &FilterTarget::All, HEADSET_NOTE));
}
