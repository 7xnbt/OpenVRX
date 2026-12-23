use std::time::Instant;

use openvrx_core::display::EdidId;

use super::*;
use crate::renderer::output::monitor::tests::panel;
use crate::renderer::paint::tests::bench::Bench;
use crate::timing::Vsync;

const SIZE: [u32; 2] = [2880, 1440];

fn mode(size: [u32; 2], rate: u32, rgba8: bool) -> Mode {
    Mode::example(size, rate, 1000, rgba8)
}

#[test]
fn the_mode_fits_the_panel_the_rate_and_the_pixels() {
    let modes = [mode(SIZE, 90_000, false), mode(SIZE, 60_000, true), mode(SIZE, 89_950, true), mode([1440, 1440], 90_000, true)];
    assert_eq!(best(&modes, SIZE, 90.0), Some(&modes[2]));
    assert_eq!(best(&modes, SIZE, 60.0), Some(&modes[1]));
    assert_eq!(best(&modes, [2160, 1200], 90.0), None);
    assert_eq!(best(&modes[..1], SIZE, 90.0), None);
    // A rate that isn't one.
    assert_eq!(best(&[mode(SIZE, 0, true)], SIZE, 90.0), None);
}

#[test]
fn only_a_display_that_must_be_the_headsets_is_taken() {
    let (fits, other) = (vec![mode(SIZE, 90_000, true)], vec![mode([1920, 1080], 60_000, true)]);
    assert_eq!(choose(&[], SIZE, 90.0), Found::Nothing);
    assert_eq!(choose(&[(1, other.clone()), (2, fits.clone())], SIZE, 90.0), Found::One(2, fits[0]));
    assert_eq!(choose(&[(1, other), (3, Vec::new())], SIZE, 90.0), Found::WrongSize);
    assert_eq!(choose(&[(1, fits.clone()), (2, fits)], SIZE, 90.0), Found::Several(2));
}

#[test]
fn an_alarm_wakes_once() {
    let alarm = Alarm::new().expect("Windows makes events");
    alarm.ring().expect("it rings");
    alarm.ring().expect("it rings");
    // SAFETY: the event exists.
    let waits = [(); 2].map(|()| unsafe { WaitForMultipleObjects(&[alarm.handle()], false, 0) });
    assert_eq!(waits.map(|w| w.0), [0, 0x102]);
}

#[test]
fn a_picture_is_on_the_display_after_the_next_refresh() {
    let landed = |after: u32, refresh: u32| Flight { number: 7, after, noticed: 0 }.has_landed(refresh, Some(1));
    assert_eq!([99, 100, 101, 103].map(|refresh| landed(100, refresh)), [false, false, true, true]);
    assert_eq!([u32::MAX, 0].map(|refresh| landed(u32::MAX, refresh)), [false, true]);
}

/// A picture that never counts as shown would be the last one.
#[test]
fn a_count_that_starts_over_keeps_no_picture_back() {
    assert_eq!([(5450, 5451), (5450, 5455), (u32::MAX, 1)].map(|(last, now)| passed(last, now)), [Some(1), Some(5), Some(2)]);
    assert_eq!([(5450, 0), (5450, 3), (5450, 1_000_000)].map(|(last, now)| passed(last, now)), [None; 3]);
    assert!(Flight { number: 7, after: 5450, noticed: 0 }.has_landed(0, passed(5450, 0)));
    // It said something odd once, right after the picture was given to it.
    let mut flight = Flight { number: 7, after: 500, noticed: 0 };
    assert_eq!([0, 1, 2].map(|refresh| flight.has_landed(refresh, Some(1))), [false, false, true]);
}

/// Only looks; takes nothing.
#[test]
fn a_panel_the_driver_does_not_hide_is_no_error() {
    let gpu = Gpu::new(AdapterChoice::Software, false).expect("Windows has a software device");
    // Nobody makes headsets under this name.
    let nobody = Some(EdidId { vendor: 0x0104, product: 1 });
    for geometry in [panel(0, nobody, false), panel(0, None, false), panel(0, nobody, true)] {
        assert!(matches!(NvidiaDirect::find(&gpu, "test headset", &geometry, Interface::load), Ok(None)));
    }
}

#[test]
fn a_pc_without_nvidias_driver_or_card_goes_on_to_the_next_way() {
    let without_driver = || Interface::load_from(windows::core::w!("there-is-no-such-driver.dll"));
    assert!(matches!(without_driver(), Err(Missing::Driver)));
    let gpu = Gpu::new(AdapterChoice::Software, false).expect("Windows has a software device");
    // A Vive, which a PC with NVIDIA's card may have in direct mode.
    let geometry = panel(0, Some(EdidId { vendor: 0xD222, product: 0xAA01 }), true);
    // A driver that was left behind when the card was replaced, or one that
    // has lost a function.
    let loads: [fn() -> Result<Interface, Missing>; 3] = [without_driver, || Err(Missing::Card), || Err(Missing::Function(1))];
    for load in loads {
        assert!(matches!(NvidiaDirect::find(&gpu, "Vive", &geometry, load), Ok(None)));
    }
}

/// Takes a Windows Mixed Reality headset that is in direct mode and shows a
/// dim plain colour on it for five seconds. Run it by name, while no other
/// program for headsets runs. It hasn't been run since the output was written:
/// see the head of `nvidia_direct.rs`.
/// The driver's functions crash when something is wrong, and Windows only
/// says that they did.  This says where.
fn say_where_it_crashes() {
    #[repr(C)]
    struct Pointers {
        record: *const Record,
        context: *const std::ffi::c_void,
    }
    #[repr(C)]
    struct Record {
        code: u32,
        flags: u32,
        next: *const Record,
        address: usize,
        parameters: u32,
        information: [usize; 15],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*const Pointers) -> i32) -> *mut std::ffi::c_void;
    }
    unsafe extern "system" fn handler(pointers: *const Pointers) -> i32 {
        // SAFETY: Windows passes valid pointers.
        let record = unsafe { &*(*pointers).record };
        if record.code == 0xC000_0005 {
            let what = &record.information[..2];
            eprintln!("access violation at {:#x}, {what:x?}, thread {:?}", record.address, std::thread::current().name());
            eprintln!("{}", std::backtrace::Backtrace::force_capture());
            std::process::exit(5);
        }
        0
    }
    // SAFETY: the function has the right signature and is there for good.
    unsafe { AddVectoredExceptionHandler(1, handler) };
}

#[test]
#[ignore = "draws on a real headset"]
fn a_real_panel_shows_pictures_at_its_rate() {
    if std::env::var(SWITCH).map_or(true, |value| value != "1") {
        return eprintln!("skipped: it lights up a headset, so {SWITCH} has to be 1");
    }
    let running = || {
        let listed = std::process::Command::new("tasklist").output().expect("Windows lists its programs").stdout;
        let listed = String::from_utf8_lossy(&listed).to_lowercase();
        ["vrserver.exe", "vrmonitor.exe", "vrcompositor.exe"].iter().any(|name| listed.contains(name))
    };
    assert!(!running(), "SteamVR is running");
    say_where_it_crashes();
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(25));
        eprintln!("the test hangs");
        std::process::exit(9);
    });
    let mut geometry = panel(0, Some(EdidId { vendor: 0xD222, product: 0xAA01 }), false);
    (geometry.window.width, geometry.window.height) = (SIZE[0], SIZE[1]);
    let mut bench = Bench::on(AdapterChoice::First, geometry.clone()).expect("there is a graphics card");
    for eye in 0..2 {
        let mut drawn = Bench::view(bench.plain([10, 16, 24, 255]), openvrx_ipc::shared::Placement::default());
        drawn.eye = Some(eye);
        bench.picture.world.push(drawn);
    }
    // Twice: the panel has to be free again after the first time.
    for seconds in [4, 1] {
        let began = Instant::now();
        let opened = NvidiaDirect::open_for(&bench.gpu, "test headset", &geometry).unwrap_or_else(|e| panic!("{}", e.problem));
        let mut output = opened.expect("a headset is in direct mode");
        eprintln!("{} at {:.2} Hz after {:?}", output.name(), output.hz, began.elapsed());
        let (start, mut last) = (Instant::now(), None::<u64>);
        let (mut refreshes, mut shown, mut busy, mut late, mut slowest) = (Vec::new(), 0u64, 0u64, 0u64, Duration::ZERO);
        while start.elapsed() < Duration::from_secs(seconds) {
            let due = last.map_or(shared_now_ns(), |ns| ns + 11_111_111);
            let vsync = Vsync { index: shown, time_ns: due };
            let moment = Moment { vsync, lights_up_ns: due, head: openvrx_ipc::shared::Placement::default(), under_way: 1 };
            let began = Instant::now();
            bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
            output.draw(&bench.painter, &bench.canvas, &moment).expect("drawing works");
            match output.present(&moment).unwrap_or_else(|e| panic!("{}", e.problem)) {
                Shown::Yes => shown += 1,
                Shown::Busy => busy += 1,
            }
            slowest = slowest.max(began.elapsed());
            let waiting = Instant::now();
            while waiting.elapsed() < Duration::from_millis(50) {
                if let Some(feedback) = output.feedback(11_111_111) {
                    late += u64::from(feedback.late);
                    refreshes.extend(feedback.vsync_ns);
                    last = feedback.vsync_ns;
                    break;
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        let span = (refreshes[refreshes.len() - 1] - refreshes[0]) as f64 / 1e9;
        let rate = (refreshes.len() - 1) as f64 / span;
        let closing = Instant::now();
        drop(output);
        eprintln!(
            "{} refreshes in {span:.3} s: {rate:.2} per second; {shown} pictures shown, {busy} had no room, {late} late, slowest round {slowest:?}, \
             closed in {:?}",
            refreshes.len(),
            closing.elapsed()
        );
        assert!((rate - 90.0).abs() < 2.0, "{rate} refreshes per second");
        assert!(shown as f64 > 0.9 * refreshes.len() as f64, "{shown} pictures at {} refreshes", refreshes.len());
    }
}
