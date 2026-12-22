use super::*;
use crate::testing::{container, display, nvidia, on_desktop, VISOR};

fn wish<'a>(slug: &str, name: &'a str, housing: u128) -> Wish<'a> {
    let product = products::all().find(|product| product.name == slug).unwrap();
    Wish { name, product: Some(product), containers: container(housing).into_iter().collect() }
}

fn vive() -> Wish<'static> {
    wish("HTC Vive", "HTC Vive", 0)
}

fn visor() -> Wish<'static> {
    wish("Dell Visor", "Dell Visor", VISOR)
}

/// A headset that isn't in the table.
fn stranger(housing: u128) -> Wish<'static> {
    Wish { name: "Wonder Goggles", product: None, containers: container(housing).into_iter().collect() }
}

fn states(wishes: &[Wish], displays: &[Display]) -> Vec<PanelState> {
    assign(wishes, displays).found.iter().map(|found| found.map_or(PanelState::Missing, |i| displays[i].state())).collect()
}

fn direct_mode() -> PanelState {
    PanelState::DirectMode { vendor: "NVIDIA".into() }
}

/// The trap: a Visor whose data was replaced, so that SteamVR takes it for a Vive.
/// Windows still has its name from the factory.
fn disguised_visor(reach: Reach) -> Display {
    Display { alias: edid("HVRAA01"), container: container(VISOR), headset: true, ..display("DEL7FCE", reach) }
}

fn edid(name: &str) -> Option<EdidId> {
    crate::edid::from_windows_name(name)
}

#[test]
fn a_vive_on_the_desktop_is_found_among_other_monitors() {
    let displays = [on_desktop("MON0001", 1), on_desktop("HVRAA01", 2), on_desktop("MON0002", 3)];
    let PanelState::Desktop { monitor, refresh_hz, .. } = &states(&[vive()], &displays)[0] else { panic!("not found") };
    assert_eq!((monitor.as_str(), *refresh_hz), (r"\\.\DISPLAY2", 90.0));
}

#[test]
fn a_display_that_only_the_graphics_driver_knows_is_in_direct_mode() {
    let windows = [on_desktop("MON0001", 1), on_desktop("MON0002", 2)];
    let all = [nvidia("MON0001", 0), nvidia("HVRAA01", 0), nvidia("MON0002", 0)];
    let hidden = hidden(&all, &windows);
    assert_eq!(hidden.len(), 1);
    assert_eq!(states(&[vive()], &[windows.to_vec(), hidden].concat()), [direct_mode()]);
}

#[test]
fn one_of_two_equal_monitors_can_be_hidden() {
    let windows = [on_desktop("MON0001", 1)];
    assert_eq!(hidden(&[nvidia("MON0001", 0), nvidia("MON0001", 0)], &windows).len(), 1);
}

#[test]
fn a_display_kept_off_the_desktop_is_found() {
    let displays = [display("DEL7FCE", Reach::Reserved { target: 7 })];
    assert_eq!(states(&[visor()], &displays), [PanelState::Reserved { target: 7 }]);
}

#[test]
fn a_display_windows_does_not_use_counts_as_missing() {
    let displays = [display("HVRAA01", Reach::Off)];
    assert_eq!(assign(&[vive()], &displays).found, [Some(0)]);
    assert_eq!(states(&[vive()], &displays), [PanelState::Missing]);
}

#[test]
fn a_display_that_only_repeats_a_monitor_counts_as_missing() {
    // Drawing on it would cover the monitor on the desk as well.
    let displays = [on_desktop("MON0001", 1), display("HVRAA01", Reach::Copy { monitor: r"\\.\DISPLAY1".into() })];
    assert_eq!(assign(&[vive()], &displays).found, [Some(1)]);
    assert_eq!(states(&[vive()], &displays), [PanelState::Missing]);
}

#[test]
fn a_vive_does_not_take_the_display_of_a_visor_that_calls_itself_a_vive() {
    // The Vive's video cable is out, the Visor's is in.
    let displays = [on_desktop("MON0001", 1), disguised_visor(Reach::Off)];
    let both = assign(&[vive(), visor()], &displays);
    assert_eq!(both.found, [None, Some(1)]);
    assert_eq!(both.doubts, [""; 0]);
    // Even if the Visor's USB cable is out as well, its display doesn't become the Vive's.
    assert_eq!(assign(&[vive()], &displays).found, [None]);
}

#[test]
fn the_trap_also_holds_in_direct_mode() {
    // NVIDIA's driver only has the replaced data. The housing in it tells them apart.
    let displays = hidden(&[nvidia("HVRAA01", VISOR)], &[on_desktop("MON0001", 1)]);
    let only_vive = assign(&[vive()], &displays);
    assert_eq!(only_vive.found, [None]);
    assert!(only_vive.doubts[0].contains("another housing"), "{:?}", only_vive.doubts);
    let both = assign(&[vive(), visor()], &displays);
    assert!(both.doubts.len() == 1 && both.doubts[0].contains("in the Dell Visor"), "{:?}", both.doubts);
    assert_eq!(states(&[vive(), visor()], &displays), [PanelState::Missing, direct_mode()]);
}

#[test]
fn a_housing_nobody_knows_is_no_reason_to_refuse_an_index_its_display() {
    // Nobody has looked whether an Index says the same on both cables.
    let index = || wish("Valve Index", "Valve Index", 0x1111);
    let displays = hidden(&[nvidia("VLV91A8", 0x2222)], &[on_desktop("MON0001", 1)]);
    let alone = assign(&[index()], &displays);
    assert_eq!((alone.found, alone.doubts), (vec![Some(0)], vec![]));
    // It stays undecided between two.
    let displays = [Display { container: container(0x2222), ..on_desktop("VLV91A8", 2) }];
    let two = assign(&[index(), index()], &displays);
    assert_eq!((two.found, two.doubts.len()), (vec![None, None], 1));
    // A headset that is in this housing gets it all the same.
    let displays = [Display { container: container(VISOR), ..on_desktop("VLV91A8", 2) }];
    let disguised = assign(&[index(), visor()], &displays);
    assert_eq!(disguised.found, [None, Some(0)]);
    assert!(disguised.doubts[0].contains("in the Dell Visor"), "{:?}", disguised.doubts);
}

#[test]
fn a_disguised_visor_on_the_desktop_does_not_stand_in_for_a_hidden_vive() {
    let reach = on_desktop("DEL7FCE", 2).reach;
    let windows = [disguised_visor(reach)];
    let hidden = hidden(&[nvidia("HVRAA01", 0), nvidia("HVRAA01", VISOR)], &windows);
    assert_eq!(hidden.len(), 1, "only the Vive is hidden");
    let displays = [windows.to_vec(), hidden].concat();
    let states = states(&[vive(), visor()], &displays);
    assert_eq!(states[0], direct_mode());
    assert!(matches!(states[1], PanelState::Desktop { .. }));
}

#[test]
fn two_vives_and_one_display_are_left_undecided() {
    let displays = [on_desktop("HVRAA01", 2)];
    let result = assign(&[wish("HTC Vive", "Vive A", 0), wish("HTC Vive", "Vive B", 0)], &displays);
    assert_eq!(result.found, [None, None]);
    assert_eq!(result.doubts.len(), 1, "said once: {:?}", result.doubts);
    assert!(result.doubts[0].contains("Vive A and Vive B"), "{:?}", result.doubts);
}

#[test]
fn one_vive_and_two_displays_are_left_undecided() {
    let displays = [on_desktop("HVRAA01", 2), on_desktop("HVRAA01", 3)];
    let result = assign(&[vive()], &displays);
    assert_eq!((&result.found[..], result.doubts.len()), (&[None][..], 1));
}

#[test]
fn two_vives_that_are_both_hidden_are_both_in_direct_mode() {
    let displays = hidden(&[nvidia("HVRAA01", 0), nvidia("HVRAA01", 0)], &[]);
    let result = assign(&[vive(), vive()], &displays);
    assert_eq!(result.found, [Some(0), Some(1)]);
    assert_eq!(result.doubts, [""; 0]);
}

#[test]
fn an_unknown_headset_gets_the_one_headset_display_that_is_left() {
    let mut new = display("WND0001", Reach::Reserved { target: 3 });
    new.headset = true;
    let displays = [on_desktop("MON0001", 1), on_desktop("HVRAA01", 2), new];
    assert_eq!(assign(&[stranger(0)], &displays).found, [Some(2)]);
    assert_eq!(assign(&[vive(), stranger(0)], &displays).found, [Some(1), Some(2)]);
}

#[test]
fn an_unknown_headset_does_not_take_a_plain_monitor_or_a_known_headsets_display() {
    let vives = Display { headset: true, ..on_desktop("HVRAA01", 2) };
    assert_eq!(assign(&[stranger(0)], &[on_desktop("MON0001", 1), vives]).found, [None]);
}

#[test]
fn an_unknown_headset_is_recognized_by_its_housing() {
    let mut new = display("WND0001", Reach::Reserved { target: 3 });
    new.container = container(0x4242);
    assert_eq!(assign(&[stranger(0x4242)], &[new.clone()]).found, [Some(0)]);
    assert_eq!(assign(&[stranger(0x4343)], &[new]).found, [None]);
}

#[test]
fn a_known_headset_does_not_take_whatever_is_left() {
    let other = Display { headset: true, ..display("WND0001", Reach::Reserved { target: 3 }) };
    assert_eq!(assign(&[vive()], &[other]).found, [None]);
}
