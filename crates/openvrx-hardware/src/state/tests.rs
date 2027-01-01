use super::*;
use crate::drivers::tests::driver;
use crate::testing::{display, nvidia, on_desktop, port, receivers_and_tracker, visor, vive, FakePc};
use crate::scan::Problem;
use openvrx_core::hardware::DriverMatch;

/// SteamVR's own driver is installed, and nothing else.
fn lighthouse() -> Drivers {
    let driver = driver("lighthouse", &["28DE.2000", "28DE.2012", "28DE.2101", "28DE.2300", "C251.*"]);
    Drivers { usable: vec![driver], broken: Vec::new() }
}

/// A look at the devices, with the displays only where they are needed.
fn look(state: &mut State, pc: &mut FakePc) -> Option<HardwareChange> {
    state.look(pc, How::default()).unwrap()
}

/// A look at everything.
fn look_at_all(state: &mut State, pc: &mut FakePc) -> Option<HardwareChange> {
    state.look(pc, How { displays: true, patient: false }).unwrap()
}

/// The look after something was plugged in.
fn look_patiently(state: &mut State, pc: &mut FakePc) -> Option<HardwareChange> {
    state.look(pc, How { displays: false, patient: true }).unwrap()
}

/// A PC with a Vive in direct mode, receivers and a monitor.
fn desk() -> FakePc {
    FakePc {
        devices: [vive(&port(6), "LHR-00000001"), receivers_and_tracker(&port(14))].concat(),
        displays: vec![on_desktop("MON0001", 1)],
        nvidia: vec![nvidia("MON0001", 0), nvidia("HVRAA01", 0)],
        ..FakePc::default()
    }
}

fn keys(items: &[HardwareItem]) -> Vec<&str> {
    items.iter().map(|item| item.key.as_str()).collect()
}

#[test]
fn the_first_look_reports_everything_as_new() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    let change = look(&mut state, &mut pc).unwrap();
    assert_eq!(change.report.generation, 1);
    assert_eq!(change.appeared, change.report.items);
    assert_eq!(change.vanished, []);

    let headset = &change.report.items[0];
    assert_eq!((headset.key.as_str(), headset.serial.as_deref()), ("htc_vive/LHR-00000001", Some("LHR-00000001")));
    assert_eq!(headset.panel, PanelState::DirectMode { vendor: "NVIDIA".into() });
    assert_eq!(headset.display.map(|id| id.to_string()).as_deref(), Some("HVR:AA01"), "the drivers of the first Vive don't name it");
    assert!(matches!(&headset.driver, DriverMatch::Installed { name, path } if name == "lighthouse" && path.ends_with("lighthouse")));
    assert_eq!(change.report.items.len(), 5, "and four others, which have no display");
    assert!(change.report.items[1..].iter().all(|item| item.panel == PanelState::NotNeeded));
}

#[test]
fn an_empty_pc_is_reported_once() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    assert_eq!(look(&mut state, &mut pc).unwrap().report, HardwareReport { items: vec![], generation: 1 });
    assert_eq!(look(&mut state, &mut pc), None);
    assert_eq!(pc.searches, 0, "no headset, no need to wake the graphics card");
}

#[test]
fn nothing_is_said_while_nothing_changes() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    look(&mut state, &mut pc).unwrap();
    pc.devices.reverse();
    assert_eq!(look(&mut state, &mut pc), None, "Windows may list the same things in another order");
    assert_eq!(state.report().generation, 1);
    assert!(!state.displays_have_changed(&mut pc));
    assert_eq!(pc.searches, 1, "the same headsets have the same displays");
}

#[test]
fn unplugging_and_plugging_in_names_what_it_was() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    look(&mut state, &mut pc).unwrap();
    let everything = std::mem::replace(&mut pc.devices, receivers_and_tracker(&port(14)));
    let gone = look(&mut state, &mut pc).unwrap();
    assert_eq!((keys(&gone.vanished), gone.appeared.len()), (vec!["htc_vive/LHR-00000001"], 0));
    assert_eq!(gone.vanished[0].name, "HTC Vive");
    assert_eq!(gone.report.generation, 2);
    pc.displays.clear();
    assert!(!state.displays_have_changed(&mut pc), "without a headset a monitor doesn't matter");

    pc.devices = everything;
    let back = look(&mut state, &mut pc).unwrap();
    assert_eq!((keys(&back.appeared), back.vanished.len()), (vec!["htc_vive/LHR-00000001"], 0));
}

#[test]
fn a_headset_that_arrives_in_pieces_keeps_its_key() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    let whole = vive(&port(6), "LHR-00000001");
    pc.devices = whole.iter().filter(|device| device.id.to_string() != "28DE:2000").cloned().collect();
    let first = look(&mut state, &mut pc).unwrap();
    assert_eq!(keys(&first.report.items), ["htc_vive/B00000001"]);

    pc.devices = whole;
    let complete = look(&mut state, &mut pc).unwrap();
    assert_eq!((complete.appeared.len(), complete.vanished.len()), (0, 0), "it's the same headset");
    assert_eq!(keys(&complete.report.items), ["htc_vive/B00000001"]);
    assert_eq!(complete.report.items[0].serial.as_deref(), Some("LHR-00000001"));
}

#[test]
fn a_headset_that_is_still_arriving_is_not_called_broken() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    look(&mut state, &mut pc).unwrap();
    // As seen with a real one: the main board is there a second before the cameras.
    let mut whole = visor(&port(7), &port(17));
    let cameras = whole.remove(0);
    assert_eq!(cameras.id.to_string(), "045E:0659");
    pc.devices = whole;
    pc.displays = vec![display("DEL7FCE", Reach::Reserved { target: 9 })];
    assert_eq!(look_patiently(&mut state, &mut pc), None);
    assert!(state.is_waiting());

    pc.devices.push(cameras);
    let change = look_patiently(&mut state, &mut pc).unwrap();
    assert_eq!((keys(&change.appeared), state.is_waiting()), (vec!["wmr/VISOR-0001"], false));
    assert_eq!(change.report.items[0].usb.len(), 4);
}

#[test]
fn what_never_arrives_is_reported_in_the_end() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    look(&mut state, &mut pc).unwrap();
    pc.devices = [vive(&port(6), "LHR-00000001"), receivers_and_tracker(&port(14))].concat();
    let change = look_patiently(&mut state, &mut pc).unwrap();
    assert_eq!((change.appeared.len(), state.is_waiting()), (4, true), "only the headset has to wait, for its display");
    let drivers = state.use_drivers(&mut pc, lighthouse()).unwrap();
    assert_eq!((drivers.appeared.len(), state.is_waiting()), (0, true));

    let change = look_at_all(&mut state, &mut pc).unwrap();
    assert_eq!((keys(&change.appeared), state.is_waiting()), (vec!["htc_vive/LHR-00000001"], false));
    assert_eq!(change.appeared[0].panel, PanelState::Missing);
}

#[test]
fn a_known_headset_that_loses_something_is_reported_at_once() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    look(&mut state, &mut pc).unwrap();
    pc.nvidia.pop();
    let change = state.look(&mut pc, How { displays: true, patient: true }).unwrap().unwrap();
    assert_eq!((&change.report.items[0].panel, state.is_waiting()), (&PanelState::Missing, false));
}

#[test]
fn another_headset_in_the_same_socket_is_another_headset() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    pc.devices = vive(&port(6), "LHR-00000001");
    look(&mut state, &mut pc).unwrap();
    pc.devices = vive(&port(6), "LHR-00000002");
    let change = look(&mut state, &mut pc).unwrap();
    assert_eq!((keys(&change.vanished), keys(&change.appeared)), (vec!["htc_vive/LHR-00000001"], vec!["htc_vive/LHR-00000002"]));
}

#[test]
fn equal_serial_numbers_do_not_make_equal_keys() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    pc.devices = vec![port(1).device(0x28de, 0x2101, "SAME", ""), port(2).device(0x28de, 0x2102, "SAME", "")];
    let change = look(&mut state, &mut pc).unwrap();
    assert_eq!(keys(&change.report.items), ["steamvr_radio/SAME", "steamvr_radio/SAME+"]);
}

#[test]
fn a_newcomer_never_takes_the_key_of_something_known() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    let (newcomer, known) = (port(1).device(0x28de, 0x2101, "SAME", ""), port(2).device(0x28de, 0x2102, "SAME", ""));
    pc.devices = vec![known.clone()];
    look(&mut state, &mut pc).unwrap();
    pc.devices = vec![newcomer, known];
    let change = look(&mut state, &mut pc).unwrap();
    assert_eq!((keys(&change.appeared), change.vanished.len()), (vec!["steamvr_radio/SAME+"], 0));
    assert_eq!(change.appeared[0].usb[0].to_string(), "28DE:2101", "Windows lists it first, but it came second");
}

#[test]
fn the_display_is_followed_when_asked_to() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    look(&mut state, &mut pc).unwrap();
    assert!(!state.displays_have_changed(&mut pc));

    // The user switches direct mode off.
    pc.displays.push(on_desktop("HVRAA01", 3));
    assert!(state.displays_have_changed(&mut pc));
    assert_eq!(look(&mut state, &mut pc), None, "nobody asked for the displays");
    let change = look_at_all(&mut state, &mut pc).unwrap();
    assert!(matches!(&change.report.items[0].panel, PanelState::Desktop { monitor, .. } if monitor == r"\\.\DISPLAY3"));
    assert_eq!((change.appeared.len(), change.vanished.len()), (0, 0));
    assert!(!state.displays_have_changed(&mut pc));
    assert_eq!(pc.searches, 1, "Windows knows every display that matters now");

    // The video cable comes out.
    pc.displays.pop();
    pc.nvidia.pop();
    assert!(state.displays_have_changed(&mut pc));
    let change = look_at_all(&mut state, &mut pc).unwrap();
    assert_eq!(change.report.items[0].panel, PanelState::Missing);

    // And in again. With direct mode on, only the graphics driver sees that.
    pc.nvidia.push(nvidia("HVRAA01", 0));
    assert!(state.displays_have_changed(&mut pc));
}

#[test]
fn a_change_while_looking_is_not_lost() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    // Asking the graphics driver takes a while, and in that time the display arrives on the desktop.
    pc.meanwhile = Some(vec![on_desktop("MON0001", 1), on_desktop("HVRAA01", 3)]);
    look(&mut state, &mut pc).unwrap();
    assert!(state.displays_have_changed(&mut pc));
    let change = look_at_all(&mut state, &mut pc).unwrap();
    assert!(matches!(change.report.items[0].panel, PanelState::Desktop { .. }));
    assert!(!state.displays_have_changed(&mut pc));
}

#[test]
fn displays_that_windows_does_not_tell_about_stay_what_they_were() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    pc.displays.push(on_desktop("HVRAA01", 3));
    let before = look(&mut state, &mut pc).unwrap().report.items[0].panel.clone();
    assert!(matches!(before, PanelState::Desktop { .. }));

    pc.blind = true;
    assert!(!state.displays_have_changed(&mut pc), "no answer is no change");
    assert_eq!(look_at_all(&mut state, &mut pc), None);
    assert_eq!((state.notes.len(), pc.searches), (1, 0), "an empty list would have made it look like direct mode");
    assert!(!state.displays_have_changed(&mut pc), "asking again and again is no use");

    // The answer can be the same as before, but something may have been missed: look.
    pc.blind = false;
    assert!(state.displays_have_changed(&mut pc));
    assert_eq!(look_at_all(&mut state, &mut pc), None);
    assert!(state.notes.is_empty() && !state.displays_have_changed(&mut pc));
}

#[test]
fn the_displays_are_looked_at_when_another_headset_appears() {
    let (mut state, mut pc) = (State::default(), desk());
    look(&mut state, &mut pc).unwrap();
    pc.devices.extend(visor(&port(7), &port(17)));
    pc.displays.push(display("DEL7FCE", Reach::Reserved { target: 9 }));
    let change = look(&mut state, &mut pc).unwrap();
    let visor = change.appeared.iter().find(|item| item.name == "Dell Visor").unwrap();
    assert_eq!(visor.panel, PanelState::Reserved { target: 9 });
}

#[test]
fn a_headset_that_gets_its_pictures_by_usb_needs_no_display() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    pc.devices = vec![port(4).device(0x2833, 0x5013, "QUEST-3", "Quest 3")];
    let change = look(&mut state, &mut pc).unwrap();
    assert_eq!(change.report.items[0].panel, PanelState::NotNeeded);
    pc.displays.push(on_desktop("MON0001", 1));
    assert!(!state.displays_have_changed(&mut pc));
    assert_eq!(pc.searches, 0);
}

#[test]
fn installing_a_driver_changes_the_report_without_a_look() {
    let (mut state, mut pc) = (State::default(), desk());
    look(&mut state, &mut pc).unwrap();
    assert!(matches!(&state.report().items[0].driver, DriverMatch::Missing { name, .. } if name == "lighthouse"));
    let looks = pc.looks;
    let change = state.use_drivers(&mut pc, lighthouse()).unwrap();
    assert!(matches!(&change.report.items[0].driver, DriverMatch::Installed { name, .. } if name == "lighthouse"));
    assert_eq!((change.appeared.len(), change.vanished.len(), pc.looks), (0, 0, looks));
    assert_eq!(state.use_drivers(&mut pc, lighthouse()), None);
}

#[test]
fn a_failed_look_leaves_everything_as_it_was() {
    let (mut state, mut pc) = (State::default(), desk());
    look(&mut state, &mut pc).unwrap();
    let before = state.report().clone();
    pc.broken = true;
    assert!(state.look(&mut pc, How::default()).is_err());
    assert_eq!(*state.report(), before);
}

#[test]
fn headsets_come_first() {
    let (mut state, mut pc) = (State::default(), desk());
    let change = look(&mut state, &mut pc).unwrap();
    let kinds: Vec<HardwareKind> = change.report.items.iter().map(|item| item.kind).collect();
    assert_eq!(kinds, [HardwareKind::Headset, HardwareKind::Tracker, HardwareKind::Receiver, HardwareKind::Receiver, HardwareKind::Receiver]);
}

#[test]
fn a_display_that_is_there_but_of_no_use_is_noted() {
    let (mut state, mut pc) = (State::new(lighthouse()), desk());
    for (reach, word) in [(Reach::Off, "doesn't use"), (Reach::Copy { monitor: r"\\.\DISPLAY1".into() }, "repeats")] {
        pc.displays = vec![on_desktop("MON0001", 1), display("HVRAA01", reach)];
        look_at_all(&mut state, &mut pc);
        assert_eq!(state.report().items[0].panel, PanelState::Missing);
        assert!(state.notes.len() == 1 && state.notes[0].contains(word), "{:?}", state.notes);
    }
}

#[test]
fn doubts_and_problems_are_noted_until_they_are_over() {
    let (mut state, mut pc) = (State::default(), FakePc::default());
    pc.devices = [vive(&port(6), "LHR-00000001"), vive(&port(7), "LHR-00000002")].concat();
    pc.devices[0].problem = Some(Problem::Code(43));
    pc.displays = vec![on_desktop("HVRAA01", 2)];
    look(&mut state, &mut pc).unwrap();
    assert_eq!(state.notes.len(), 2, "{:?}", state.notes);
    assert!(state.notes.iter().any(|note| note.contains("code 43")));
    pc.devices = vive(&port(6), "LHR-00000001");
    look(&mut state, &mut pc).unwrap();
    assert_eq!(state.notes, [""; 0]);
}
