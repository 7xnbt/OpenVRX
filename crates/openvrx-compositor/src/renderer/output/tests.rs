//! Outputs that belong to a driver.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use openvrx_config::{ColorConfig, OutputChoice};
use openvrx_core::display::{DriverDirectMode, EdidId, HeadsetOutput, SwapTextureDesc};
use openvrx_core::time::{shared_now_ns, SystemClock};
use openvrx_ipc::formats::RGBA8_SRGB;
use openvrx_ipc::shared::Placement;

use super::driver_direct::on_made_up_twin;
use super::fakes::{Direct, Passing, Screen, Taken};
use super::monitor::tests::panel;
use super::{better_card, open, Moment, Output, Refused, Runners, Shown, Wanted};
use crate::gpu::{cards, AdapterChoice, Card, Gpu};
use crate::renderer::paint::grade::Grade;
use crate::renderer::paint::tests::bench::{byte, close, display, light, Bench, SIDE};
use crate::renderer::paint::tests::brake::Brake;
use crate::renderer::reports::lock;
use crate::timing::Vsync;

fn wanted(bench: &Bench, output: HeadsetOutput) -> (Wanted, Arc<Screen>) {
    let geometry = Arc::clone(&bench.canvas.geometry);
    let screen = Screen::new(Arc::clone(&geometry), output.clone());
    let wanted = Wanted { choice: OutputChoice::Automatic, headset: "Fake".into(), display: Arc::clone(&screen) as _, output, geometry };
    (wanted, screen)
}

fn moment(number: u64) -> Moment {
    moment_at(number, shared_now_ns() + 5_000_000)
}

fn moment_at(number: u64, time_ns: u64) -> Moment {
    let vsync = Vsync { index: number, time_ns };
    let head = Placement::new(Vec3::new(0.0, 1.5, number as f32), Quat::from_rotation_y(0.1));
    Moment { vsync, lights_up_ns: vsync.time_ns + 20_000_000, head, under_way: 1 }
}

/// A picture of one colour for each eye.
fn paint(bench: &mut Bench, left: [u8; 3], right: [u8; 3]) {
    bench.picture.world.clear();
    for (eye, [r, g, b]) in [left, right].into_iter().enumerate() {
        let mut drawn = Bench::view(bench.plain([r, g, b, 255]), Placement::default());
        drawn.eye = Some(eye);
        bench.picture.world.push(drawn);
    }
    bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
}

/// Hand a picture over as soon as there is room for it.
fn hand_over(bench: &Bench, output: &mut dyn Output, moment: &Moment) {
    let start = Instant::now();
    loop {
        output.draw(&bench.painter, &bench.canvas, moment).expect("drawing works");
        if output.present(moment).expect("the driver takes pictures") == Shown::Yes {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "there is never any room");
        std::thread::sleep(Duration::from_millis(1));
    }
}

const LONG: Duration = Duration::from_secs(5);

fn a_driver_gets_every_picture(choice: AdapterChoice) {
    let mut bench = match Bench::on(choice, display()) {
        Ok(bench) => bench,
        Err(e) => return eprintln!("skipped: there is no graphics card to try it on ({e})"),
    };
    let (driver, pictures, refresh) = Direct::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, _) = wanted(&bench, HeadsetOutput::DriverDirect(Arc::clone(&driver) as _));
    let mut runners = Runners::default();
    let mut output = open(&bench.gpu, &wanted, &mut runners).expect("the driver is there").expect("an output");
    assert_eq!(output.name(), "The driver of the Fake");
    let mut used = Vec::new();
    for number in 1..=7u8 {
        let (left, right) = ([number * 30, 10, 200], [0, number * 25, 90]);
        paint(&mut bench, left, right);
        let moment = moment(number.into());
        hand_over(&bench, &mut *output, &moment);
        let Taken { at_ns, layer, pixels } = pictures.recv_timeout(LONG).expect("the driver gets the picture");
        for (pixels, color) in pixels.iter().zip([left, right]) {
            assert_eq!(pixels.size, [SIDE, SIDE]);
            close(pixels.at(3, 5), color, 0);
            close(pixels.at(SIDE - 1, SIDE - 1), color, 0);
        }
        for (eye, layer) in layer.iter().enumerate() {
            assert_eq!((layer.bounds, layer.depth), ([0.0, 0.0, 1.0, 1.0], 0));
            assert_eq!(layer.head_pose, moment.head.rows());
            // 45 degrees to every side.
            assert_eq!(layer.projection[0], [1.0, 0.0, 0.0, 0.0], "eye {eye}");
            assert_eq!(layer.projection[3], [0.0, 0.0, -1.0, 0.0], "the last row");
            // From now until it lights up.
            let ahead = moment.lights_up_ns.saturating_sub(at_ns) as f32 / 1e9;
            assert!((layer.prediction_secs - ahead).abs() < 0.005, "{} instead of {ahead}", layer.prediction_secs);
        }
        used.push(layer[0].texture);
        assert_ne!(layer[0].texture, layer[1].texture);
        refresh.send(()).expect("the driver waits for its refresh");
    }
    assert_eq!(used[..3], used[3..6], "three textures in turn");
    // Ends before the textures go.
    drop(output);
    drop(runners);
    assert_eq!(driver.sets(), 0, "it has all of them back");
    bench.complaints();
}

/// Both kinds of driver that take a picture: the user's colours are in it once,
/// and only as long as there are any.
#[test]
fn drivers_get_the_users_colors() {
    let mut bench = Bench::new();
    let card = AdapterChoice::Luid(bench.gpu.luid);
    let (direct, eyes, refresh) = Direct::new(card);
    drop(refresh);
    let (passing, panels) = Passing::new(card);
    let plain = [[200, 120, 60], [30, 90, 160]];
    let color = ColorConfig { contrast: 1.3, warmth: 0.8, ..ColorConfig::NEUTRAL };
    let grade = Grade::of(&color).expect("not as it is");
    let graded = plain.map(|color| grade.applied_to(color.map(light)).map(byte));
    assert!(graded[0][2].abs_diff(plain[0][2]) > 10 && graded[1][0].abs_diff(plain[1][0]) > 10, "{graded:?}");
    let shown = [(None, plain, 0), (Some(grade), graded, 1), (Some(grade), graded, 1), (None, plain, 0)];
    let (to_direct, _) = wanted(&bench, HeadsetOutput::DriverDirect(Arc::clone(&direct) as _));
    let (to_passing, _) = wanted(&bench, HeadsetOutput::Virtual(Arc::clone(&passing) as _));
    for wanted in [&to_direct, &to_passing] {
        let mut runners = Runners::default();
        let mut output = open(&bench.gpu, wanted, &mut runners).expect("the driver is there").expect("an output");
        for (number, (grade, expected, off)) in (1..).zip(shown) {
            bench.picture.grade = grade;
            paint(&mut bench, plain[0], plain[1]);
            hand_over(&bench, &mut *output, &moment(number));
            let found = if std::ptr::eq(wanted, &to_direct) {
                let taken = eyes.recv_timeout(LONG).expect("the driver gets the picture");
                [0, 1].map(|eye| taken.pixels[eye].at(70, 90))
            } else {
                let (panel, ..) = panels.recv_timeout(LONG).expect("the driver gets the picture");
                [0, SIDE].map(|left| panel.at(left + 70, 90))
            };
            found.iter().zip(expected).for_each(|(found, expected)| close(*found, expected, off));
        }
    }
    bench.complaints();
}

#[test]
fn a_driver_that_shows_pictures_itself_gets_every_one() {
    a_driver_gets_every_picture(AdapterChoice::Software);
}

#[test]
fn a_driver_gets_pictures_on_the_real_card_too() {
    a_driver_gets_every_picture(AdapterChoice::First);
}

/// Show pictures while the card is held up, and see whether the driver hears
/// of one too early.
fn hold_up(bench: &mut Bench, driver: HeadsetOutput, heard: impl Fn() -> u32, next: impl Fn() -> [u8; 3]) {
    let mut brake = Brake::new(&bench.gpu);
    let (wanted, _) = wanted(bench, driver);
    let mut runners = Runners::default();
    let mut output = open(&bench.gpu, &wanted, &mut runners).expect("the driver is there").expect("an output");
    for number in 1..=5u8 {
        let color = [number * 40, 10, 200];
        brake.hold();
        paint(bench, color, color);
        hand_over(bench, &mut *output, &moment(number.into()));
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(heard(), u32::from(number) - 1, "the driver hears of picture {number} before it is drawn");
        brake.release();
        close(next(), color, 1);
    }
}

fn drivers_hear_of_finished_pictures(choice: AdapterChoice) {
    let mut bench = match Bench::on(choice, display()) {
        Ok(bench) => bench,
        Err(e) => return eprintln!("skipped: there is no graphics card to try it on ({e})"),
    };
    let (direct, eyes, refresh) = Direct::new(AdapterChoice::Luid(bench.gpu.luid));
    drop(refresh);
    let output = HeadsetOutput::DriverDirect(Arc::clone(&direct) as _);
    hold_up(&mut bench, output, || direct.heard(), || eyes.recv_timeout(LONG).expect("the driver gets the picture").pixels[0].at(3, 5));
    let (passing, panels) = Passing::new(AdapterChoice::Luid(bench.gpu.luid));
    let output = HeadsetOutput::Virtual(Arc::clone(&passing) as _);
    hold_up(&mut bench, output, || passing.heard(), || panels.recv_timeout(LONG).expect("the driver gets the picture").0.at(3, 5));
    bench.complaints();
}

#[test]
fn a_driver_does_not_hear_of_a_picture_before_it_is_drawn() {
    drivers_hear_of_finished_pictures(AdapterChoice::Software);
}

#[test]
fn a_driver_does_not_hear_of_it_too_early_on_the_real_card_either() {
    drivers_hear_of_finished_pictures(AdapterChoice::First);
}

#[test]
fn the_driver_sets_the_pace() {
    let mut bench = Bench::new();
    let (driver, pictures, refresh) = Direct::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, screen) = wanted(&bench, HeadsetOutput::DriverDirect(driver as _));
    let mut runners = Runners::default();
    let mut output = open(&bench.gpu, &wanted, &mut runners).expect("the driver is there").expect("an output");
    const PERIOD: u64 = 11_111_111;
    let feedback = |output: &mut dyn Output| {
        let start = Instant::now();
        loop {
            if let Some(feedback) = output.feedback(PERIOD) {
                return feedback;
            }
            assert!(start.elapsed() < LONG, "never heard of a refresh");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    assert_eq!(output.feedback(PERIOD), None, "nothing has happened yet");

    // It waits for the refresh in `PostPresent`, and that is the planned one
    // or a later one.
    let soon = shared_now_ns() + 1_000_000_000;
    for (planned, late) in [(soon, false), (shared_now_ns(), true)] {
        paint(&mut bench, [1; 3], [2; 3]);
        hand_over(&bench, &mut *output, &moment_at(1, planned));
        // As long as the driver has the last picture there is no room.
        output.draw(&bench.painter, &bench.canvas, &moment(2)).expect("drawing works");
        assert_eq!(output.present(&moment(2)), Ok(Shown::Busy));
        pictures.recv_timeout(LONG).expect("the driver gets the picture");
        std::thread::sleep(Duration::from_millis(30));
        let before = shared_now_ns();
        refresh.send(()).expect("the driver waits");
        let heard = feedback(&mut *output);
        let vsync = heard.vsync_ns.expect("it was blocked until its refresh");
        assert!(vsync >= before && vsync <= shared_now_ns());
        assert_eq!((heard.late, heard.mistimed), (late, u32::from(late)));
    }

    // It reports its refreshes: those count, not how long it waits.
    let clock = SystemClock::new();
    let at = shared_now_ns() - 3_000_000;
    *lock(&screen.vsync) = Some(clock.from_shared_ns(at));
    assert_eq!(feedback(&mut *output).vsync_ns, Some(at));
    assert_eq!(output.feedback(PERIOD), None, "once for each");
}

#[test]
fn a_driver_that_does_not_come_back_is_given_up_for_now() {
    let mut bench = Bench::new();
    let (driver, _pictures, refresh) = Direct::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, _) = wanted(&bench, HeadsetOutput::DriverDirect(Arc::clone(&driver) as _));
    let mut runners = Runners::default();
    let mut output = open(&bench.gpu, &wanted, &mut runners).expect("the driver is there").expect("an output");
    paint(&mut bench, [1; 3], [2; 3]);
    hand_over(&bench, &mut *output, &moment(1));
    let start = Instant::now();
    let refused = loop {
        let asked = Instant::now();
        let shown = output.draw(&bench.painter, &bench.canvas, &moment(2)).and_then(|()| output.present(&moment(2)));
        assert!(asked.elapsed() < Duration::from_millis(500), "nobody waits for it");
        match shown {
            Ok(shown) => assert_eq!(shown, Shown::Busy),
            Err(refused) => break refused,
        }
        assert!(start.elapsed() < LONG, "never noticed");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(refused.retry && refused.problem.contains("The driver of the Fake doesn't answer"), "{refused:?}");
    drop(output);
    // Trying again finds that out at once.
    let again = Instant::now();
    assert_eq!(open(&bench.gpu, &wanted, &mut runners).err(), Some(refused));
    assert!(again.elapsed() < Duration::from_millis(500));
    // It comes back: the old textures go, and everything works again.
    drop(refresh);
    let start = Instant::now();
    let output = loop {
        match open(&bench.gpu, &wanted, &mut runners) {
            Ok(output) => break output.expect("an output"),
            Err(_) => assert!(start.elapsed() < LONG, "it never recovers"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(driver.sets(), 2);
    drop(output);
}

/// Only looks; takes nothing.
#[test]
fn the_processor_gives_way_to_a_graphics_card_for_a_real_panel() {
    let bench = Bench::new();
    // Nobody makes headsets under this name.
    let geometry = Arc::new(panel(0, Some(EdidId { vendor: 0x0104, product: 1 }), false));
    let mut wanted = Wanted {
        choice: OutputChoice::Automatic,
        headset: "Fake".into(),
        display: Screen::new(Arc::clone(&geometry), HeadsetOutput::Display),
        output: HeadsetOutput::Display,
        geometry,
    };
    let cards = cards().expect("Windows lists the cards");
    let better = better_card(&bench.gpu, &wanted);
    assert!(better.map_or(cards.is_empty(), |card| cards.contains(&card)), "one of {cards:?}");
    // A window can be drawn anywhere.
    wanted.choice = OutputChoice::Window;
    assert_eq!(better_card(&bench.gpu, &wanted), None);
}

/// The software renderer and a graphics card stand for the two cards of a
/// laptop: neither can open what the other has made.
#[test]
fn the_compositor_hears_which_card_a_drivers_textures_are_on() {
    let bench = Bench::new();
    let cards = cards().expect("Windows lists the cards");
    let Some(card) = cards.iter().find(|card| card.luid != bench.gpu.luid) else {
        eprintln!("skipped: there is no graphics card");
        return;
    };
    let (driver, _pictures, _refresh) = Direct::new(AdapterChoice::Luid(card.luid));
    let (wanted, _) = wanted(&bench, HeadsetOutput::DriverDirect(Arc::clone(&driver) as _));
    let refused = open(&bench.gpu, &wanted, &mut Runners::default()).err().expect("its textures are on the other card");
    assert_eq!(refused.card.as_ref().map(|card| card.luid), Some(card.luid), "{refused:?}");
    // There it works.
    let there = Gpu::new(AdapterChoice::Luid(card.luid), false).expect("the card works");
    assert!(open(&there, &wanted, &mut Runners::default()).expect("the textures can be used").is_some());
}

#[test]
fn a_driver_that_names_its_card_gets_pictures_on_it() {
    let bench = Bench::new();
    let cards = cards().expect("Windows lists the cards");
    let (driver, _pictures) = Passing::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, screen) = wanted(&bench, HeadsetOutput::Virtual(driver as _));
    // It says nothing, or names the card in use.
    assert_eq!(better_card(&bench.gpu, &wanted), None);
    *lock(&screen.card) = Some(bench.gpu.luid);
    assert_eq!(better_card(&bench.gpu, &wanted), None);
    for card in cards.iter().filter(|card| card.luid != bench.gpu.luid) {
        *lock(&screen.card) = Some(card.luid);
        assert_eq!(better_card(&bench.gpu, &wanted).as_ref(), Some(card));
    }
}

/// The textures of a driver that shows pictures itself are on its card,
/// whatever it says.
#[test]
fn the_card_a_driver_names_does_not_count_when_it_shows_pictures_itself() {
    let bench = Bench::new();
    let (driver, _pictures, _refresh) = Direct::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, screen) = wanted(&bench, HeadsetOutput::DriverDirect(driver as _));
    for card in cards().expect("Windows lists the cards") {
        *lock(&screen.card) = Some(card.luid);
        assert_eq!(better_card(&bench.gpu, &wanted), None);
    }
}

/// Needs a PC with a program that makes up monitors.
#[test]
fn a_driver_on_the_entry_for_made_up_monitors_is_noticed() {
    let cards = cards().expect("Windows lists the cards");
    let twins = cards.iter().filter(|card| card.made_up).find_map(|twin| {
        let real = cards.iter().find(|card| !card.made_up && card.name == twin.name)?;
        Some((real, twin))
    });
    let Some((real, twin)) = twins else { return eprintln!("skipped: no card is listed twice") };
    let gpu = Gpu::new(AdapterChoice::Luid(real.luid), false).expect("the card works");
    let size = [16, 16];
    let noticed = |on: &Card| {
        let (driver, _pictures, _refresh) = Direct::new(AdapterChoice::Luid(on.luid));
        let desc = SwapTextureDesc { width: size[0], height: size[1], format: RGBA8_SRGB, sample_count: 1 };
        let set = driver.create_textures(std::process::id(), desc).expect("textures");
        on_made_up_twin(&gpu, &set, size).map(|card| card.luid)
    };
    assert_eq!(noticed(twin), Some(twin.luid));
    assert_eq!(noticed(real), None);
}

#[test]
fn a_panel_without_its_mode_yet_is_tried_again() {
    let refused = Refused::no_mode("Fake", [4000, 2040]);
    assert!(refused.retry && refused.problem.contains("4000 x 2040"), "{refused:?}");
}

#[test]
fn a_driver_that_passes_a_picture_on_too_late_is_noticed() {
    const PERIOD: u64 = 11_111_111;
    let mut bench = Bench::new();
    let (driver, pictures) = Passing::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, _) = wanted(&bench, HeadsetOutput::Virtual(driver as _));
    let mut runners = Runners::default();
    let mut output = open(&bench.gpu, &wanted, &mut runners).expect("the driver is there").expect("an output");
    assert_eq!(output.feedback(PERIOD), None);
    paint(&mut bench, [1; 3], [2; 3]);
    for late in [false, false, true, false] {
        // Far off, however slow this PC is at the moment.
        let planned_ns = if late { shared_now_ns() - 500_000_000 } else { shared_now_ns() + 60_000_000_000 };
        hand_over(&bench, &mut *output, &moment_at(1, planned_ns));
        pictures.recv_timeout(LONG).expect("the driver gets the picture");
        let start = Instant::now();
        let heard = loop {
            if let Some(feedback) = output.feedback(PERIOD) {
                break feedback;
            }
            assert!(start.elapsed() < LONG, "never heard of a refresh");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!((heard.late, heard.mistimed), (late, u32::from(late)));
    }
}

#[test]
fn a_driver_that_passes_pictures_on_gets_finished_ones() {
    let mut bench = Bench::new();
    let (driver, pictures) = Passing::new(AdapterChoice::Luid(bench.gpu.luid));
    let (wanted, _) = wanted(&bench, HeadsetOutput::Virtual(driver as _));
    let mut runners = Runners::default();
    let mut output = open(&bench.gpu, &wanted, &mut runners).expect("the driver is there").expect("an output");
    for count in 1..=5u8 {
        let (left, right) = ([count * 40, 0, 99], [7, 120, count * 20]);
        paint(&mut bench, left, right);
        let moment = moment(count.into());
        hand_over(&bench, &mut *output, &moment);
        let (pixels, number, vsync) = pictures.recv_timeout(LONG).expect("the driver gets the picture");
        assert_eq!((pixels.size, number), ([SIDE * 2, SIDE], count.into()));
        close(pixels.at(SIDE / 2, SIDE / 2), left, 0);
        close(pixels.at(SIDE + SIDE / 2, SIDE / 2), right, 0);
        assert!((vsync - moment.vsync.time_ns as f64 / 1e9).abs() < 1e-6);
    }
    let start = Instant::now();
    let feedback = loop {
        match output.feedback(11_111_111) {
            Some(feedback) => break feedback,
            None => assert!(start.elapsed() < LONG),
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let ago = shared_now_ns() - feedback.vsync_ns.expect("it says when its refresh was");
    assert!((1_000_000..1_000_000_000).contains(&ago), "{ago}");
    drop(output);
    bench.complaints();
}
