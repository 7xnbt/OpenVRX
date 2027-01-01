use openvrx_core::display::EdidId;
use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, PanelState, UsbId};

use super::testing::FakeSys;
use super::*;
use crate::drivers::tests::driver;
use crate::drivers::Drivers;
use crate::edid::tests::sample;
use crate::scan::Problem;
use crate::state::{How, State};
use crate::words::explain;

const VIVES_DISPLAY: EdidId = EdidId { vendor: 0xd222, product: 0xaa01 };

fn lighthouse() -> State {
    let driver = driver("lighthouse", &["28DE.2000", "28DE.2101", "28DE.2300"]);
    State::new(Drivers { usable: vec![driver], broken: Vec::new() })
}

/// What a look at the made-up PC finds, headsets first.
fn look(sys: &FakeSys) -> Vec<HardwareItem> {
    let how = How { displays: true, patient: false };
    lighthouse().look(&mut OneLook(sys.tree()), how).unwrap().unwrap().report.items
}

fn card_with_vive(sys: &FakeSys) {
    sys.card("card1", "0000:01:00.0", "amdgpu");
    sys.connector("card1-DP-1", Some(95), Some(&sample(b"ABC", 0x1234, None)), true);
    sys.connector("card1-DP-2", Some(103), None, false);
    sys.connector("card1-HDMI-A-1", Some(110), Some(&sample(b"HVR", 0xaa01, None)), false);
}

#[test]
fn a_vive_is_found_with_its_display_and_its_driver() {
    let mut sys = FakeSys::new();
    sys.vive();
    card_with_vive(&sys);
    let items = look(&sys);
    assert_eq!(items.len(), 1, "all of it is one thing: {items:#?}");
    let vive = &items[0];
    assert_eq!((vive.key.as_str(), vive.kind), ("htc_vive/LHR-00000001", HardwareKind::Headset));
    assert_eq!((&vive.panel, vive.display), (&PanelState::Reserved { target: 110 }, Some(VIVES_DISPLAY)));
    assert!(matches!(&vive.driver, DriverMatch::Installed { name, .. } if name == "lighthouse"));
    assert_eq!((vive.usb.len(), &vive.blocked), (6, &None));
    assert!(explain(vive).ready);

    // While OpenVRX shows its picture there, it's in use, and still the headset's.
    sys.connector("card1-HDMI-A-1", Some(110), Some(&sample(b"HVR", 0xaa01, None)), true);
    assert_eq!(look(&sys)[0].panel, PanelState::Reserved { target: 110 });
    sys.connector("card1-HDMI-A-1", Some(110), None, false);
    assert_eq!(look(&sys)[0].panel, PanelState::Missing);
}

#[test]
fn a_headset_that_the_user_may_not_use_says_so_until_they_may() {
    let mut sys = FakeSys::new();
    let node = sys.vive();
    card_with_vive(&sys);
    sys.allow(&node, false);
    let (mut state, mut pc) = (lighthouse(), OneLook(sys.tree()));
    let how = How { displays: true, patient: false };
    let change = state.look(&mut pc, how).unwrap().unwrap();
    let vive = &change.report.items[0];
    let blocked = vive.blocked.as_deref().unwrap();
    assert!(blocked.contains(node.to_str().unwrap()) && blocked.contains("steam-devices"), "{blocked}");
    assert!(!explain(vive).ready);

    let mark = sys.tree().mark();
    assert_eq!(sys.tree().mark(), mark);
    sys.allow(&node, true);
    assert_ne!(sys.tree().mark(), mark, "the next check finds out");
    let change = state.look(&mut pc, how).unwrap().unwrap();
    assert_eq!(change.report.items[0].blocked, None);
    assert!(change.appeared.is_empty() && change.vanished.is_empty(), "it's the same headset");

    // Just plugged in: udev opens the node a moment later.
    sys.allow(&node, false);
    let (mut state, patient) = (lighthouse(), How { displays: true, patient: true });
    assert_eq!(state.look(&mut pc, patient).unwrap().unwrap().report.items, []);
    assert!(state.is_waiting());
}

#[test]
fn a_part_that_the_driver_can_do_without_does_not_block_a_headset() {
    let mut sys = FakeSys::new();
    sys.vive();
    let extra = sys.input("1-6.1.6", 0, (0x28de, 0x2101));
    sys.allow(&extra, false);
    let devices = sys.tree().devices().unwrap();
    let closed: Vec<UsbId> = devices.iter().filter(|device| device.problem.is_some()).map(|device| device.id).collect();
    assert_eq!(closed, [UsbId { vid: 0x28de, pid: 0x2101 }]);
    assert_eq!(look(&sys)[0].blocked, None);
}

#[test]
fn other_reasons_are_told_too() {
    let mut sys = FakeSys::new();
    let node = sys.vive();
    fs::remove_file(&node).unwrap();
    assert!(look(&sys)[0].blocked.as_deref().unwrap().contains("container"));
    sys.write(&FakeSys::usb_folder("1-6.1.1"), &[("authorized", "0")]);
    assert!(look(&sys)[0].blocked.as_deref().unwrap().contains("USBGuard"));
}

#[test]
fn the_two_halves_of_a_headset_are_brought_together() {
    // As a Dell Visor: its USB 3 hub is two hubs, on two buses.
    let mut sys = FakeSys::new();
    sys.hub("1-7", (0x04b4, 0x6506));
    sys.hub("2-3", (0x04b4, 0x6504));
    sys.usb("1-7.3", (0x413c, 0xb0d5), "VISOR-0001", "QHMD");
    sys.usb("2-3.1", (0x045e, 0x0659), "SENSORS-0001", "HoloLens Sensors");
    let container = |name: &str| {
        let devices = sys.tree().devices().unwrap();
        devices.iter().find(|device| device.name.as_deref() == Some(name)).unwrap().container
    };
    assert_eq!(container("QHMD"), None, "nothing is known of the housing");
    sys.peers("1-7", "2-3");
    for soldered in ["1-7.3", "2-3.1"] {
        sys.write(&FakeSys::usb_folder(soldered), &[("removable", "fixed")]);
    }
    assert!(container("QHMD").is_some());
    assert_eq!(container("QHMD"), container("HoloLens Sensors"));
    let items = look(&sys);
    assert_eq!(items.len(), 1, "{items:#?}");
    assert_eq!((items[0].key.split('/').next(), items[0].usb.len()), (Some("wmr"), 4));
}

#[test]
fn hubs_that_are_different_ones_stay_different() {
    let mut sys = FakeSys::new();
    for (hub, other) in [("1-1", "2-1"), ("1-2", "2-2")] {
        sys.hub(hub, (0x04b4, 0x6506));
        sys.hub(other, (0x04b4, 0x6504));
        sys.peers(hub, other);
    }
    let containers: Vec<_> = sys.tree().devices().unwrap().iter().map(|device| device.container).collect();
    assert_eq!((containers[0], containers[1]), (containers[2], containers[3]));
    assert!(containers[0].is_some() && containers[0] != containers[1]);
}

#[test]
fn ports_and_hubs_are_named() {
    let mut sys = FakeSys::new();
    sys.vive();
    let devices = sys.tree().devices().unwrap();
    let named = |name: &str| devices.iter().find(|device| device.name.as_deref() == Some(name)).unwrap();
    let part = named("Lighthouse FPGA RX");
    assert_eq!(part.port.as_deref(), Some("0000.00.14.0-2.6.1.1"));
    let hub = devices.iter().find(|device| Some(&device.instance) == part.parent.as_ref()).unwrap();
    assert!(hub.hub && !part.hub);
    assert_eq!(hub.id, UsbId { vid: 0x0bb4, pid: 0x2134 });
    let outer = devices.iter().find(|device| Some(&device.instance) == hub.parent.as_ref()).unwrap();
    assert_eq!(outer.parent.as_deref(), Some("usb1"));
}

#[test]
fn a_serial_number_that_is_there_twice_names_one_device() {
    let mut sys = FakeSys::new();
    sys.usb("1-1", (0x28de, 0x2101), "SAME", "Watchman Dongle");
    sys.usb("1-2", (0x28de, 0x2101), "SAME", "Watchman Dongle");
    let devices = sys.tree().devices().unwrap();
    assert_eq!(devices.len(), 2);
    assert_ne!(devices[0].instance, devices[1].instance);
    assert_eq!(devices.iter().filter(|device| crate::ids::serial(&device.instance) == Some("SAME")).count(), 1);
}

#[test]
fn a_device_that_is_replaced_in_the_same_port_is_noticed() {
    let mut sys = FakeSys::new();
    sys.usb("1-1", (0x28de, 0x2101), "", "Watchman Dongle");
    let before = sys.tree().mark();
    sys.unplug("1-1");
    let without = sys.tree().mark();
    sys.usb("1-1", (0x28de, 0x2101), "", "Watchman Dongle");
    assert!(before != without && without != sys.tree().mark() && before != sys.tree().mark());
}

#[test]
fn controllers_on_bluetooth_are_found() {
    let mut sys = FakeSys::new();
    let node = sys.bluetooth((0x045e, 0x065b), "Motion controller - Left", "00:11:22:aa:bb:cc");
    let devices = sys.tree().devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, UsbId { vid: 0x045e, pid: 0x065b });
    let items = look(&sys);
    assert_eq!((items[0].key.as_str(), items[0].kind), ("wmr_controller/001122AABBCC", HardwareKind::Controller));
    assert!(items[0].name.contains("left"), "{}", items[0].name);
    sys.allow(&node, false);
    assert!(matches!(&sys.tree().devices().unwrap()[0].problem, Some(Problem::Closed(_))));
}

#[test]
fn a_connector_is_told_with_its_card() {
    let mut sys = FakeSys::new();
    sys.vive();
    sys.card("card0", "0000:00:02.0", "i915");
    sys.connector("card0-eDP-1", Some(71), Some(&sample(b"ABC", 0x1234, None)), true);
    card_with_vive(&sys);
    let mut data = sample(b"HVR", 0xaa01, None);
    data[12] = 9;
    sys.connector("card1-HDMI-A-1", Some(110), Some(&data), false);

    let connector = displays::of(&sys.tree(), &look(&sys)[0]).unwrap();
    assert_eq!((connector.name.as_str(), connector.id, connector.edid, connector.serial), ("HDMI-A-1", Some(110), VIVES_DISPLAY, 9));
    assert!(connector.headset && !connector.in_use);
    let card = &connector.card;
    assert_eq!((card.name.as_str(), card.driver.as_deref()), ("card1", Some("amdgpu")));
    assert_eq!((&card.node, card.render_node.as_ref()), (&sys.path("dev/dri/card1"), Some(&sys.path("dev/dri/renderD129"))));
    assert_eq!(card.node_number, Some(DeviceNumber { major: 226, minor: 1 }));
    assert_eq!(card.render_node_number, Some(DeviceNumber { major: 226, minor: 129 }));
    assert_eq!(card.pci, Some(PciAddress { domain: 0, bus: 1, device: 0, function: 0 }));

    let all = displays::all(&sys.tree()).unwrap();
    let names: Vec<(&str, bool)> = all.iter().map(|connector| (connector.name.as_str(), connector.headset)).collect();
    assert_eq!(names, [("eDP-1", false), ("DP-1", false), ("HDMI-A-1", true)]);
}

#[test]
fn two_displays_of_the_same_name_are_told_apart_by_their_number() {
    let mut sys = FakeSys::new();
    sys.vive();
    card_with_vive(&sys);
    let vive = look(&sys).remove(0);
    let display = sample(b"HVR", 0xaa01, None);
    sys.connector("card1-DP-2", Some(103), Some(&display), false);
    assert_eq!(displays::of(&sys.tree(), &vive).unwrap().id, Some(110));
    let unnumbered = HardwareItem { panel: PanelState::Reserved { target: 0 }, ..vive.clone() };
    let error = displays::of(&sys.tree(), &unnumbered).unwrap_err().to_string();
    assert!(error.contains("DP-2 of card1") && error.contains("HDMI-A-1 of card1"), "{error}");
    for name in ["card1-DP-2", "card1-HDMI-A-1"] {
        sys.connector(name, None, None, false);
    }
    assert!(matches!(displays::of(&sys.tree(), &vive), Err(ConnectorError::Gone(VIVES_DISPLAY))));
    let missing = HardwareItem { panel: PanelState::Missing, display: None, ..vive };
    assert!(matches!(displays::of(&sys.tree(), &missing), Err(ConnectorError::NoDisplay(name)) if name == "HTC Vive"));
}

#[test]
fn a_display_that_says_it_is_a_headsets_is_one() {
    let sys = FakeSys::new();
    sys.card("card0", "0000:01:00.0", "amdgpu");
    sys.connector("card0-DP-1", None, Some(&sample(b"XYZ", 7, Some(0x77))), false);
    sys.connector("card0-DP-2", None, Some(&sample(b"XYZ", 8, None)), false);
    sys.connector("card0-DP-3", None, Some(&[]), false);
    sys.connector("card0-DP-4", None, Some(&[0xff; 300]), false);
    let displays = displays::list(&sys.tree()).unwrap();
    assert_eq!(displays.len(), 1);
    assert!(displays[0].headset && displays[0].container.is_some());
}

#[test]
fn nvidias_driver_can_hide_all_connectors() {
    let sys = FakeSys::new();
    assert!(!displays::nvidia_shows_nothing(&sys.tree()), "there is no such card");
    sys.card("card0", "0000:00:02.0", "i915");
    sys.connector("card0-eDP-1", None, None, false);
    sys.card("card1", "0000:01:00.0", "nvidia");
    assert!(displays::nvidia_shows_nothing(&sys.tree()));
    sys.connector("card1-DP-1", None, None, false);
    assert!(!displays::nvidia_shows_nothing(&sys.tree()));
}

#[test]
fn a_pc_without_usb_is_not_an_error_but_one_without_sys_is() {
    let sys = FakeSys::new();
    fs::remove_dir_all(sys.path("sys/bus")).unwrap();
    assert_eq!(sys.tree().devices().unwrap(), []);
    assert_eq!(displays::list(&sys.tree()).unwrap(), []);
    fs::remove_dir_all(sys.path("sys")).unwrap();
    let error = sys.tree().devices().unwrap_err();
    assert!(error.to_string().contains("bus/usb/devices"), "{error}");
    assert!(displays::list(&sys.tree()).is_err());
}

#[test]
fn this_pc_can_be_watched() {
    let (tell, told) = std::sync::mpsc::channel();
    let watcher = crate::HardwareWatcher::start(Vec::new(), move |change| drop(tell.send(change.report.clone()))).unwrap();
    let first = told.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
    assert_eq!(first.generation, 1);
    assert!(watcher.report().generation >= 1);
    crate::headset_is_present(Vec::new()).unwrap();
    connectors().unwrap();
}
