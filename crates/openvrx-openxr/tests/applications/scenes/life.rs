//! How a session begins, what interrupts it, and how it ends.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use openvrx_openxr::sys::{XrSessionState as S, *};

use crate::app::{layer, App, Canvas, Wants, PATIENCE};
use crate::call;
use crate::host::{play, Setup};
use crate::painter::Drawing;
use crate::world::{World, ADAPTER, HEADSET};
use crate::xr::{list, ok, text};

/// From the beginning to the program's own wish to quit.
#[test]
fn a_session_goes_through_every_state() {
    play(Setup::default(), |world| {
        let mut app = App::start(&Wants::default(), Drawing::USUAL);
        assert!(app.states().is_empty(), "the program has asked for no events yet");
        app.until(S::FOCUSED);
        assert_eq!(app.states(), [S::IDLE, S::READY, S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
        let [name, key, state] = &world.sessions()[0];
        assert_eq!((name.as_str(), key.as_str(), state.as_str()), ("Test program", "test.openxr", "Focused"));

        assert_eq!(call!(app.xr.xrEndSession(app.session)), XrResult::ERROR_SESSION_NOT_STOPPING);
        ok(call!(app.xr.xrRequestExitSession(app.session)));
        app.until(S::EXITING);
        assert_eq!(app.states()[5..], [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING, S::IDLE, S::EXITING]);
        ok(call!(app.xr.xrDestroySession(app.session)));

        // The same instance can have another session.
        app.events.clear();
        app.open_session();
        app.until(S::FOCUSED);
        app.leave();
    });
}

#[test]
fn the_dashboard_takes_the_focus_and_gives_it_back() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        world.show_dashboard(true);
        app.until(S::VISIBLE);
        for _ in 0..5 {
            app.poll();
            let frame = app.begin_frame();
            assert_eq!(frame.should_render, XR_TRUE, "the user still sees it");
            app.end_frame(&frame, &[]);
        }
        assert_eq!(app.state, S::VISIBLE);
        world.show_dashboard(false);
        app.until(S::FOCUSED);
        app.leave();
    });
}

#[test]
fn the_user_can_end_a_program() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        world.quit();
        app.until(S::EXITING);
        assert_eq!(app.states()[5..], [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING, S::IDLE, S::EXITING]);
        app.leave();
    });
}

/// Ask for the headset, as programs do every few seconds while there is none.
fn get_system(app: &App) -> Result<XrSystemId, XrResult> {
    let info = XrSystemGetInfo { form_factor: XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY, ..Default::default() };
    let mut system = XR_NULL_SYSTEM_ID;
    match call!(app.xr.xrGetSystem(app.instance, &info, &mut system)) {
        XrResult::SUCCESS => Ok(system),
        error => Err(error),
    }
}

/// The user closes OpenVRX.  Programs are told to quit, and the ones that
/// can do without a headset stay and come back.
#[test]
fn the_end_of_the_runtime_ends_the_session() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.empty_frame();
        world.end_runtime();
        app.until(S::EXITING);
        ok(call!(app.xr.xrDestroySession(app.session)));
        assert_eq!(get_system(&app), Err(XrResult::ERROR_FORM_FACTOR_UNAVAILABLE));
        assert_eq!(get_system(&app), Err(XrResult::ERROR_FORM_FACTOR_UNAVAILABLE));
        world.start_runtime();
        app.go_on("the program finds the new runtime", |app| get_system(app) == Ok(app.system));
        app.events.clear();
        app.open_session();
        app.until(S::FOCUSED);
        app.leave();
    });
}

/// The runtime crashes.
#[test]
fn a_program_survives_the_death_of_the_runtime() {
    play(Setup { mortal: true, ..Default::default() }, |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        let canvas = app.canvas([16, 16, 2]);
        app.empty_frame();
        world.kill_runtime();
        app.poll();
        assert_eq!((app.state, app.states().last()), (S::LOSS_PENDING, Some(&S::LOSS_PENDING)));

        // For a moment calls still work, so that the program gets to read
        // its events.  Then they say what is the matter.
        let start = Instant::now();
        let mut state = XrFrameState::default();
        let wait = |state: &mut XrFrameState| call!(app.xr.xrWaitFrame(app.session, std::ptr::null(), state));
        while wait(&mut state) == XrResult::SESSION_LOSS_PENDING {
            assert_eq!(state.should_render, XR_FALSE);
            assert_eq!(call!(app.xr.xrBeginFrame(app.session, std::ptr::null())), XrResult::SESSION_LOSS_PENDING);
            assert_eq!(app.try_end_frame(state.predicted_display_time, &[]), XrResult::SESSION_LOSS_PENDING);
            assert!(start.elapsed() < PATIENCE, "the session is never lost");
        }
        assert_eq!(wait(&mut state), XrResult::ERROR_SESSION_LOST);
        let mut index = 0;
        let acquired = call!(app.xr.xrAcquireSwapchainImage(canvas.swapchain, std::ptr::null(), &mut index));
        assert_eq!(acquired, XrResult::ERROR_SESSION_LOST);
        let mut space = XrSpace::NULL;
        let info = XrReferenceSpaceCreateInfo {
            reference_space_type: XR_REFERENCE_SPACE_TYPE_LOCAL,
            pose_in_reference_space: XrPosef::IDENTITY,
            ..Default::default()
        };
        assert_eq!(call!(app.xr.xrCreateReferenceSpace(app.session, &info, &mut space)), XrResult::ERROR_SESSION_LOST);
        ok(call!(app.xr.xrDestroySwapchain(canvas.swapchain)));
        ok(call!(app.xr.xrDestroySession(app.session)));
        assert_eq!(get_system(&app), Err(XrResult::ERROR_FORM_FACTOR_UNAVAILABLE));
        ok(call!(app.xr.xrDestroyInstance(app.instance)));
    });
}

#[test]
fn a_headset_that_is_unplugged_pauses_the_program() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        world.set_connected(HEADSET, false);
        app.until(S::SYNCHRONIZED);
        app.poll();
        let frame = app.begin_frame();
        assert_eq!(frame.should_render, XR_FALSE);
        app.end_frame(&frame, &[]);
        app.go_on("the headset is missed", |app| get_system(app) == Err(XrResult::ERROR_FORM_FACTOR_UNAVAILABLE));
        let (space, head) = (app.space(XR_REFERENCE_SPACE_TYPE_STAGE), app.space(XR_REFERENCE_SPACE_TYPE_VIEW));
        let (location, velocity) = app.locate(head, space, frame.predicted_display_time);
        assert_eq!((location.location_flags, velocity.velocity_flags), (0, 0));
        world.set_connected(HEADSET, true);
        app.until(S::FOCUSED);
        app.go_on("the headset is back", |app| get_system(app) == Ok(app.system));
        app.leave();
    });
}

/// A program that starts before the headset is plugged in.
#[test]
fn a_program_can_wait_for_a_headset() {
    play(Setup::default(), |world| {
        world.set_connected(HEADSET, false);
        // Without a headset there is no system, so this program doesn't use
        // the usual beginning.
        let mut app = App::without_system(&Wants::default(), Drawing::USUAL);
        assert_eq!(get_system(&app), Err(XrResult::ERROR_FORM_FACTOR_UNAVAILABLE));
        world.set_connected(HEADSET, true);
        app.go_on("the headset is there", |app| get_system(app).is_ok());
        app.find_system(Drawing::USUAL);
        app.open_session();
        app.until(S::FOCUSED);
        app.leave();
    });
}

#[test]
fn two_instances_can_follow_each_other() {
    play(Setup::default(), |_| {
        for round in 0..3 {
            let mut app = App::focused(&Wants::default(), Drawing::USUAL);
            let canvas = app.canvas([16, 16, 1]);
            app.paint(&canvas, &[(0, [0, 0, 16, 16], [1.0; 4])]);
            if round == 1 {
                // Everything goes with the instance.
                ok(call!(app.xr.xrDestroyInstance(app.instance)));
            } else {
                app.poll();
                app.leave();
            }
        }
    });
}

/// What programs do that crash, or call `exit` in the middle of a frame.
#[test]
fn a_program_may_leave_without_a_word() {
    play(Setup { walks_out: true, ..Default::default() }, |_| {
        let app = App::focused(&Wants::default(), Drawing::USUAL);
        let canvas = app.canvas([16, 16, 1]);
        app.acquire(&canvas);
        app.begin_frame();
        let (xr, session) = (app.xr, app.session);
        // Another thread is in the library while the process ends.
        std::thread::spawn(move || loop {
            let mut state = XrFrameState::default();
            let _ = call!(xr.xrWaitFrame(session, std::ptr::null(), &mut state));
        });
        std::thread::sleep(Duration::from_millis(50));
        std::process::exit(0);
    });
}

/// A picture in front of the user, in every frame until somebody ends the
/// process.
fn draw_forever() -> ! {
    let mut app = App::focused(&Wants::default(), Drawing::USUAL);
    // So large that the graphics card is always at work.
    let canvas = app.canvas([2048, 2048, 1]);
    let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
    loop {
        app.poll();
        let frame = app.begin_frame();
        app.paint(&canvas, &[(0, [0, 0, 2048, 2048], [1.0; 4])]);
        show(&app, &canvas, space, &frame);
    }
}

/// End a frame with nothing but this picture.
fn show(app: &App, canvas: &Canvas, space: XrSpace, frame: &XrFrameState) {
    let quad = XrCompositionLayerQuad {
        space,
        sub_image: canvas.sub_image(0),
        pose: XrPosef::IDENTITY,
        size: XrExtent2Df { width: 1.0, height: 1.0 },
        ..Default::default()
    };
    app.end_frame(frame, &[layer(&quad)]);
}

/// The user or the system can end a program at any moment, also while its
/// graphics card draws.  Nobody else notices much of that.
#[test]
fn a_program_may_be_killed_in_the_middle_of_a_frame() {
    play(Setup::default(), |world| {
        if std::env::var_os(ADAPTER).is_some() {
            draw_forever();
        }
        let adapter = world.adapter().to_string();
        for round in 0..6u64 {
            let mut other = Command::new(std::env::current_exe().expect("the path of this program"));
            other.args(std::env::args_os().skip(1)).env(ADAPTER, &adapter);
            // What it writes must not get between this process' questions.
            let mut other = other.stdin(Stdio::null()).stdout(std::io::stderr()).spawn().expect("the program starts");
            let start = Instant::now();
            let mut wait = |what: &str, condition: &dyn Fn() -> bool| {
                while !condition() {
                    if start.elapsed() > PATIENCE {
                        let _ = other.kill();
                        panic!("this takes too long: {what}");
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            };
            wait("it draws", &|| world.newest_frame().is_some_and(|frame| !frame.layers().is_empty()));
            // At another moment of its frame every time.
            std::thread::sleep(Duration::from_micros(1700 * round));
            other.kill().expect("it still runs");
            other.wait().expect("it ends");
            let start = Instant::now();
            while !world.sessions().is_empty() {
                assert!(start.elapsed() < PATIENCE, "its session stays");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        let canvas = app.canvas([16, 16, 1]);
        let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
        app.poll();
        let frame = app.begin_frame();
        app.paint(&canvas, &[(0, [0, 0, 16, 16], [0.0, 1.0, 0.0, 1.0])]);
        show(&app, &canvas, space, &frame);
        let arrived = world.frame(frame.predicted_display_time);
        assert_eq!(canvas.seen_at(world, &arrived.layers()[0].views[0], [0.5, 0.5]), [0, 255, 0, 255]);
        app.leave();
    });
}

fn system_name(app: &App) -> String {
    let mut properties = XrSystemProperties::default();
    ok(call!(app.xr.xrGetSystemProperties(app.instance, app.system, &mut properties)));
    assert_eq!((properties.system_id, properties.graphics_properties.max_layer_count), (app.system, 16));
    let tracking = properties.tracking_properties;
    assert_eq!((tracking.orientation_tracking, tracking.position_tracking), (XR_TRUE, XR_TRUE));
    text(&properties.system_name)
}

/// What a program learns before it has a session.
#[test]
fn the_runtime_says_who_it_is() {
    play(Setup::default(), |_: &World| {
        let app = App::without_session(&Wants::default(), Drawing::USUAL);
        let mut properties = XrInstanceProperties::default();
        ok(call!(app.xr.xrGetInstanceProperties(app.instance, &mut properties)));
        assert_eq!(text(&properties.runtime_name), "OpenVRX");
        assert_eq!(system_name(&app), "OpenVRX Test headset (OpenVRX)");

        let kinds = list(0, |capacity, count, room| call!(app.xr.xrEnumerateViewConfigurations(app.instance, app.system, capacity, count, room)));
        assert_eq!(kinds, [XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO]);
        let mut stereo = XrViewConfigurationProperties::default();
        ok(call!(app.xr.xrGetViewConfigurationProperties(app.instance, app.system, kinds[0], &mut stereo)));
        assert_eq!((stereo.view_configuration_type, stereo.fov_mutable), (kinds[0], XR_TRUE));
        let modes = list(0, |capacity, count, room| {
            call!(app.xr.xrEnumerateEnvironmentBlendModes(app.instance, app.system, kinds[0], capacity, count, room))
        });
        assert_eq!(modes, [XR_ENVIRONMENT_BLEND_MODE_OPAQUE]);
        let views = app.view_sizes();
        assert_eq!(views.len(), 2);
        for view in views {
            assert!(view.recommended_image_rect_width >= 1080 && view.recommended_image_rect_height >= 1200, "{view:?}");
            assert!(view.max_image_rect_width >= view.recommended_image_rect_width);
            assert_eq!((view.recommended_swapchain_sample_count, view.max_swapchain_sample_count), (1, 1));
        }
        let mut room = [0u8; XR_MAX_RESULT_STRING_SIZE];
        ok(call!(app.xr.xrResultToString(app.instance, XrResult::ERROR_HANDLE_INVALID, room.as_mut_ptr().cast())));
        assert_eq!(text(&room), "XR_ERROR_HANDLE_INVALID");
        let mut room = [0u8; XR_MAX_STRUCTURE_NAME_SIZE];
        ok(call!(app.xr.xrStructureTypeToString(app.instance, XrStructureType::FRAME_STATE, room.as_mut_ptr().cast())));
        assert_eq!(text(&room), "XR_TYPE_FRAME_STATE");
        app.leave();
    });
}
