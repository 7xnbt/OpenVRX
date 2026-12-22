use super::*;
use crate::drivers::tests::driver;
use crate::testing::{port, receivers_and_tracker, visor, vive, VISOR};

fn found(devices: &[Device], drivers: &[KnownDriver]) -> Vec<(String, String)> {
    units(devices, drivers).iter().map(|unit| (unit.name.clone(), unit.key(devices))).collect()
}

fn names(devices: &[Device]) -> Vec<String> {
    let mut names: Vec<String> = units(devices, &[]).into_iter().map(|unit| unit.name).collect();
    names.sort();
    names
}

fn pair(name: &str, key: &str) -> (String, String) {
    (name.into(), key.into())
}

#[test]
fn a_vive_is_one_headset_with_everything_in_it() {
    let devices = vive(&port(6), "LHR-00000001");
    let found = units(&devices, &[]);
    let [headset] = &found[..] else { panic!("{found:?}") };
    assert_eq!((headset.name.as_str(), headset.kind), ("HTC Vive", HardwareKind::Headset));
    assert_eq!(headset.key(&devices), "htc_vive/LHR-00000001");
    let usb: Vec<String> = headset.usb(&devices).iter().map(ToString::to_string).collect();
    assert_eq!(usb, ["28DE:2000", "0BB4:0306", "0BB4:2C87", "28DE:2101", "0BB4:2134", "0BB4:2210"], "the one that identifies it first, hubs last");
    assert_eq!(headset.members.len(), devices.len());
}

#[test]
fn two_vives_are_two_headsets_although_their_hubs_say_the_same() {
    let hub = port(9).hub(0x0a05, 0x7211);
    let mut devices = [vive(&hub.port(1), "LHR-00000001"), vive(&hub.port(2), "LHR-00000002")].concat();
    devices.push(hub);
    let found = units(&devices, &[]);
    assert_eq!(found.len(), 2);
    for unit in found {
        assert_eq!(unit.members.len(), 8, "{}", unit.key(&devices));
        let digit = unit.key(&devices).chars().last().unwrap();
        let serials = unit.members.iter().filter_map(|&i| ids::serial(&devices[i].instance));
        assert!(serials.clone().count() == 5 && serials.clone().all(|serial| serial.ends_with(digit)), "{:?}", serials.collect::<Vec<_>>());
    }
}

#[test]
fn a_vive_is_known_by_its_main_board_alone() {
    let mut devices = vive(&port(6), "LHR-00000001");
    devices.retain(|device| device.id.to_string() != "28DE:2000");
    // The board is there twice. The half with a serial number makes the better key.
    assert_eq!(found(&devices, &[]), [pair("HTC Vive", "htc_vive/B00000001")]);
}

#[test]
fn a_link_box_without_a_headset_is_nothing() {
    let mut devices = vive(&port(6), "LHR-00000001");
    devices.retain(|device| ["0BB4:2210", "0BB4:0306"].contains(&device.id.to_string().as_str()));
    assert_eq!(devices.len(), 2);
    assert_eq!(names(&devices), [""; 0]);
}

#[test]
fn receivers_and_a_tracker_on_one_hub_are_not_an_index() {
    let devices = receivers_and_tracker(&port(14));
    let receiver = "SteamVR wireless receiver";
    assert_eq!(names(&devices), ["SteamVR tracker or controller", receiver, receiver, receiver]);
    let mut keys: Vec<String> = units(&devices, &[]).iter().map(|unit| unit.key(&devices)).collect();
    keys.sort();
    assert_eq!(keys, ["steamvr_radio/RADIO-1", "steamvr_radio/RADIO-2", "steamvr_radio/RADIO-3", "steamvr_tracked/LHR-00000009"]);
}

#[test]
fn a_tracker_in_the_headsets_own_socket_stays_a_tracker() {
    let mut devices = vive(&port(6), "LHR-00000001");
    let socket = devices.iter().find(|device| device.id.to_string() == "0BB4:2134").unwrap().port(3);
    devices.push(socket.device(0x28de, 0x2300, "LHR-00000009", "LHR"));
    devices.push(socket.device(0x28de, 0x2102, "RADIO-1", "Valve VR Radio & HMD Mic"));
    assert_eq!(names(&devices), ["HTC Vive", "SteamVR tracker or controller", "SteamVR wireless receiver"]);
}

#[test]
fn an_index_is_known_by_its_hub_or_by_its_camera() {
    let own_hub = port(3).hub(0x28de, 0x2613);
    let parts = |hub: &Device| {
        vec![hub.port(1).device(0x28de, 0x2300, "LHR-00000005", "LHR"), hub.port(2).device(0x28de, 0x2102, "RADIO-5", "Valve VR Radio & HMD Mic")]
    };
    let index = pair("Valve Index", "valve_index/LHR-00000005");
    let behind_own_hub = [parts(&own_hub), vec![own_hub]].concat();
    assert_eq!(found(&behind_own_hub, &[]), std::slice::from_ref(&index));

    // The camera is on the fast half of the hub, so only the housing is the same.
    let (slow, fast) = (port(3).hub(0x1111, 0x0002).within(5), port(4).hub(0x1111, 0x0003).within(5));
    let mut devices: Vec<Device> = parts(&slow).into_iter().map(|device| device.within(5)).collect();
    devices.extend([fast.port(1).device(0x28de, 0x2400, "", "Camera").within(5), slow, fast]);
    assert_eq!(found(&devices, &[]), [index]);
}

#[test]
fn an_index_is_one_headset_however_little_its_devices_have_in_common() {
    // A device with a serial number gets a container id of its own from Windows, unless it
    // brings one. So it can be that only the two halves of the hub have the same, or nothing.
    for (maker, halves) in [(0x28de, (5, 5)), (0x28de, (5, 6)), (0x1111, (5, 5))] {
        let (slow, fast) = (port(3).hub(maker, 0x2613).within(halves.0), port(4).hub(maker, 0x2613).within(halves.1));
        let devices = vec![
            port(1).device(0x28de, 0x2300, "LHR-00000001", "LHR").within(1),
            fast.port(1).device(0x28de, 0x2400, "CAMERA-5", "Camera").within(7),
            slow.port(1).device(0x28de, 0x2300, "LHR-00000005", "LHR").within(8),
            slow.port(2).device(0x28de, 0x2102, "RADIO-5", "Valve VR Radio & HMD Mic").within(9),
            slow,
            fast,
        ];
        let tracker = pair("SteamVR tracker or controller", "steamvr_tracked/LHR-00000001");
        assert_eq!(found(&devices, &[]), [pair("Valve Index", "valve_index/LHR-00000005"), tracker], "{maker:04x} {halves:?}");
        let parts = units(&devices, &[])[0].usb(&devices);
        assert!(parts.contains(&UsbId { vid: 0x28de, pid: 0x2400 }) && parts.contains(&UsbId { vid: 0x28de, pid: 0x2102 }), "{parts:?}");
    }
}

#[test]
fn a_vive_pro_is_one_headset_whichever_of_its_devices_is_nearer_to_the_pc() {
    for (board, tracking) in [(1, 0), (0, 1)] {
        let outer = port(2).hub(0x1111, 0x0001);
        let inner = outer.port(1).hub(0x1111, 0x0002);
        let hubs = [&outer, &inner];
        let devices = vec![
            hubs[board].port(3).device(0x0bb4, 0x0309, "BOARD-7", "VIVE Pro"),
            hubs[board].port(4).device(0x28de, 0x2102, "RADIO-7", "Valve VR Radio & HMD Mic"),
            hubs[tracking].port(2).device(0x28de, 0x2300, "LHR-00000007", "LHR"),
            // Charging in the headset's spare socket.
            hubs[board].port(5).device(0x28de, 0x2300, "LHR-00000009", "LHR"),
            outer.clone(),
            inner.clone(),
        ];
        let found = units(&devices, &[]);
        assert_eq!(found.iter().map(|unit| unit.members.len()).collect::<Vec<_>>(), [3, 1], "{found:?}");
        assert_eq!(found[0].name, "HTC Vive Pro");
    }
}

#[test]
fn two_headsets_in_pieces_are_two_headsets() {
    let mut devices = Vec::new();
    for number in [1, 2] {
        let (slow, fast) = (port(number).hub(0x28de, 0x2613), port(number + 10).hub(0x28de, 0x2613));
        devices.push(slow.port(1).device(0x28de, 0x2300, &format!("LHR-0000000{number}"), "LHR"));
        devices.push(fast.port(1).device(0x28de, 0x2400, "", "Camera"));
        devices.extend([slow, fast]);
    }
    let found = units(&devices, &[]);
    assert_eq!(found.iter().map(|unit| unit.members.len()).collect::<Vec<_>>(), [4, 4], "{found:?}");
    // Two numbers that each stand for a whole headset are never pieces of one.
    let quests = [port(1).device(0x2833, 0x0183, "A", "Quest 2"), port(2).device(0x2833, 0x5013, "B", "Quest 3")];
    assert_eq!(names(&quests), ["Meta Quest 2", "Meta Quest 3"]);
}

#[test]
fn a_headset_without_a_tracking_part_gets_the_nearest() {
    let (slow, fast) = (port(3).hub(0x1111, 0x0002), port(4).hub(0x1111, 0x0003));
    let mut devices = vec![
        slow.port(1).device(0x28de, 0x2300, "LHR-00000005", "LHR"),
        fast.port(1).device(0x28de, 0x2400, "CAMERA-5", "Camera"),
        slow,
        fast,
    ];
    let index = pair("Valve Index", "valve_index/CAMERA-5");
    assert_eq!(found(&devices, &[]), std::slice::from_ref(&index));
    // One in the PC's own socket can't be in a headset, also when it's the only one.
    let tracker = pair("SteamVR tracker or controller", "steamvr_tracked/LHR-00000001");
    devices.push(port(5).device(0x28de, 0x2300, "LHR-00000001", "LHR"));
    assert_eq!(found(&devices, &[]), [index.clone(), tracker.clone()]);
    devices.remove(0);
    let units = units(&devices, &[]);
    assert_eq!((units.len(), units[0].usb(&devices).iter().any(|id| id.to_string() == "28DE:2300")), (2, false));
}

#[test]
fn a_charging_tracker_does_not_take_the_place_of_a_headsets_part() {
    // Everything is on one hub on the desk, and the headset's own hubs aren't known.
    let desk = port(2).hub(0x0a05, 0x7211);
    let outer = desk.port(1).hub(0x1111, 0x0001);
    let inner = outer.port(1).hub(0x1111, 0x0002);
    let devices = vec![
        desk.port(3).device(0x28de, 0x2300, "LHR-00000001", "LHR"),
        inner.port(1).device(0x0bb4, 0x0309, "BOARD-7", "VIVE Pro"),
        outer.port(2).device(0x28de, 0x2300, "LHR-00000007", "LHR"),
        desk,
        outer,
        inner,
    ];
    let tracker = pair("SteamVR tracker or controller", "steamvr_tracked/LHR-00000001");
    assert_eq!(found(&devices, &[]), [pair("HTC Vive Pro", "htc_vive_pro/BOARD-7"), tracker]);
}

#[test]
fn a_vive_pro_takes_its_parts_from_behind_its_hubs() {
    let desk = port(2).hub(0x0a05, 0x7211);
    let outer = desk.port(1).hub(0x0bb4, 0x2210);
    let inner = outer.port(1).hub(0x0424, 0x2514);
    let devices = vec![
        // What is next to it on the desk isn't a part of it, although the hub there has everything behind it.
        desk.port(3).device(0x28de, 0x2300, "LHR-00000001", "LHR"),
        desk.port(4).device(0x28de, 0x2102, "RADIO-1", "Valve VR Radio & HMD Mic"),
        outer.port(2).device(0x28de, 0x2300, "LHR-00000007", "LHR"),
        inner.port(1).device(0x0bb4, 0x0309, "BOARD-7", "VIVE Pro"),
        inner.port(2).device(0x0bb4, 0x030b, "", "VIVE Pro Audio"),
        desk,
        inner,
        outer,
    ];
    let mut found = found(&devices, &[]);
    found.sort();
    let tracker = pair("SteamVR tracker or controller", "steamvr_tracked/LHR-00000001");
    let receiver = pair("SteamVR wireless receiver", "steamvr_radio/RADIO-1");
    assert_eq!(found, [pair("HTC Vive Pro", "htc_vive_pro/LHR-00000007"), tracker, receiver]);
}

#[test]
fn a_tracker_in_the_socket_of_an_index_is_not_a_part_of_it() {
    let own_hub = port(3).hub(0x28de, 0x2613);
    let devices = vec![
        own_hub.port(1).device(0x28de, 0x2300, "LHR-00000005", "LHR"),
        own_hub.port(2).device(0x28de, 0x2102, "RADIO-5", "Valve VR Radio & HMD Mic"),
        own_hub.port(4).device(0x28de, 0x2300, "LHR-00000009", "LHR"),
        own_hub,
    ];
    assert_eq!(names(&devices), ["SteamVR tracker or controller", "Valve Index"]);
}

#[test]
fn a_mixed_reality_headset_is_put_together_by_its_container() {
    let devices = visor(&port(7), &port(17));
    let found = units(&devices, &[]);
    let [headset] = &found[..] else { panic!("{found:?}") };
    assert_eq!((headset.name.as_str(), headset.vendor.as_str()), ("Dell Visor", "Dell"));
    assert_eq!(headset.key(&devices), "wmr/VISOR-0001");
    assert_eq!(headset.members.len(), 4);
}

#[test]
fn a_mixed_reality_headset_of_an_unknown_maker_is_still_one() {
    let mut devices = visor(&port(7), &port(17));
    devices[1] = port(8).device(0x9999, 0x0001, "", "Strange").within(VISOR);
    assert_eq!(found(&devices, &[]), [pair("Windows Mixed Reality headset", "wmr/SENSORS-0001")]);
}

#[test]
fn without_container_ids_a_mixed_reality_headset_is_still_one() {
    let devices: Vec<Device> = visor(&port(7), &port(17)).into_iter().map(|device| Device { container: None, ..device }).collect();
    let found = units(&devices, &[]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].usb(&devices)[..2], [UsbId { vid: 0x413c, pid: 0xb0d5 }, UsbId { vid: 0x045e, pid: 0x0659 }]);
}

#[test]
fn a_headset_without_a_serial_number_is_known_by_its_port() {
    let devices = vec![port(1).device(0x054c, 0x0cde, "", "PlayStation VR2")];
    assert_eq!(found(&devices, &[]), [pair("PlayStation VR2", "playstation_vr2/port-0.0000-0.1")]);
}

#[test]
fn two_identical_receivers_are_two_things() {
    let dongle = |number, serial| port(number).device(0x28de, 0x2101, serial, "Watchman Dongle");
    let devices = vec![dongle(1, "AAAAAAAAAA"), dongle(2, "BBBBBBBBBB")];
    let found = units(&devices, &[]);
    assert_eq!(found.iter().map(|unit| unit.key(&devices)).collect::<Vec<_>>(), ["steamvr_radio/AAAAAAAAAA", "steamvr_radio/BBBBBBBBBB"]);
}

#[test]
fn a_headset_connected_like_a_phone_says_its_model() {
    let quest = port(4).device(0x2833, 0x5013, "QUEST-3", "Quest 3");
    let newer = port(5).device(0x2833, 0x6fff, "QUEST-9", "Quest 9");
    let pico = port(6).device(0x2d40, 0x00b7, "PICO-4", "PICO 4");
    assert_eq!(names(&[quest, newer, pico]), ["Meta Quest 3", "Meta Quest 9", "PICO 4"]);
}

#[test]
fn a_bluetooth_controller_is_known_by_its_address() {
    let controller = Device {
        instance: r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002045E_PID&065B\8&1&0&001122AABBCC_C00000000".into(),
        id: UsbId { vid: 0x045e, pid: 0x065b },
        name: Some("Motion controller - Right".into()),
        port: None,
        ..port(1).device(0, 0, "", "")
    };
    let devices = [controller];
    let found = units(&devices, &[]);
    assert_eq!(found[0].key(&devices), "wmr_controller/001122AABBCC");
    assert_eq!((found[0].name.as_str(), found[0].kind), ("Windows Mixed Reality controller (right)", HardwareKind::Controller));
    assert_eq!(found[0].serial(&devices), None, "an address isn't a serial number");
}

#[test]
fn a_driver_makes_an_unknown_device_a_headset() {
    let devices = vec![
        port(1).device(0x1234, 0x0001, "GOGGLES-1", "Wonder Goggles"),
        port(2).device(0x1234, 0x0002, "", "Something else of theirs"),
        port(3).device(0x5678, 0x0001, "", "Mouse"),
    ];
    assert_eq!(found(&devices, &[]), []);
    let exact = [driver("wonder", &["1234.0001"])];
    assert_eq!(found(&devices, &exact), [pair("Wonder Goggles", "usb-1234-0001/GOGGLES-1")]);
    assert_eq!(found(&devices, &[driver("always", &["*.*"])]), [], "that says nothing about a device");
}

#[test]
fn the_devices_of_an_unknown_headset_are_brought_together() {
    let hub = port(1).hub(0x1234, 0x0009).within(0x77);
    let devices = vec![
        hub.port(1).device(0x1234, 0x0002, "", "").within(0x77),
        hub.port(2).device(0x1234, 0x0001, "GOGGLES-1", "Wonder Goggles").within(0x77),
        hub,
    ];
    assert_eq!(found(&devices, &[driver("wonder", &["1234.0001", "1234.*"])]), [pair("Wonder Goggles", "usb-1234-0001/GOGGLES-1")]);
    // Without knowing which is which the name still comes from the one that has one.
    assert_eq!(found(&devices, &[driver("wonder", &["1234.*"])])[0].0, "Wonder Goggles");
}

#[test]
fn what_is_only_a_part_is_never_a_headset() {
    let oculus = [driver("oculus", &["2833.*"])];
    let devices = vec![
        port(1).device(0x2833, 0x0211, "", "Rift Sensor"),
        port(2).device(0x2833, 0x0330, "", "Rift Audio"),
        port(3).device(0x2833, 0x0081, "", "Bootloader"),
    ];
    let found = units(&devices, &oculus);
    assert_eq!(found.iter().map(|unit| (unit.name.as_str(), unit.kind)).collect::<Vec<_>>(), [("Oculus Rift sensor", HardwareKind::Other)]);
}

#[test]
fn a_programming_adapter_is_not_a_headset() {
    // SteamVR's lighthouse driver claims everything with Keil's number.
    let devices = vec![port(1).device(0xc251, 0xf001, "", "CMSIS-DAP")];
    assert_eq!(found(&devices, &[driver("lighthouse", &["28DE.2000", "C251.*"])]), []);
}

#[test]
fn other_devices_of_a_driver_are_listed_as_such() {
    let mut gloves = driver("gloves", &[]);
    gloves.other_presence = vec!["1234.0001".into()];
    let devices = vec![port(1).device(0x1234, 0x0001, "", "")];
    let found = units(&devices, &[gloves]);
    assert_eq!((found[0].name.as_str(), found[0].kind), ("unknown device 1234:0001", HardwareKind::Other));
}

#[test]
fn hubs_that_go_in_circles_do_no_harm() {
    let mut devices = vive(&port(6), "LHR-00000001");
    let (first, second) = (devices[3].instance.clone(), devices[6].instance.clone());
    devices[3].parent = Some(second);
    devices[6].parent = Some(first);
    assert_eq!(names(&devices), ["HTC Vive"]);
}
