//! How drivers start, fail and end.
#![cfg(any(windows, target_os = "linux"))]

mod common;

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use common::{library, wait_until, Place};
use openvrx_core::RuntimeEvent;
use openvrx_drivers::{DriverError, DriverState, Reason, Situation};
#[cfg(windows)]
use windows_sys::Win32::Foundation::FreeLibrary;
#[cfg(windows)]
use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

#[test]
fn a_driver_that_takes_long_holds_up_nobody_but_drivers() {
    let place = Place::new("a_driver_that_takes_long_holds_up_nobody_but_drivers");
    place.install("slow", "");
    place.install("quick", "");
    let started = place.start();
    started.set("slow", "init_seconds", 0.8f32);
    let start = Instant::now();
    started.add("slow");
    started.add("quick");
    assert!(start.elapsed() < Duration::from_millis(300), "starting took {:?}", start.elapsed());
    started.wait_for("slow", DriverState::Starting);
    let quick = started.status("quick");
    assert_eq!((quick.state, quick.message.as_str()), (DriverState::Waiting, "it is waiting for other drivers to start"));
    started.wait_for("quick", DriverState::Running);
    assert_eq!(started.status("slow").state, DriverState::Running, "it came first");
    assert!(start.elapsed() > Duration::from_millis(700));
}

#[test]
fn a_driver_that_waits_can_still_be_called_off() {
    let place = Place::new("a_driver_that_waits_can_still_be_called_off");
    place.install("slow", "");
    place.install("quick", "");
    let started = place.start();
    started.set("slow", "init_seconds", 0.5f32);
    started.add("slow");
    started.add("quick");
    started.wait_for("slow", DriverState::Starting);
    let start = Instant::now();
    assert!(started.runtime.remove_provider("quick"));
    assert!(start.elapsed() < Duration::from_millis(300), "it doesn't have to wait for its turn to be stopped");
    started.wait_for("slow", DriverState::Running);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(started.status("quick").state, DriverState::Stopped);
    assert!(started.log("quick").is_empty(), "its code never ran");
}

#[test]
fn a_driver_that_fails_says_why_and_gets_another_try() {
    let place = Place::new("a_driver_that_fails_says_why_and_gets_another_try");
    place.install("mine", "");
    let started = place.start();
    let mut events = started.runtime.events().subscribe();
    started.set("mine", "init_error", 108);
    started.set("mine", "devices", "left");
    started.add("mine");
    started.wait_for("mine", DriverState::Failed);
    let expected = "its headset isn't connected (error 108)";
    assert_eq!(started.status("mine").message, expected);
    let is_it = |event| matches!(event, RuntimeEvent::ProviderUnused { provider, message } if provider == "mine" && message == expected);
    wait_until("the runtime is told", || events.try_recv().is_ok_and(is_it));

    started.set("mine", "init_error", 0);
    assert!(started.runtime.rescan().is_empty());
    started.wait_for("mine", DriverState::Running);
    started.device("mine-left");
    started.assert_checked("mine", 95);
}

#[test]
fn an_update_starts_what_should_run_and_stops_what_was_turned_off() {
    let place = Place::new("an_update_starts_what_should_run_and_stops_what_was_turned_off");
    for name in ["always", "broken", "first"] {
        place.install(name, "\"alwaysActivate\": true");
    }
    place.install("guest", "");
    place.install("shy", "");
    let started = place.start();
    started.set("first", "loadPriority", 10);
    started.set("broken", "init_error", 108);
    started.set("shy", "enable", false);
    let update = |turned_on: &[&str], turned_off: &[&str]| {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect();
        let situation = Situation { turned_on: names(turned_on), turned_off: names(turned_off), ..Situation::default() };
        started.host.update(&started.runtime, &situation)
    };
    let providers = || started.runtime.providers().iter().map(|provider| provider.provider_id().to_owned()).collect::<Vec<_>>();
    let choices = update(&[], &[]);
    assert_eq!(choices.iter().filter(|choice| choice.run).count(), 3);
    assert_eq!(providers(), ["first", "always", "broken"], "in the order in which they start");
    started.wait_for("broken", DriverState::Failed);
    let first_start = started.log("first").len();

    started.set("broken", "init_error", 0);
    update(&["guest", "shy"], &["always"]);
    started.wait_for("broken", DriverState::Running);
    started.wait_for("shy", DriverState::Running);
    // Among other things that it's told it is enabled, now that it runs.
    started.assert_checked("shy", 40);
    assert_eq!(started.status("always").state, DriverState::Stopped);
    assert!(started.status("always").message.contains("it is turned off"), "{}", started.status("always").message);
    assert_eq!(providers(), ["first", "broken", "guest", "shy"]);
    assert_eq!(started.log("first").len(), first_start, "that one was left alone");

    update(&[], &[]);
    // On Linux a driver that was stopped needs a restart of the runtime.
    started.wait_for("always", if cfg!(windows) { DriverState::Running } else { DriverState::Failed });
    assert_eq!(started.status("always").needs_restart, cfg!(not(windows)));
    assert_eq!(started.status("guest").state, DriverState::Running, "nobody needs it any more, but nobody turned it off either");
    assert_eq!(started.status("shy").state, DriverState::Stopped, "that one is off in the settings");
}

#[test]
fn a_driver_without_its_library_is_refused_at_once() {
    let place = Place::new("a_driver_without_its_library_is_refused_at_once");
    let root = place.install_without_library("gone", "\"alwaysActivate\": true");
    place.install_without_library("pictures", "\"resourceOnly\": true");
    let started = place.start();
    let reason = Reason::LibraryMissing(root.join(library("gone")));
    let refused = started.host.provider("gone").err().unwrap();
    assert_eq!(refused, DriverError::NotLoadable { driver: "gone".into(), reason: reason.clone() });
    let choices = started.host.choose(&Situation::default());
    assert!(choices.iter().any(|choice| choice.name == "gone" && !choice.run && choice.reason == reason));
    assert!(started.status("gone").message.contains("has to be installed again"));
    let refused = started.host.provider("pictures").err().unwrap();
    assert_eq!(refused, DriverError::NotLoadable { driver: "pictures".into(), reason: Reason::ResourceOnly });
    assert_eq!(started.host.provider("nobody").err(), Some(DriverError::Unknown("nobody".into())));
}

#[test]
fn a_damaged_library_is_an_error_like_others() {
    let place = Place::new("a_damaged_library_is_an_error_like_others");
    let root = place.install("mine", "");
    std::fs::write(root.join(library("mine")), "not a library").unwrap();
    let started = place.start();
    started.add("mine");
    started.wait_for("mine", DriverState::Failed);
    assert!(started.status("mine").message.contains("damaged"), "{}", started.status("mine").message);
}

#[cfg(windows)]
#[test]
fn a_stopped_driver_is_gone_and_can_start_again() {
    let place = Place::new("a_stopped_driver_is_gone_and_can_start_again");
    let library = place.install("mine", "").join(library("mine"));
    let started = place.start();
    started.set("mine", "devices", "headset left");
    started.set("mine", "display", "panel");
    for round in 0..3 {
        started.run("mine");
        let left = started.device("mine-left");
        started.assert_checked("mine", 100);
        assert!(started.runtime.remove_provider("mine"));
        let status = started.status("mine");
        assert_eq!((status.state, status.device_count), (DriverState::Stopped, 0), "round {round}");
        assert_eq!(status.message, "it isn't running");
        assert!(started.runtime.registry().is_empty() && !left.connected());
        started.time_of("mine", "Cleanup");
        assert!(started.time_of("mine", "Deactivate mine-left") < started.time_of("mine", "Deactivate mine-headset"), "last in, first out");
        // Windows doesn't let anybody move a library that is loaded.
        let aside = library.with_extension("aside");
        std::fs::rename(&library, &aside).unwrap();
        std::fs::rename(&aside, &library).unwrap();
    }
}

#[test]
fn a_function_that_was_put_back_does_no_harm() {
    let place = Place::new("a_function_that_was_put_back_does_no_harm");
    place.install("watcher", "");
    place.install("mine", "");
    let started = place.start();
    started.set("watcher", "hook", "removed");
    started.set("mine", "devices", "left");
    started.run("watcher");
    started.run("mine");
    let left = started.device("mine-left");
    let poses = left.pose_updates();
    wait_until("poses come in spite of the watcher", || left.pose_updates() > poses + 20);

    assert!(started.runtime.remove_provider("watcher"));
    #[cfg(windows)]
    assert_eq!(started.status("watcher").message, "it isn't running", "its library is unloaded");
    let log = started.log("watcher");
    let seen = log.iter().find_map(|line| line.strip_prefix("saw ")?.strip_suffix(" poses")?.parse::<u32>().ok());
    assert!(seen.is_some_and(|seen| seen > 20), "all drivers share one table: {log:?}");
    let poses = left.pose_updates();
    wait_until("they still come without it", || left.pose_updates() > poses + 20);
}

/// Its library stays, and what is in it may not start a second time.
#[cfg(target_os = "linux")]
#[test]
fn a_stopped_driver_is_gone_and_asks_for_a_restart_when_it_is_wanted_again() {
    let place = Place::new("a_stopped_driver_is_gone_and_asks_for_a_restart_when_it_is_wanted_again");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset left");
    started.set("mine", "display", "panel");
    // Its thread and a function of its own in our table go on being there.
    started.set("mine", "stray_thread", true);
    started.set("mine", "hook", "kept");
    started.run("mine");
    let left = started.device("mine-left");
    started.assert_checked("mine", 100);
    assert!(started.runtime.remove_provider("mine"));
    let status = started.status("mine");
    assert_eq!((status.state, status.device_count, status.needs_restart), (DriverState::Stopped, 0, false));
    let why = "it can only start again after a restart of the runtime: OpenVRX doesn't unload drivers on Linux";
    assert_eq!(status.message, format!("it isn't running: {why}"));
    assert!(started.runtime.registry().is_empty() && !left.connected());
    started.time_of("mine", "Cleanup");
    assert!(started.time_of("mine", "Deactivate mine-left") < started.time_of("mine", "Deactivate mine-headset"), "last in, first out");

    started.add("mine");
    started.wait_for("mine", DriverState::Failed);
    let status = started.status("mine");
    assert_eq!((status.message.as_str(), status.needs_restart), (why, true));
}

#[cfg(windows)]
#[test]
fn a_library_whose_functions_are_still_in_use_stays() {
    let place = Place::new("a_library_whose_functions_are_still_in_use_stays");
    place.install("watcher", "");
    place.install("mine", "");
    let started = place.start();
    started.set("watcher", "hook", "kept");
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.run("watcher");
    assert!(started.runtime.remove_provider("watcher"));
    let message = started.status("watcher").message;
    assert!(message.contains("it still replaces functions of OpenVRX (IVRServerDriverHost_006 function 2)"), "{message}");

    // It would have been a jump into nothing.
    started.run("mine");
    let headset = started.device("mine-headset");
    wait_until("there is a display", || headset.display().is_some());
    started.ask(&headset, "refresh 0");
    assert!(headset.display().unwrap().last_vsync().is_some());

    started.add("watcher");
    started.wait_for("watcher", DriverState::Failed);
    let message = started.status("watcher").message;
    assert!(message.starts_with("it can only start again after a restart of the runtime: it still replaces functions"), "{message}");
    assert!(started.status("watcher").needs_restart);
}

/// Another reference to a library that is loaded, as something in Windows or
/// in another program's code may have one.
#[cfg(windows)]
struct Reference(windows_sys::Win32::Foundation::HMODULE);

#[cfg(windows)]
impl Reference {
    fn take(library: &std::path::Path) -> Self {
        let name: Vec<u16> = library.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path ends with a zero.
        let module = unsafe { LoadLibraryW(name.as_ptr()) };
        assert!(!module.is_null());
        Self(module)
    }

    fn give_back(self) {
        // SAFETY: the reference is this one's own, and nothing uses it.
        assert_ne!(unsafe { FreeLibrary(self.0) }, 0);
    }
}

// SAFETY: a handle of a library is good on every thread.
#[cfg(windows)]
unsafe impl Send for Reference {}

#[cfg(windows)]
#[test]
fn a_library_that_is_let_go_a_little_later_can_start_again() {
    let place = Place::new("a_library_that_is_let_go_a_little_later_can_start_again");
    let library = place.install("mine", "").join(library("mine"));
    let started = place.start();
    started.run("mine");
    let reference = Reference::take(&library);
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        reference.give_back();
    });
    assert!(started.runtime.remove_provider("mine"));
    other.join().unwrap();
    assert_eq!(started.status("mine").message, "it isn't running");
    started.run("mine");
}

#[cfg(windows)]
#[test]
fn a_driver_whose_library_stays_in_use_asks_for_a_restart_until_it_is_free() {
    let place = Place::new("a_driver_whose_library_stays_in_use_asks_for_a_restart_until_it_is_free");
    let library = place.install("mine", "").join(library("mine"));
    let started = place.start();
    started.run("mine");
    let reference = Reference::take(&library);
    assert!(started.runtime.remove_provider("mine"));
    let status = started.status("mine");
    assert_eq!((status.state, status.needs_restart), (DriverState::Stopped, false), "nobody wants it to run");
    assert!(status.message.contains("something still uses its library"), "{}", status.message);

    started.add("mine");
    started.wait_for("mine", DriverState::Failed);
    let status = started.status("mine");
    assert!(status.needs_restart);
    assert_eq!(status.message, "it can only start again after a restart of the runtime: something still uses its library");

    reference.give_back();
    assert!(started.runtime.rescan().is_empty());
    started.wait_for("mine", DriverState::Running);
    assert!(!started.status("mine").needs_restart);
}

#[cfg(windows)]
#[test]
fn a_library_whose_threads_go_on_stays() {
    let place = Place::new("a_library_whose_threads_go_on_stays");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "stray_thread", true);
    started.run("mine");
    assert!(started.runtime.remove_provider("mine"));
    let message = started.status("mine").message;
    assert!(message.contains("it didn't end its threads (1 are left)"), "{message}");
    // The thread wakes up in between, and this process is still there.
    std::thread::sleep(Duration::from_millis(200));
}

#[test]
fn everything_ends_in_steamvrs_order() {
    let place = Place::new("everything_ends_in_steamvrs_order");
    place.install("one", "");
    place.install("two", "");
    let started = place.start();
    started.set("one", "devices", "left right");
    started.set("two", "devices", "tracker");
    started.run("one");
    started.run("two");
    for device in ["one-left", "one-right", "two-tracker"] {
        started.device(device);
    }
    started.host.shutdown();
    let order = [
        started.time_of("one", "EnterStandby"),
        started.time_of("two", "EnterStandby"),
        started.time_of("two", "Deactivate two-tracker"),
        started.time_of("one", "Deactivate one-right"),
        started.time_of("one", "Deactivate one-left"),
        started.time_of("two", "Cleanup"),
        started.time_of("one", "Cleanup"),
    ];
    assert!(order.is_sorted(), "{order:?}");

    for driver in ["one", "two"] {
        assert_eq!(started.status(driver).state, DriverState::Stopped);
    }
    let file = std::fs::read_to_string(place.path().join("data/drivers.vrsettings")).unwrap();
    assert!(file.contains("\"number\": 0.25") && file.contains("\"devices\": \"left right\""), "{file}");
    assert_eq!(std::fs::read_dir(place.path().join("data/running")).unwrap().count(), 0, "nothing went wrong");

    // Nothing starts any more, and nobody waits for it in vain.
    let mut events = started.runtime.events().subscribe();
    started.add("one");
    let is_it = |event| matches!(event, RuntimeEvent::ProviderError { provider, .. } if provider == "one");
    wait_until("the runtime is told", || events.try_recv().is_ok_and(is_it));
    started.host.shutdown();
}

#[test]
fn devices_stay_on_when_openvrx_starts_again() {
    let place = Place::new("devices_stay_on_when_openvrx_starts_again");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "left");
    started.run("mine");
    started.device("mine-left");
    started.host.shutdown_to_restart();
    started.time_of("mine", "Cleanup");
    assert!(!started.log("mine").iter().any(|line| line.ends_with("EnterStandby")));
}

#[test]
fn a_driver_that_has_run_for_a_while_is_trusted() {
    let place = Place::new("a_driver_that_has_run_for_a_while_is_trusted");
    place.install("mine", "");
    let started = place.start();
    started.run("mine");
    let marker = place.path().join("data/running/mine.json");
    assert!(marker.is_file(), "it has only just started");
    wait_until("the marker goes", || !marker.exists());
    assert_eq!(started.status("mine").state, DriverState::Running);
}

#[test]
fn settings_decide_which_drivers_run() {
    let place = Place::new("settings_decide_which_drivers_run");
    place.install("always", "\"alwaysActivate\": true");
    place.install("off", "\"alwaysActivate\": true");
    place.install("first", "\"alwaysActivate\": true");
    place.install("shy", "");
    let started = place.start();
    started.set("off", "enable", false);
    started.set("first", "loadPriority", 10);
    let situation = Situation { turned_on: vec!["shy".into()], turned_off: vec!["always".into()], ..Situation::default() };
    let described = |situation: &Situation| -> Vec<(String, bool)> {
        started.host.choose(situation).into_iter().map(|choice| (choice.name, choice.run)).collect()
    };
    let expected = |list: [(&str, bool); 4]| list.map(|(name, run)| (name.to_owned(), run)).to_vec();
    let running = |list: Vec<(String, bool)>| list.into_iter().filter(|(_, run)| *run).map(|(name, _)| name).collect::<Vec<_>>();
    assert_eq!(running(described(&Situation::default())), ["first", "always"]);
    assert_eq!(described(&Situation::default())[..2], expected([("first", true), ("always", true), ("", false), ("", false)])[..2]);
    assert_eq!(running(described(&situation)), ["first", "shy"]);
    assert!(started.status("off").message.contains("turned off in SteamVR's settings"));
}
