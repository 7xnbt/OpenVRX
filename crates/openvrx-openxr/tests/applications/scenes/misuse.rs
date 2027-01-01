//! Programs that do it wrong: whatever they pass, they get the error the
//! specification names, and can go on.
//!
//! The validation layer would stop these programs before the library sees
//! what they do, so it isn't there; only the last scene has it.

use std::ffi::{c_char, c_void, CString};
use std::ptr::{null, null_mut};

use openvrx_openxr::sys::*;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};

use crate::app::{layer, App, Canvas, Wants, NEW};
use crate::call;
use crate::host::{play, Setup};
#[cfg(windows)]
use crate::painter::d3d11;
use crate::painter::Drawing;
use crate::xr::ok;

fn careless() -> Setup {
    Setup { careless: true, ..Default::default() }
}

/// What a function that has a name for things says: exactly 64 bytes.
fn name_of(call: impl FnOnce(*mut c_char) -> XrResult) -> String {
    let mut room = [0x55u8; 64];
    ok(call(room.as_mut_ptr().cast()));
    crate::xr::text(&room)
}

#[test]
fn an_instance_refuses_what_makes_no_sense() {
    play(careless(), |_| {
        let mut app = App::without_system(&Wants::default(), Drawing::USUAL);
        let (xr, instance) = (app.xr, app.instance);

        // Names of numbers, also of those that don't exist.
        let result = |value| name_of(|room| call!(xr.xrResultToString(instance, XrResult(value), room)));
        assert_eq!(
            [0, -2, 12345, -12345].map(result),
            ["XR_SUCCESS", "XR_ERROR_RUNTIME_FAILURE", "XR_UNKNOWN_SUCCESS_12345", "XR_UNKNOWN_FAILURE_-12345"]
        );
        let structure = |ty| name_of(|room| call!(xr.xrStructureTypeToString(instance, ty, room)));
        assert_eq!(structure(XrStructureType::FRAME_END_INFO), "XR_TYPE_FRAME_END_INFO");
        assert_eq!(structure(XrStructureType(987_654)), "XR_UNKNOWN_STRUCTURE_TYPE_987654");

        // The headset.
        let mut system = 77;
        let get_system =
            |form_factor, system: &mut XrSystemId| call!(xr.xrGetSystem(instance, &XrSystemGetInfo { form_factor, ..Default::default() }, system));
        assert_eq!(get_system(XR_FORM_FACTOR_HANDHELD_DISPLAY, &mut system), XrResult::ERROR_FORM_FACTOR_UNSUPPORTED);
        assert_eq!(get_system(99, &mut system), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(call!(xr.xrGetSystem(instance, null(), &mut system)), XrResult::ERROR_VALIDATION_FAILURE);
        let good = XrSystemGetInfo { form_factor: XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY, ..Default::default() };
        assert_eq!(call!(xr.xrGetSystem(instance, &good, null_mut())), XrResult::ERROR_VALIDATION_FAILURE);
        let wrong_type = XrSystemGetInfo { ty: XrStructureType::FRAME_END_INFO, ..good };
        assert_eq!(call!(xr.xrGetSystem(instance, &wrong_type, &mut system)), XrResult::ERROR_VALIDATION_FAILURE);
        for unknown in [XR_NULL_SYSTEM_ID, 99] {
            let mut properties = XrSystemProperties::default();
            assert_eq!(call!(xr.xrGetSystemProperties(instance, unknown, &mut properties)), XrResult::ERROR_SYSTEM_INVALID);
            let mut count = 0;
            let modes = |count: &mut u32| {
                let stereo = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
                call!(xr.xrEnumerateEnvironmentBlendModes(instance, unknown, stereo, 0, count, null_mut()))
            };
            assert_eq!(modes(&mut count), XrResult::ERROR_SYSTEM_INVALID);
        }
        app.find_system(Drawing::USUAL);
        let (system, mono) = (app.system, XR_VIEW_CONFIGURATION_TYPE_PRIMARY_MONO);
        let mut count = 0;
        assert_eq!(
            call!(xr.xrEnumerateViewConfigurationViews(instance, system, mono, 0, &mut count, null_mut())),
            XrResult::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED
        );

        // Lists: too little room, and none although some was promised.
        let stereo = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
        let mut views = [XrViewConfigurationView::default()];
        let views_in = |capacity, count: *mut u32, room| call!(xr.xrEnumerateViewConfigurationViews(instance, system, stereo, capacity, count, room));
        assert_eq!(views_in(1, &mut count, views.as_mut_ptr()), XrResult::ERROR_SIZE_INSUFFICIENT);
        assert_eq!((count, views[0].recommended_image_rect_width), (2, 0), "it says how many there are, and writes nothing");
        assert_eq!(views_in(0, null_mut(), null_mut()), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(views_in(2, &mut count, null_mut()), XrResult::ERROR_VALIDATION_FAILURE);

        // Paths.
        let path = |text: &str| {
            let (text, mut path) = (CString::new(text).unwrap(), 0);
            call!(xr.xrStringToPath(instance, text.as_ptr(), &mut path))
        };
        for wrong in ["", "user", "/User/hand", "/user//hand", "/user/hand/", "/user/..", &format!("/{}", "a".repeat(256))] {
            assert_eq!(path(wrong), XrResult::ERROR_PATH_FORMAT_INVALID, "{wrong}");
        }
        assert_eq!(path(&format!("/{}", "a".repeat(254))), XrResult::SUCCESS, "the longest one");
        let mut number = 0;
        assert_eq!(call!(xr.xrStringToPath(instance, null(), &mut number)), XrResult::ERROR_VALIDATION_FAILURE);
        for unknown in [XR_NULL_PATH, 123_456] {
            assert_eq!(call!(xr.xrPathToString(instance, unknown, 0, &mut count, null_mut())), XrResult::ERROR_PATH_INVALID);
        }
        let left = app.path("/user/hand/left");
        let mut room = [1 as c_char; 8];
        let short = call!(xr.xrPathToString(instance, left, 8, &mut count, room.as_mut_ptr()));
        assert_eq!((short, count, room), (XrResult::ERROR_SIZE_INSUFFICIENT, 16, [1; 8]));

        // Nothing has happened yet that the program could be told.
        assert_eq!(call!(xr.xrPollEvent(instance, null_mut())), XrResult::ERROR_VALIDATION_FAILURE);
        let mut event = XrEventDataBuffer::default();
        assert_eq!(call!(xr.xrPollEvent(instance, &mut event)), XrResult::EVENT_UNAVAILABLE);
        app.leave();
    });
}

#[test]
fn a_session_needs_everything_it_was_promised() {
    play(careless(), |_| {
        // Nobody asked what the graphics device has to be like.
        let mut app = App::without_system(&Wants::default(), Drawing::USUAL);
        let info = XrSystemGetInfo { form_factor: XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY, ..Default::default() };
        ok(call!(app.xr.xrGetSystem(app.instance, &info, &mut app.system)));
        let create = |app: &App, system_id, next: *const c_void| {
            let info = XrSessionCreateInfo { next: next.cast_mut(), system_id, ..Default::default() };
            let mut session = XrSession::NULL;
            (call!(app.xr.xrCreateSession(app.instance, &info, &mut session)), session)
        };
        #[cfg(windows)]
        let device = d3d11::device_of(D3D_DRIVER_TYPE_WARP).expect("Windows' own renderer");
        #[cfg(windows)]
        let early = XrGraphicsBindingD3D11KHR { device: windows::core::Interface::as_raw(&device), ..Default::default() };
        // Nobody looks at these before the question was asked.
        #[cfg(not(windows))]
        let early = XrGraphicsBindingVulkanKHR { instance: null_mut::<c_void>().wrapping_add(16), ..Default::default() };
        assert_eq!(create(&app, app.system, (&raw const early).cast()).0, XrResult::ERROR_GRAPHICS_REQUIREMENTS_CALL_MISSING);
        app.find_system(Drawing::USUAL);
        let binding = app.painter().binding();

        // No device, no device behind the pointer, no such headset.
        assert_eq!(create(&app, app.system, null()).0, XrResult::ERROR_GRAPHICS_DEVICE_INVALID);
        #[cfg(windows)]
        let nothing = XrGraphicsBindingD3D11KHR::default();
        #[cfg(not(windows))]
        let nothing = XrGraphicsBindingVulkanKHR::default();
        assert_eq!(create(&app, app.system, (&raw const nothing).cast()).0, XrResult::ERROR_GRAPHICS_DEVICE_INVALID);
        assert_eq!(create(&app, 99, binding).0, XrResult::ERROR_SYSTEM_INVALID);
        // The test's headset hangs on Windows' own renderer, so a graphics
        // card is always the wrong one.  Linux has only one renderer here.
        #[cfg(windows)]
        match d3d11::device_of(D3D_DRIVER_TYPE_HARDWARE) {
            Some(device) => {
                let binding = XrGraphicsBindingD3D11KHR { device: windows::core::Interface::as_raw(&device), ..Default::default() };
                assert_eq!(create(&app, app.system, (&raw const binding).cast()).0, XrResult::ERROR_GRAPHICS_DEVICE_INVALID, "another card");
            }
            None => eprintln!("there is no graphics card to be the wrong one"),
        }
        let mut session = XrSession::NULL;
        assert_eq!(call!(app.xr.xrCreateSession(app.instance, null(), &mut session)), XrResult::ERROR_VALIDATION_FAILURE);

        app.open_session();
        let binding = app.painter().binding();
        assert_eq!(create(&app, app.system, binding), (XrResult::ERROR_LIMIT_REACHED, XrSession::NULL), "a second one");

        // It hasn't begun.
        let (xr, session) = (app.xr, app.session);
        let begin = |kind| call!(xr.xrBeginSession(session, &XrSessionBeginInfo { primary_view_configuration_type: kind, ..Default::default() }));
        assert_eq!(call!(xr.xrEndSession(session)), XrResult::ERROR_SESSION_NOT_RUNNING);
        assert_eq!(call!(xr.xrRequestExitSession(session)), XrResult::ERROR_SESSION_NOT_RUNNING);
        let mut frame = XrFrameState::default();
        assert_eq!(call!(xr.xrWaitFrame(session, null(), &mut frame)), XrResult::ERROR_SESSION_NOT_RUNNING);
        assert_eq!(begin(XR_VIEW_CONFIGURATION_TYPE_PRIMARY_MONO), XrResult::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED);
        app.until(XrSessionState::FOCUSED);
        // It has, and nobody asked it to end.
        assert_eq!(begin(XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO), XrResult::ERROR_SESSION_RUNNING);
        assert_eq!(call!(xr.xrEndSession(session)), XrResult::ERROR_SESSION_NOT_STOPPING);

        // Spaces.
        let mut space = XrSpace::NULL;
        let create = |kind, pose, space: &mut XrSpace| {
            let info = XrReferenceSpaceCreateInfo { reference_space_type: kind, pose_in_reference_space: pose, ..Default::default() };
            call!(xr.xrCreateReferenceSpace(session, &info, space))
        };
        let (stage, here) = (XR_REFERENCE_SPACE_TYPE_STAGE, XrPosef::IDENTITY);
        assert_eq!(create(stage, XrPosef::default(), &mut space), XrResult::ERROR_POSE_INVALID, "a rotation of length 0");
        let nowhere = XrPosef { position: XrVector3f { x: f32::NAN, y: 0.0, z: 0.0 }, ..here };
        assert_eq!(create(stage, nowhere, &mut space), XrResult::ERROR_POSE_INVALID);
        for kind in [0, XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR] {
            assert_eq!(create(kind, here, &mut space), XrResult::ERROR_REFERENCE_SPACE_UNSUPPORTED, "{kind}");
        }
        assert_eq!(space, XrSpace::NULL);
        assert_eq!(create(stage, here, &mut space), XrResult::SUCCESS);
        let mut location = XrSpaceLocation::default();
        for time in [0, -5] {
            assert_eq!(call!(xr.xrLocateSpace(space, space, time, &mut location)), XrResult::ERROR_TIME_INVALID);
        }
        assert_eq!(call!(xr.xrLocateSpace(space, space, 1, null_mut())), XrResult::ERROR_VALIDATION_FAILURE);
        // Years from now nothing is known any better; it still has to answer.
        for time in [1, i64::MAX] {
            assert_eq!(call!(xr.xrLocateSpace(space, space, time, &mut location)), XrResult::SUCCESS, "{time}");
            assert!(location.pose.position.x.is_finite());
        }
        app.leave();
    });
}

#[test]
fn handles_that_are_nothing_are_harmless() {
    play(careless(), |_| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.poll();
        let (xr, session) = (app.xr, app.session);
        let space = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
        let gone = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
        ok(call!(xr.xrDestroySpace(gone)));
        let canvas = app.canvas([8, 8, 1]);
        let set = app.action_set("set", 0);
        let action = app.action(set, "act", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let invalid = XrResult::ERROR_HANDLE_INVALID;
        let mut location = XrSpaceLocation::default();
        // Nothing, made up, destroyed, and alive but something else.
        let wrong = [0, 1, 0xdead_beef, u64::MAX, gone.0, canvas.swapchain.0, session.0, action.0, set.0, app.instance.0];
        for handle in wrong {
            assert_eq!(call!(xr.xrLocateSpace(XrSpace(handle), space, 1, &mut location)), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrLocateSpace(space, XrSpace(handle), 1, &mut location)), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrDestroySpace(XrSpace(handle))), invalid, "{handle:#x}");
        }
        for handle in [0, 1, 0xdead_beef, u64::MAX, space.0, session.0, action.0] {
            let swapchain = XrSwapchain(handle);
            let (mut index, mut count) = (0, 0);
            assert_eq!(call!(xr.xrAcquireSwapchainImage(swapchain, null(), &mut index)), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrWaitSwapchainImage(swapchain, &XrSwapchainImageWaitInfo::default())), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrReleaseSwapchainImage(swapchain, null())), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrEnumerateSwapchainImages(swapchain, 0, &mut count, null_mut())), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrDestroySwapchain(swapchain)), invalid, "{handle:#x}");
        }
        for handle in [0, 7, u64::MAX, space.0, canvas.swapchain.0] {
            let mut frame = XrFrameState::default();
            assert_eq!(call!(xr.xrWaitFrame(XrSession(handle), null(), &mut frame)), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrBeginFrame(XrSession(handle), null())), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrEndSession(XrSession(handle))), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrDestroySession(XrSession(handle))), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrDestroyActionSet(XrActionSet(handle))), invalid, "{handle:#x}");
            assert_eq!(call!(xr.xrDestroyAction(XrAction(handle))), invalid, "{handle:#x}");
            let state = XrActionStateGetInfo { action: XrAction(handle), ..Default::default() };
            let mut said = XrActionStateBoolean::default();
            assert_eq!(call!(xr.xrGetActionStateBoolean(session, &state, &mut said)), invalid, "{handle:#x}");
        }
        ok(call!(xr.xrLocateSpace(space, space, 1, &mut location)));

        // With the session goes everything that belongs to it, but not the
        // actions.
        ok(call!(xr.xrDestroySession(session)));
        assert_eq!(call!(xr.xrLocateSpace(space, space, 1, &mut location)), invalid);
        assert_eq!(call!(xr.xrDestroySwapchain(canvas.swapchain)), invalid);
        assert_eq!(call!(xr.xrDestroySession(session)), invalid);
        ok(call!(xr.xrDestroyAction(action)));
        ok(call!(xr.xrDestroyActionSet(set)));
        app.session = XrSession::NULL;
        app.running = false;
        app.leave();
    });
}

#[test]
fn images_have_to_be_taken_in_order() {
    play(careless(), |_| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.poll();
        let canvas = app.canvas([8, 8, 1]);
        let (xr, swapchain) = (app.xr, canvas.swapchain);
        let mut index = 0;
        let mut acquire = || call!(xr.xrAcquireSwapchainImage(swapchain, null(), &mut index));
        let wait = || call!(xr.xrWaitSwapchainImage(swapchain, &XrSwapchainImageWaitInfo { timeout: 0, ..Default::default() }));
        let release = || call!(xr.xrReleaseSwapchainImage(swapchain, null()));
        let order = XrResult::ERROR_CALL_ORDER_INVALID;
        assert_eq!((wait(), release()), (order, order), "nothing is acquired");
        assert_eq!(acquire(), XrResult::SUCCESS);
        assert_eq!(release(), order, "nobody waited");
        assert_eq!(wait(), XrResult::SUCCESS);
        assert_eq!(wait(), order, "the one that was waited for has to go first");
        assert_eq!([acquire(), acquire(), acquire()], [XrResult::SUCCESS; 3]);
        assert_eq!(acquire(), order, "there are only four");
        for _ in 0..3 {
            assert_eq!((release(), wait()), (XrResult::SUCCESS, XrResult::SUCCESS));
        }
        assert_eq!(release(), XrResult::SUCCESS);
        assert_eq!(release(), order);
        assert_eq!(call!(xr.xrWaitSwapchainImage(swapchain, null())), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(call!(xr.xrAcquireSwapchainImage(swapchain, null(), null_mut())), XrResult::ERROR_VALIDATION_FAILURE);

        let mut made = XrSwapchain::NULL;
        let good = app.canvas_info([8, 8, 1], canvas.format);
        let mut create = |info: &XrSwapchainCreateInfo| call!(xr.xrCreateSwapchain(app.session, info, &mut made));
        let wrong = [
            XrSwapchainCreateInfo { width: 0, ..good },
            XrSwapchainCreateInfo { height: 1 << 20, ..good },
            XrSwapchainCreateInfo { array_size: 0, ..good },
            XrSwapchainCreateInfo { mip_count: 5, ..good },
            XrSwapchainCreateInfo { mip_count: 0, ..good },
            XrSwapchainCreateInfo { sample_count: 0, ..good },
            XrSwapchainCreateInfo { face_count: 2, ..good },
            XrSwapchainCreateInfo { create_flags: 0x80, ..good },
        ];
        for info in &wrong {
            assert_eq!(create(info), XrResult::ERROR_VALIDATION_FAILURE, "{info:?}");
        }
        app.leave();
    });
}

/// A frame that is refused can be ended again with better layers.
#[test]
fn a_frame_with_wrong_layers_is_refused_as_a_whole() {
    play(careless(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::USUAL);
        app.poll();
        let canvas = app.canvas([8, 8, 2]);
        let untouched = app.canvas([8, 8, 1]);
        let depth = app.create(&app.canvas_info([8, 8, 1], app.painter().depth_format()));
        app.acquire(&depth);
        app.release(&depth);
        app.paint(&canvas, &[(0, [0, 0, 8, 8], [1.0; 4])]);
        let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
        let gone = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
        ok(call!(app.xr.xrDestroySpace(gone)));
        let good = XrCompositionLayerQuad {
            space,
            sub_image: canvas.sub_image(0),
            pose: XrPosef::IDENTITY,
            size: XrExtent2Df { width: 1.0, height: 1.0 },
            ..Default::default()
        };
        let frame = app.begin_frame();
        let time = frame.predicted_display_time;
        let end = |quad: &XrCompositionLayerQuad| app.try_end_frame(time, &[layer(&good), layer(quad)]);
        let image = |canvas: &Canvas, slice, rect| XrCompositionLayerQuad { sub_image: canvas.part_of(slice, rect), ..good };
        let rect = XrResult::ERROR_SWAPCHAIN_RECT_INVALID;
        assert_eq!(end(&image(&canvas, 0, [0, 0, 9, 8])), rect);
        assert_eq!(end(&image(&canvas, 0, [4, 4, 8, 1])), rect);
        assert_eq!(end(&image(&canvas, 0, [0, 0, 0, 0])), rect);
        assert_eq!(end(&image(&canvas, 2, [0, 0, 8, 8])), XrResult::ERROR_VALIDATION_FAILURE, "a slice it hasn't got");
        assert_eq!(end(&image(&untouched, 0, [0, 0, 8, 8])), XrResult::ERROR_LAYER_INVALID, "nothing was drawn yet");
        assert_eq!(end(&image(&depth, 0, [0, 0, 8, 8])), XrResult::ERROR_LAYER_INVALID, "depth isn't a picture");
        assert_eq!(end(&XrCompositionLayerQuad { space: gone, ..good }), XrResult::ERROR_HANDLE_INVALID);
        assert_eq!(end(&XrCompositionLayerQuad { pose: XrPosef::default(), ..good }), XrResult::ERROR_POSE_INVALID);
        assert_eq!(end(&XrCompositionLayerQuad { eye_visibility: 5, ..good }), XrResult::ERROR_VALIDATION_FAILURE);
        // A shape of an extension this program doesn't use, and no shape.
        let cylinder = XrStructureType::COMPOSITION_LAYER_CYLINDER_KHR;
        assert_eq!(end(&XrCompositionLayerQuad { ty: cylinder, ..good }), XrResult::ERROR_LAYER_INVALID);
        assert_eq!(app.try_end_frame(time, &[null()]), XrResult::ERROR_LAYER_INVALID);
        assert_eq!(app.try_end_frame(time, &[layer(&good); 17]), XrResult::ERROR_LAYER_LIMIT_EXCEEDED);
        assert_eq!(app.try_end_frame(0, &[layer(&good)]), XrResult::ERROR_TIME_INVALID);
        for (mode, error) in
            [(XR_ENVIRONMENT_BLEND_MODE_ADDITIVE, XrResult::ERROR_ENVIRONMENT_BLEND_MODE_UNSUPPORTED), (0, XrResult::ERROR_VALIDATION_FAILURE)]
        {
            let info = XrFrameEndInfo { display_time: time, environment_blend_mode: mode, ..Default::default() };
            assert_eq!(call!(app.xr.xrEndFrame(app.session, &info)), error);
        }
        let without_layers =
            XrFrameEndInfo { display_time: time, environment_blend_mode: XR_ENVIRONMENT_BLEND_MODE_OPAQUE, layer_count: 1, ..Default::default() };
        assert_eq!(call!(app.xr.xrEndFrame(app.session, &without_layers)), XrResult::ERROR_VALIDATION_FAILURE);
        // Views: none, and one that is no view.
        let projection = XrCompositionLayerProjection { space, view_count: 2, ..Default::default() };
        assert_eq!(app.try_end_frame(time, &[layer(&projection)]), XrResult::ERROR_VALIDATION_FAILURE);
        let views = [XrCompositionLayerProjectionView { ty: XrStructureType::VIEW, ..Default::default() }; 2];
        let projection = XrCompositionLayerProjection { views: views.as_ptr(), ..projection };
        assert_eq!(app.try_end_frame(time, &[layer(&projection)]), XrResult::ERROR_VALIDATION_FAILURE);

        app.end_frame(&frame, &[layer(&good)]);
        assert_eq!(world.frame(time).layer_count, 1);
        app.leave();
    });
}

#[test]
fn actions_follow_the_rules() {
    play(careless(), |_| {
        let app = App::start(&Wants::default(), Drawing::USUAL);
        let (xr, session) = (app.xr, app.session);
        let [left, right] = app.hands();
        let boolean = XR_ACTION_TYPE_BOOLEAN_INPUT;
        let set = app.try_action_set("play", "Play", 0).unwrap();
        let other = app.try_action_set("menu", "Menu", 0).unwrap();
        let name = |name, label| app.try_action_set(name, label, 0).unwrap_err();
        assert_eq!(name("play", "Other"), XrResult::ERROR_NAME_DUPLICATED);
        assert_eq!(name("other", "Play"), XrResult::ERROR_LOCALIZED_NAME_DUPLICATED);
        assert_eq!(name("", "Other"), XrResult::ERROR_NAME_INVALID);
        assert_eq!(name("Other", "Other"), XrResult::ERROR_PATH_FORMAT_INVALID);
        assert_eq!(name("other", ""), XrResult::ERROR_LOCALIZED_NAME_INVALID);
        let grab = app.try_action(set, "grab", "Grab", boolean, &[left, right]).unwrap();
        let aim = app.try_action(set, "aim", "Aim", XR_ACTION_TYPE_POSE_INPUT, &[left]).unwrap();
        let choose = app.try_action(other, "grab", "Grab", boolean, &[]).expect("another set, so the same name is fine");
        let action = |name, label, kind, hands: &[XrPath]| app.try_action(set, name, label, kind, hands).unwrap_err();
        assert_eq!(action("grab", "Other", boolean, &[]), XrResult::ERROR_NAME_DUPLICATED);
        assert_eq!(action("other", "Other", 99, &[]), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(action("other", "Other", boolean, &[left, left]), XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(action("other", "Other", boolean, &[app.path("/user/hand")]), XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(action("other", "Other", boolean, &[98_765]), XrResult::ERROR_PATH_INVALID);

        // Bindings: for nothing, for what the controller hasn't got, for
        // something of another kind.
        assert_eq!(app.suggest("khr/simple_controller", &[]), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(app.suggest("acme/anvil", &[(grab, "input/select/click")]), XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(app.suggest("khr/simple_controller", &[(grab, "input/trigger/click")]), XrResult::ERROR_PATH_UNSUPPORTED);
        // Of an extension this program doesn't use.
        assert_eq!(app.suggest("hp/mixed_reality_controller", &[(grab, "input/trigger/value")]), XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(app.suggest("khr/simple_controller", &[(grab, "input/select/click"), (aim, "input/aim/pose")]), XrResult::SUCCESS);

        // Nothing is attached.
        assert_eq!(app.sync(&[set]), XrResult::ERROR_ACTIONSET_NOT_ATTACHED);
        let info = XrActionStateGetInfo { action: grab, ..Default::default() };
        let mut state = XrActionStateBoolean::default();
        let get = |info: &XrActionStateGetInfo, state: &mut XrActionStateBoolean| call!(xr.xrGetActionStateBoolean(session, info, state));
        assert_eq!(get(&info, &mut state), XrResult::ERROR_ACTIONSET_NOT_ATTACHED);
        let mut profile = XrInteractionProfileState::default();
        assert_eq!(call!(xr.xrGetCurrentInteractionProfile(session, left, &mut profile)), XrResult::ERROR_ACTIONSET_NOT_ATTACHED);
        assert_eq!(app.attach(&[]), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(app.attach(&[set]), XrResult::SUCCESS);

        // Now it is, once and for all.
        assert_eq!(app.attach(&[other]), XrResult::ERROR_ACTIONSETS_ALREADY_ATTACHED);
        assert_eq!(action("late", "Late", boolean, &[]), XrResult::ERROR_ACTIONSETS_ALREADY_ATTACHED);
        assert_eq!(app.suggest("khr/simple_controller", &[(grab, "input/menu/click")]), XrResult::ERROR_ACTIONSETS_ALREADY_ATTACHED);
        assert_eq!(app.sync(&[other]), XrResult::ERROR_ACTIONSET_NOT_ATTACHED);
        assert_eq!(app.sync_for(&[(set, app.path("/user/head"))]), XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(get(&XrActionStateGetInfo { action: choose, ..info }, &mut state), XrResult::ERROR_ACTIONSET_NOT_ATTACHED);
        assert_eq!(get(&XrActionStateGetInfo { action: aim, ..info }, &mut state), XrResult::ERROR_ACTION_TYPE_MISMATCH);
        let of_head = XrActionStateGetInfo { subaction_path: app.path("/user/head"), ..info };
        assert_eq!(get(&of_head, &mut state), XrResult::ERROR_PATH_UNSUPPORTED);
        let mut number = XrActionStateFloat::default();
        assert_eq!(call!(xr.xrGetActionStateFloat(session, &info, &mut number)), XrResult::ERROR_ACTION_TYPE_MISMATCH);
        assert_eq!(call!(xr.xrGetActionStateBoolean(session, null(), &mut state)), XrResult::ERROR_VALIDATION_FAILURE);
        assert_eq!(call!(xr.xrGetActionStateBoolean(session, &info, null_mut())), XrResult::ERROR_VALIDATION_FAILURE);
        let mut space = XrSpace::NULL;
        let pose_of = |action, hand, space: &mut XrSpace| {
            let info = XrActionSpaceCreateInfo { action, subaction_path: hand, pose_in_action_space: XrPosef::IDENTITY, ..Default::default() };
            call!(xr.xrCreateActionSpace(session, &info, space))
        };
        assert_eq!(pose_of(grab, left, &mut space), XrResult::ERROR_ACTION_TYPE_MISMATCH);
        assert_eq!(pose_of(aim, right, &mut space), XrResult::ERROR_PATH_UNSUPPORTED);
        assert_eq!(app.vibrate(grab, left, (1, 0.0, 1.0)), XrResult::ERROR_ACTION_TYPE_MISMATCH);
        assert_eq!(call!(xr.xrGetCurrentInteractionProfile(session, app.path("/user/hand"), &mut profile)), XrResult::ERROR_PATH_UNSUPPORTED);

        // Destroyed actions go on working for the session, but have no name.
        ok(call!(xr.xrDestroyAction(grab)));
        assert_eq!(get(&info, &mut state), XrResult::ERROR_HANDLE_INVALID);
        assert_eq!(app.sync(&[set]), XrResult::SESSION_NOT_FOCUSED, "it hasn't even begun");
        app.leave();
    });
}

/// A program for OpenXR 1.0 doesn't get the functions of 1.1, and one for a
/// version that doesn't exist gets no instance.
#[test]
fn versions_matter() {
    play(careless(), |_| {
        let old = App::without_system(&Wants::default(), Drawing::USUAL);
        assert!(old.xr.xrLocateSpaces.is_none());
        old.leave();
        let new = App::without_system(&NEW, Drawing::USUAL);
        assert!(new.xr.xrLocateSpaces.is_some() && new.xr.xrLocateSpacesKHR.is_none());
        new.leave();
        for version in [make_version(0, 9, 0), make_version(2, 0, 0)] {
            let wants = Wants { version, ..Wants::default() };
            let result = crate::app::create_instance(crate::xr::load(), &wants, Drawing::USUAL);
            assert_eq!(result, Err(XrResult::ERROR_API_VERSION_UNSUPPORTED));
        }
    });
}

/// The validation layer really looks at what the other scenes do.
#[test]
fn the_validation_layer_finds_mistakes() {
    play(Setup { complaints: true, ..Default::default() }, |_| {
        let app = App::without_session(&Wants::default(), Drawing::USUAL);
        let wrong = XrSystemGetInfo { ty: XrStructureType::FRAME_END_INFO, form_factor: 1, ..Default::default() };
        let mut system = 0;
        let result = call!(app.xr.xrGetSystem(app.instance, &wrong, &mut system));
        assert_eq!(result, XrResult::ERROR_VALIDATION_FAILURE);
        app.leave();
    });
}
