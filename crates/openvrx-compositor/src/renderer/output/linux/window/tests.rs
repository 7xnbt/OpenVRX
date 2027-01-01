use std::sync::Arc;
use std::time::Duration;

use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::Placement;

use super::*;
use crate::renderer::output::linux::chain::tests::gpu;
use crate::renderer::paint::shaders::Compiled;
use crate::renderer::paint::tests::bench::display;
use crate::renderer::schedule::Schedule;
use crate::renderer::wait::Sleeper;

/// What came of some pictures.
#[derive(Debug, Default)]
pub struct Played {
    pub shown: u32,
    pub refreshes: u32,
    pub behind: u32,
}

/// Show pictures as the frame loop does: the left half red, the right half
/// green.
pub fn play(gpu: &Gpu, output: &mut dyn Output, pictures: u32) -> Played {
    let painter = Painter::new(gpu, &Compiled::get().expect("the shaders")).expect("a painter");
    let canvas = Canvas::new(gpu, &Arc::new(display())).expect("a canvas");
    gpu.context.fill(&canvas.eye(0).texture, [1.0, 0.0, 0.0, 1.0]);
    gpu.context.fill(&canvas.eye(1).texture, [0.0, 1.0, 0.0, 1.0]);
    let mut schedule = Schedule::new(shared_now_ns());
    if let Some(refresh_ns) = output.refresh_ns() {
        schedule.set_refresh(refresh_ns);
    }
    schedule.move_to(output.deepest());
    let sleeper = Sleeper::new();
    let mut played = Played::default();
    for _ in 0..pictures {
        let turn = schedule.next(shared_now_ns());
        sleeper.until(turn.start_ns);
        let under_way = schedule.pictures_under_way();
        let moment = Moment { vsync: turn.vsync, lights_up_ns: turn.vsync.time_ns, head: Placement::default(), under_way };
        output.draw(&painter, &canvas, &moment).expect("it draws");
        gpu.context.flush().expect("work");
        played.shown += u32::from(output.present(&moment).expect("it shows") == Shown::Yes);
        if let Some(feedback) = output.feedback(schedule.period_ns()) {
            played.refreshes += 1;
            played.behind = feedback.behind;
            if let Some(vsync_ns) = feedback.vsync_ns {
                schedule.observe(vsync_ns);
            }
        }
    }
    played
}

#[test]
fn a_window_keeps_the_panels_shape_and_leaves_room() {
    assert_eq!(fitting([2160, 1200], [1920, 1080]), [1152, 640]);
    assert_eq!(fitting([400, 200], [1920, 1080]), [400, 200]);
    assert_eq!(fitting([2000, 1000], [0, 0]), [960, 480]);
    assert_eq!(fitting([5000, 10], [1000, 1000]), [600, 64]);
}

#[test]
fn a_window_goes_through_what_there_is() {
    let session = |wayland, x11| Session { wayland, x11, ..Default::default() };
    assert_eq!(desktops(&session(true, true), |_| true), [Desktop::Wayland, Desktop::X11]);
    assert_eq!(desktops(&session(true, true), |name| name == khr::xcb_surface::NAME), [Desktop::X11]);
    assert_eq!(desktops(&session(false, false), |_| true), []);
}

/// In WSLg, or on a desktop.
fn shows(desktop: Desktop) {
    let session = Session::here();
    if !(if desktop == Desktop::Wayland { session.wayland } else { session.x11 }) {
        eprintln!("skipped: there is no such desktop");
        return;
    }
    let gpu = gpu();
    let mut window = Window::open_through(&gpu, desktop, "Test Headset", [2160, 1200]).unwrap_or_else(|refused| panic!("{refused:?}"));
    // A desktop that is busy lets go of images late, and pictures are left out
    // meanwhile.
    let mut shown = 0;
    for _ in 0..10 {
        let report = play(&gpu, &mut window, 90);
        println!("{desktop:?}, {:?}: {report:?}", window.host.size());
        shown += report.shown;
        if shown >= 30 {
            break;
        }
    }
    assert!(shown >= 30, "{shown}");
    assert!(!window.host.is_closed());
    let before = window.chain.size();
    // As when somebody pulls at its corner.
    window.host.state.set_size([320, 178]);
    assert_ne!(before, Some([320, 178]));
    for _ in 0..20 {
        play(&gpu, &mut window, 10);
        if desktop != Desktop::Wayland || window.chain.size() == Some([320, 178]) {
            break;
        }
    }
    if desktop == Desktop::Wayland {
        assert_eq!(window.chain.size(), Some([320, 178]));
    }
    window.host.state.close();
    let painter = Painter::new(&gpu, &Compiled::get().expect("the shaders")).expect("a painter");
    let canvas = Canvas::new(&gpu, &Arc::new(display())).expect("a canvas");
    let moment = Moment {
        vsync: crate::timing::Vsync { index: 1, time_ns: 0 },
        lights_up_ns: 0,
        head: Placement::default(),
        under_way: 1,
    };
    let closed = window.draw(&painter, &canvas, &moment).expect_err("it is closed");
    assert!(!closed.retry && closed.problem.contains("settings"), "{closed:?}");
    drop(window);
    // Its thread ends; another window can follow at once.
    std::thread::sleep(Duration::from_millis(50));
    drop(Window::open_through(&gpu, desktop, "Test Headset", [400, 200]).expect("another window"));
}

#[test]
fn a_window_shows_pictures_through_wayland() {
    shows(Desktop::Wayland);
}

#[test]
fn a_window_shows_pictures_through_x11() {
    shows(Desktop::X11);
}
