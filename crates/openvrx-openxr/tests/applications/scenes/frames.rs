//! The frame loop: when frames come, and what happens when a program leaves
//! the beaten track.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use openvrx_openxr::sys::*;
use windows::Win32::System::Performance::QueryPerformanceCounter;

use crate::app::{layer, App, Wants};
use crate::call;
use crate::host::{play, Setup};
use crate::painter::Drawing;
use crate::xr::ok;

/// The time of the runtime's clock, from Windows' counter.
fn now(app: &App) -> XrTime {
    let (mut counter, mut time) = (0, 0);
    unsafe { QueryPerformanceCounter(&mut counter) }.expect("the counter");
    ok(call!(app.xr.xrConvertWin32PerformanceCounterToTimeKHR(app.instance, &counter, &mut time)));
    time
}

const CLOCK: &[&str] = &["XR_KHR_win32_convert_performance_counter_time"];

#[test]
fn frames_come_at_the_rate_of_the_display() {
    play(Setup::default(), |world| {
        let app = App::focused(&Wants { extensions: CLOCK, ..Default::default() }, Drawing::Direct3D11);
        let period = 1_000_000_000 / 90;
        let (start, mut last) = (Instant::now(), 0);
        for _ in 0..45 {
            let frame = app.begin_frame();
            let ahead = frame.predicted_display_time - now(&app);
            assert!((0..100_000_000).contains(&ahead), "a frame is for {ahead} ns from now");
            assert!((frame.predicted_display_period - period).abs() < 1000, "{} ns", frame.predicted_display_period);
            assert!(frame.predicted_display_time > last, "time goes backwards");
            assert_eq!(frame.should_render, XR_TRUE);
            last = frame.predicted_display_time;
            app.end_frame(&frame, &[]);
        }
        let elapsed = start.elapsed();
        assert!((Duration::from_millis(400)..Duration::from_secs(2)).contains(&elapsed), "45 frames took {elapsed:?} instead of half a second");

        // Times and the counter convert into each other.
        let (mut counter, mut time) = (0, 0);
        ok(call!(app.xr.xrConvertTimeToWin32PerformanceCounterKHR(app.instance, last, &mut counter)));
        ok(call!(app.xr.xrConvertWin32PerformanceCounterToTimeKHR(app.instance, &counter, &mut time)));
        assert!((time - last).abs() < 1000, "{time} instead of {last}");

        // The display slows down, and the frames with it.
        world.set_refresh_rate(60.0);
        let mut app = app;
        app.go_on("frames for 60 Hz", |app| {
            let frame = app.begin_frame();
            app.end_frame(&frame, &[]);
            (frame.predicted_display_period - 1_000_000_000 / 60).abs() < 1000
        });
        app.leave();
    });
}

/// It loads a little with every frame.  It hears the display's own period all the
/// time, and a compositor that is late or stuck doesn't hold it up.
#[test]
fn a_program_that_loads_never_waits_longer_than_a_refresh() {
    play(Setup::default(), |world| {
        let app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let mut last = 0;
        let mut draw = |frames: usize| -> Vec<Duration> {
            let turn = |_| {
                let began = Instant::now();
                let frame = app.begin_frame();
                let took = began.elapsed();
                assert!((frame.predicted_display_period - 1_000_000_000 / 90).abs() < 1000, "{} ns", frame.predicted_display_period);
                assert!(frame.predicted_display_time > last, "time goes backwards");
                last = frame.predicted_display_time;
                app.end_frame(&frame, &[]);
                took
            };
            let mut times: Vec<Duration> = (0..frames).map(turn).collect();
            times.sort();
            times
        };
        world.set_tickets("hurried");
        draw(10);
        world.set_tickets("missing");
        let times = draw(40);
        // Not at once either: the program would only spin.
        assert!((Duration::from_millis(8)..Duration::from_millis(14)).contains(&times[20]), "{times:?}");
        // One that has started waits longer for a compositor that is stuck.
        world.set_tickets("steady");
        draw(10);
        world.set_tickets("missing");
        let times = draw(3);
        assert!(times[2] > Duration::from_millis(200), "{times:?}");
        world.set_tickets("steady");
        draw(10);
        app.leave();
    });
}

/// Frames of a program that begins them without ending them, in the wrong
/// order, or with layers that can't be shown.
#[test]
fn the_order_of_frame_calls_matters() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let begin = |app: &App| call!(app.xr.xrBeginFrame(app.session, std::ptr::null()));
        assert_eq!(begin(&app), XrResult::ERROR_CALL_ORDER_INVALID, "nobody has waited");
        let late = app.try_end_frame(1, &[]);
        assert_eq!(late, XrResult::ERROR_CALL_ORDER_INVALID, "no frame was begun");

        let mut state = XrFrameState::default();
        let wait = |app: &App, state: &mut XrFrameState| ok(call!(app.xr.xrWaitFrame(app.session, std::ptr::null(), state)));
        wait(&app, &mut state);
        assert_eq!(begin(&app), XrResult::SUCCESS);
        assert_eq!(begin(&app), XrResult::ERROR_CALL_ORDER_INVALID, "a frame is begun once");
        let first = state.predicted_display_time;
        wait(&app, &mut state);
        assert!(state.predicted_display_time > first);
        assert_eq!(begin(&app), XrResult::FRAME_DISCARDED, "the one before was never ended");
        app.end_frame(&state, &[]);

        // A frame that is refused can be ended again.
        let frame = app.begin_frame();
        let quad = XrCompositionLayerQuad { space: app.space(XR_REFERENCE_SPACE_TYPE_LOCAL), pose: XrPosef::IDENTITY, ..Default::default() };
        let canvas = app.canvas([16, 16, 1]);
        let never_drawn = XrCompositionLayerQuad { sub_image: canvas.sub_image(0), size: XrExtent2Df { width: 1.0, height: 1.0 }, ..quad };
        let time = frame.predicted_display_time;
        assert_eq!(app.try_end_frame(time, &[layer(&never_drawn)]), XrResult::ERROR_LAYER_INVALID);
        assert_eq!(app.try_end_frame(0, &[]), XrResult::ERROR_TIME_INVALID);
        assert_eq!(app.try_end_frame(-5, &[]), XrResult::ERROR_TIME_INVALID);
        app.paint(&canvas, &[(0, [0, 0, 16, 16], [1.0; 4])]);
        let outside = XrCompositionLayerQuad { sub_image: canvas.part_of(0, [8, 0, 9, 16]), ..never_drawn };
        assert_eq!(app.try_end_frame(time, &[layer(&outside)]), XrResult::ERROR_SWAPCHAIN_RECT_INVALID);
        let many = [layer(&never_drawn); 17];
        assert_eq!(app.try_end_frame(time, &many), XrResult::ERROR_LAYER_LIMIT_EXCEEDED);
        ok(app.try_end_frame(time, &many[..16]));
        assert_eq!(world.frame(time).layer_count, 16, "as many as the system's properties promise");
        app.poll();
        app.leave();
    });
}

/// One thread waits for frames and another one draws them, as engines do it.
#[test]
fn waiting_and_drawing_take_turns_on_two_threads() {
    play(Setup::default(), |_| {
        let app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let (xr, session) = (app.xr, app.session);
        let (sender, frames) = mpsc::channel::<XrTime>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for _ in 0..60 {
                    let mut state = XrFrameState::default();
                    ok(call!(xr.xrWaitFrame(session, std::ptr::null(), &mut state)));
                    sender.send(state.predicted_display_time).expect("the other thread draws");
                }
            });
            let mut last = 0;
            for (number, time) in frames.into_iter().enumerate() {
                assert!(time > last);
                last = time;
                ok(call!(app.xr.xrBeginFrame(app.session, std::ptr::null())));
                // Longer than a frame now and then.
                std::thread::sleep(Duration::from_millis(if number % 7 == 0 { 20 } else { 3 }));
                ok(app.try_end_frame(time, &[]));
            }
        });
        app.leave();
    });
}

/// A thread that waits doesn't wait forever when the session goes away.
#[test]
fn a_waiting_thread_is_let_go() {
    // Not allowed, but programs that quit do it.
    play(Setup { careless: true, ..Default::default() }, |_| {
        let app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let (xr, session) = (app.xr, app.session);
        let mut state = XrFrameState::default();
        ok(call!(xr.xrWaitFrame(session, std::ptr::null(), &mut state)));
        // It was not begun, so the next one has to wait.
        let waiting = std::thread::spawn(move || {
            let mut state = XrFrameState::default();
            let start = Instant::now();
            (call!(xr.xrWaitFrame(session, std::ptr::null(), &mut state)), start.elapsed())
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!waiting.is_finished(), "a second frame before the first was begun");
        ok(call!(xr.xrDestroySession(session)));
        let (result, time) = waiting.join().expect("an answer");
        assert_eq!(result, XrResult::ERROR_HANDLE_INVALID);
        assert!(time < Duration::from_secs(1), "it took {time:?}");
        ok(call!(xr.xrDestroyInstance(app.instance)));
    });
}
