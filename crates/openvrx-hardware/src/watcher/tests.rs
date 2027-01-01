use super::*;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use crate::drivers::tests::driver;
use crate::scan::Device;
use crate::testing::{nvidia, on_desktop, port, receivers_and_tracker, visor, vive, FakePc, SharedPc, VISOR};
use openvrx_core::hardware::PanelState;

/// Long enough for a busy PC. Only a test that fails waits this long.
const PATIENCE: Duration = Duration::from_secs(20);

/// Fast, so that tests don't take long.
const QUICK: Pace = Pace {
    quiet: Duration::from_millis(30),
    longest: Duration::from_millis(200),
    poll: Duration::from_millis(50),
    arrival: Duration::from_millis(100),
};
/// Without checks of its own for as long as a test takes.
const ONLY_REPORTS: Pace = Pace { poll: Duration::from_secs(3600), ..QUICK };

/// A watcher of a made-up PC, its way to report plug-ins, and what it told.
struct Scene {
    pc: SharedPc,
    watcher: HardwareWatcher,
    nudge: Nudge,
    changes: Receiver<HardwareChange>,
}

impl Scene {
    fn new(pace: Pace, set: impl FnOnce(&mut FakePc)) -> Self {
        let pc = SharedPc::default();
        set(&mut pc.lock());
        let (tell, changes) = mpsc::channel();
        let (give, nudge) = mpsc::channel();
        let source = pc.clone();
        let make = move |nudge| {
            give.send(nudge).unwrap();
            source
        };
        let on_change = move |change: &HardwareChange| {
            // An error means that the test is over.
            let _ = tell.send(change.clone());
        };
        let watcher = HardwareWatcher::start_with(make, pace, Vec::new(), on_change).unwrap();
        Self { pc, watcher, nudge: nudge.recv().unwrap(), changes }
    }

    fn next(&self) -> HardwareChange {
        self.changes.recv_timeout(PATIENCE).expect("a change should have been told")
    }

    fn names(&self) -> Vec<String> {
        self.watcher.report().items.into_iter().map(|item| item.name).collect()
    }

    /// Plug in devices one after the other. `times` says for each after how many
    /// milliseconds.
    fn plug_in(&self, devices: Vec<Device>, times: &[u64]) {
        assert_eq!(devices.len(), times.len());
        let mut arrivals: Vec<(u64, Device)> = times.iter().copied().zip(devices).collect();
        arrivals.sort_by_key(|(time, _)| *time);
        let start = Instant::now();
        for (time, device) in arrivals {
            thread::sleep(Duration::from_millis(time).saturating_sub(start.elapsed()));
            self.pc.lock().devices.push(device);
            self.nudge.changed(false);
        }
    }
}

#[test]
fn the_report_is_complete_when_start_returns() {
    let scene = Scene::new(ONLY_REPORTS, |pc| pc.devices = vive(&port(6), "LHR-00000001"));
    assert_eq!(scene.names(), ["HTC Vive"]);
    assert_eq!(scene.watcher.report().generation, 1);
    assert_eq!(scene.next().appeared.len(), 1, "and the first look is told too");
}

#[test]
fn a_burst_of_reports_is_one_change() {
    let scene = Scene::new(ONLY_REPORTS, |pc| pc.displays = vec![on_desktop("HVRAA01", 2)]);
    scene.next();
    // Piece by piece, as Windows does it.
    for device in vive(&port(6), "LHR-00000001") {
        scene.pc.lock().devices.push(device);
        scene.nudge.changed(false);
    }
    let change = scene.next();
    assert_eq!(change.appeared.len(), 1);
    assert_eq!(change.appeared[0].usb.len(), 6, "the whole headset");
    assert_eq!(change.report, scene.watcher.report());

    scene.pc.lock().devices.clear();
    scene.nudge.changed(false);
    assert_eq!(scene.next().vanished[0].key, "htc_vive/LHR-00000001");
}

#[test]
fn what_windows_does_not_report_is_noticed_too() {
    let scene = Scene::new(QUICK, |_| ());
    scene.next();
    scene.pc.lock().devices = vive(&port(6), "LHR-00000001");
    assert_eq!(scene.next().appeared[0].panel, PanelState::Missing);
    // The video cable follows. Windows never says a word about a hidden display.
    scene.pc.lock().nvidia = vec![nvidia("HVRAA01", 0)];
    assert_eq!(scene.next().report.items[0].panel, PanelState::DirectMode { vendor: "NVIDIA".into() });
}

#[test]
fn a_headset_is_reported_once_it_is_complete() {
    let scene = Scene::new(Pace { arrival: PATIENCE * 2, ..QUICK }, |pc| pc.displays = vec![on_desktop("DEL7FCE", 2)]);
    scene.next();
    let mut whole = visor(&port(7), &port(17));
    let cameras = whole.remove(0);
    scene.pc.lock().devices = whole;
    assert_eq!(scene.changes.recv_timeout(QUICK.poll * 8), Err(RecvTimeoutError::Timeout), "half a headset");
    scene.pc.lock().devices.push(cameras);
    scene.nudge.changed(false);
    assert_eq!(scene.next().appeared[0].usb.len(), 4);
}

#[test]
fn a_headset_that_stays_incomplete_is_reported_after_a_while() {
    let scene = Scene::new(ONLY_REPORTS, |_| ());
    scene.next();
    scene.pc.lock().devices = visor(&port(7), &port(17)).split_off(1);
    scene.nudge.changed(false);
    let change = scene.next();
    assert_eq!((change.appeared[0].name.as_str(), change.appeared[0].usb.len()), ("Dell Visor", 3));
    // The display came without a word, so that the last look had to find it.
    let scene = Scene::new(Pace { arrival: QUICK.quiet * 8, ..ONLY_REPORTS }, |_| ());
    scene.next();
    scene.pc.lock().devices = vive(&port(6), "LHR-00000001");
    scene.nudge.changed(false);
    while scene.pc.lock().searches == 0 {
        thread::sleep(Duration::from_millis(1));
    }
    scene.pc.lock().nvidia = vec![nvidia("HVRAA01", 0)];
    assert_eq!(scene.next().appeared[0].panel, PanelState::DirectMode { vendor: "NVIDIA".into() });
}

#[test]
fn a_hidden_display_is_found_with_the_next_part() {
    let scene = Scene::new(Pace { arrival: PATIENCE * 2, ..ONLY_REPORTS }, |_| ());
    scene.next();
    let mut whole = vive(&port(6), "LHR-00000001");
    let radio = whole.remove(0);
    scene.pc.lock().devices = whole;
    scene.nudge.changed(false);
    while scene.pc.lock().searches == 0 {
        thread::sleep(Duration::from_millis(1));
    }
    // The display follows, and nobody says a word about it.
    scene.pc.lock().nvidia = vec![nvidia("HVRAA01", 0)];
    scene.pc.lock().devices.push(radio);
    scene.nudge.changed(false);
    assert_eq!(scene.next().appeared[0].panel, PanelState::DirectMode { vendor: "NVIDIA".into() });
}

#[test]
fn a_real_plug_in_is_reported_once() {
    // When Windows 11 noted the arrival of each part of a Dell Visor. Its cameras came
    // last, and until then it looks like a headset in the wrong USB port.
    let scene = Scene::new(Pace::default(), |pc| pc.nvidia = vec![nvidia("HVRAA01", VISOR)]);
    scene.next();
    scene.plug_in(visor(&port(7), &port(17)), &[1837, 753, 36, 0]);
    let change = scene.next();
    assert_eq!((change.appeared.len(), change.appeared[0].usb.len()), (1, 4));
    assert_eq!(change.appeared[0].panel, PanelState::DirectMode { vendor: "NVIDIA".into() });
    assert_eq!(scene.changes.recv_timeout(Duration::from_millis(500)), Err(RecvTimeoutError::Timeout));
}

#[test]
fn a_headset_that_works_before_its_last_part_is_there_is_reported_once_too() {
    // The same for a Vive. What makes it count as complete is there one and a half
    // seconds before the last of its receivers for controllers.
    let scene = Scene::new(Pace::default(), |pc| pc.nvidia = vec![nvidia("HVRAA01", 0)]);
    scene.next();
    scene.plug_in(vive(&port(6), "LHR-00000001"), &[2754, 1468, 2531, 0, 2978, 1325, 553, 903]);
    let first = scene.next();
    assert_eq!((first.appeared.len(), first.appeared[0].key.as_str()), (1, "htc_vive/LHR-00000001"));
    while scene.watcher.report().items[0].usb.len() < 6 {
        let next = scene.next();
        assert_eq!((next.appeared.len(), next.vanished.len()), (0, 0));
    }
}

#[test]
fn checking_is_not_looking() {
    let scene = Scene::new(QUICK, |pc| pc.devices = vive(&port(6), "LHR-00000001"));
    scene.next();
    thread::sleep(QUICK.poll * 8);
    let pc = scene.pc.lock();
    assert_eq!((pc.looks, pc.searches), (1, 1), "nothing has changed, so the expensive questions aren't asked again");
}

#[test]
fn what_changes_during_a_look_is_found_by_the_next_check() {
    let scene = Scene::new(QUICK, |pc| {
        pc.devices = vive(&port(6), "LHR-00000001");
        pc.meanwhile = Some(vec![on_desktop("HVRAA01", 2)]);
    });
    assert_eq!(scene.next().report.items[0].panel, PanelState::Missing);
    assert!(matches!(scene.next().report.items[0].panel, PanelState::Desktop { .. }));
}

#[test]
fn a_rescan_looks_at_the_displays_too() {
    let scene = Scene::new(ONLY_REPORTS, |pc| pc.devices = vive(&port(6), "LHR-00000001"));
    scene.next();
    scene.pc.lock().displays = vec![on_desktop("HVRAA01", 2)];
    scene.watcher.rescan();
    assert!(matches!(scene.next().report.items[0].panel, PanelState::Desktop { .. }));
}

#[test]
fn a_rescan_without_a_change_says_nothing() {
    let scene = Scene::new(ONLY_REPORTS, |pc| pc.devices = receivers_and_tracker(&port(14)));
    scene.next();
    scene.watcher.rescan();
    assert_eq!(scene.changes.recv_timeout(Duration::from_millis(300)), Err(RecvTimeoutError::Timeout));
    assert_eq!(scene.pc.lock().looks, 2);
}

#[test]
fn new_drivers_are_used_at_once() {
    use crate::drivers::LIBRARY;
    use openvrx_core::hardware::DriverMatch;
    let folder = std::env::temp_dir().join(format!("openvrx-hardware-{}-new-driver", std::process::id()));
    let library = folder.join("bin").join(LIBRARY.0);
    std::fs::create_dir_all(&library).unwrap();
    std::fs::write(library.join(format!("driver_lighthouse.{}", LIBRARY.1)), b"").unwrap();

    let scene = Scene::new(ONLY_REPORTS, |pc| pc.devices = vive(&port(6), "LHR-00000001"));
    assert!(matches!(scene.next().report.items[0].driver, DriverMatch::Missing { .. }));
    let installed = KnownDriver { path: folder.clone(), ..driver("lighthouse", &["28DE.2000"]) };
    scene.watcher.set_drivers(vec![installed]);
    assert!(matches!(&scene.next().report.items[0].driver, DriverMatch::Installed { name, .. } if name == "lighthouse"));

    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn it_recovers_when_windows_fails_for_a_while() {
    let scene = Scene::new(QUICK, |pc| pc.devices = vive(&port(6), "LHR-00000001"));
    scene.next();
    {
        let mut pc = scene.pc.lock();
        pc.broken = true;
        pc.devices.clear();
    }
    let before = scene.pc.lock().looks;
    while scene.pc.lock().looks == before {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(scene.names(), ["HTC Vive"], "not knowing isn't the same as unplugged");
    scene.pc.lock().broken = false;
    assert_eq!(scene.next().vanished.len(), 1);
}

#[test]
fn a_failing_first_look_is_an_error() {
    let pc = SharedPc::default();
    pc.lock().broken = true;
    let error = HardwareWatcher::start_with(move |_| pc, QUICK, Vec::new(), |_| ()).unwrap_err();
    assert!(matches!(error, HardwareError::Devices(_)), "{error}");
}

#[test]
fn nothing_is_told_after_the_end() {
    let scene = Scene::new(QUICK, |_| ());
    scene.next();
    let Scene { pc, watcher, nudge, changes } = scene;
    drop(watcher);
    pc.lock().devices = vive(&port(6), "LHR-00000001");
    nudge.changed(false);
    // The thread had the other end and is gone.
    assert_eq!(changes.recv_timeout(PATIENCE), Err(RecvTimeoutError::Disconnected));
}

#[test]
fn a_reaction_that_panics_does_not_end_the_watching() {
    let pc = SharedPc::default();
    let (tell, told) = mpsc::channel();
    let source = pc.clone();
    let on_change = move |change: &HardwareChange| {
        // An error means that the test is over.
        let _ = tell.send(change.report.generation);
        assert!(change.report.generation != 1, "this panic belongs to the test");
    };
    let watcher = HardwareWatcher::start_with(move |_| source, QUICK, Vec::new(), on_change).unwrap();
    assert_eq!(told.recv_timeout(PATIENCE), Ok(1));
    pc.lock().devices = vive(&port(6), "LHR-00000001");
    assert_eq!(told.recv_timeout(PATIENCE), Ok(2));
    drop(watcher);
}

#[test]
fn the_reaction_may_end_the_watching() {
    let slot: Arc<Mutex<Option<HardwareWatcher>>> = Arc::default();
    let (tell, told) = mpsc::channel();
    let (pc, inside) = (SharedPc::default(), slot.clone());
    let source = pc.clone();
    let on_change = move |_: &HardwareChange| {
        let watcher = inside.lock().unwrap().take();
        // An error means that the test is over.
        let _ = tell.send(watcher.is_some());
    };
    let watcher = HardwareWatcher::start_with(move |_| source, QUICK, Vec::new(), on_change).unwrap();
    assert_eq!(told.recv_timeout(PATIENCE), Ok(false));
    *slot.lock().unwrap() = Some(watcher);
    pc.lock().devices = vive(&port(6), "LHR-00000001");
    assert_eq!(told.recv_timeout(PATIENCE), Ok(true));
    assert_eq!(told.recv_timeout(PATIENCE), Err(RecvTimeoutError::Disconnected), "the thread has ended");
}

#[test]
fn it_can_be_shared_between_threads() {
    fn needs<T: Send + Sync>(_: &T) {}
    needs(&Scene::new(ONLY_REPORTS, |_| ()).watcher);
}

#[test]
fn start_does_not_wait_for_the_reaction() {
    let held = Arc::new(Mutex::new(()));
    let guard = held.lock().unwrap();
    let wants = held.clone();
    let watcher = HardwareWatcher::start_with(|_| SharedPc::default(), QUICK, Vec::new(), move |_| drop(wants.lock())).unwrap();
    assert_eq!(watcher.report().generation, 1);
    drop(guard);
}
