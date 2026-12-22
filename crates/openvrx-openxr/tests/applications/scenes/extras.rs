//! What a program gets when it enables more extensions.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;

use glam::{Quat, Vec3};
use openvrx_openxr::sys::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use crate::app::{create_instance, link, App, Wants};
use crate::call;
use crate::host::{play, Setup};
use crate::painter::Drawing;
use crate::world::{Motion, HEADSET, LEFT};
use crate::xr::{list, load, ok, Functions};

/// What Windows' clock says.
fn counter() -> i64 {
    let mut counter = 0;
    // SAFETY: the pointer is valid.
    unsafe { QueryPerformanceCounter(&mut counter) }.expect("the clock");
    counter
}

#[test]
fn a_program_can_use_the_controllers_without_drawing() {
    play(Setup::default(), |world| {
        let extensions = ["XR_MND_headless", "XR_KHR_win32_convert_performance_counter_time"];
        let wants = Wants { extensions: &extensions, ..Default::default() };
        // It doesn't need a headset either.
        world.set_connected(HEADSET, false);
        let mut app = App::start(&wants, Drawing::Nothing);
        // `until` would draw frames.
        let mut waited = 0;
        while app.state != XrSessionState::FOCUSED {
            app.poll();
            waited += 1;
            assert!(waited < 1000, "the session stays {}", app.state);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        use XrSessionState as S;
        assert_eq!(app.states(), [S::IDLE, S::READY, S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
        assert!(app.formats().is_empty(), "there is nothing to draw on");

        let set = app.action_set("play", 0);
        let grab = app.action(set, "grab", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let hold = app.action(set, "hold", XR_ACTION_TYPE_POSE_INPUT);
        let bindings = [(grab, "input/trigger/click"), (hold, "input/grip/pose")];
        assert_eq!(app.suggest("valve/index_controller", &bindings), XrResult::SUCCESS);
        assert_eq!(app.attach(&[set]), XrResult::SUCCESS);
        world.set_input(LEFT, "/input/trigger/click", 1.0);
        world.set_motion(LEFT, Motion::at([-0.2, 1.0, -0.5]));
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        let [left, right] = app.hands();
        assert_eq!((app.boolean(grab, left).value, app.boolean(grab, right).value), (true, false));

        // Without frames, time comes from Windows' clock.
        let (mut time, mut back) = (0, 0);
        let now = counter();
        ok(call!(app.xr.xrConvertWin32PerformanceCounterToTimeKHR(app.instance, &now, &mut time)));
        ok(call!(app.xr.xrConvertTimeToWin32PerformanceCounterKHR(app.instance, time, &mut back)));
        assert!((back - now).abs() <= 1, "{now} became {back}");
        let mut frequency = 0;
        // SAFETY: the pointer is valid.
        unsafe { QueryPerformanceFrequency(&mut frequency) }.expect("the clock");
        let (mut later, second) = (0, now + frequency);
        ok(call!(app.xr.xrConvertWin32PerformanceCounterToTimeKHR(app.instance, &second, &mut later)));
        assert!((later - time - 1_000_000_000).abs() < 1_000, "a second has {} ns", later - time);
        let (place, _) = app.locate(app.action_space(hold, left, XrPosef::IDENTITY), app.space(XR_REFERENCE_SPACE_TYPE_STAGE), time);
        let distance = Vec3::new(place.pose.position.x, place.pose.position.y, place.pose.position.z).distance(Vec3::new(-0.2, 1.0, -0.5));
        assert!(place.location_flags & XR_SPACE_LOCATION_POSITION_TRACKED_BIT != 0 && distance < 0.15, "{place:?}");

        ok(call!(app.xr.xrRequestExitSession(app.session)));
        app.poll();
        assert_eq!(app.states()[5..], [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING, S::IDLE, S::EXITING]);
        app.leave();
    });
}

/// Joints of a hand, with their velocities.
struct Joints {
    active: bool,
    places: Vec<XrHandJointLocationEXT>,
    speeds: Vec<XrHandJointVelocityEXT>,
}

impl Joints {
    fn find(app: &App, tracker: XrHandTrackerEXT, base: XrSpace, range: Option<XrHandJointsMotionRangeEXT>) -> Self {
        const COUNT: usize = XR_HAND_JOINT_COUNT_EXT;
        let time = app.begin_frame().predicted_display_time;
        ok(app.try_end_frame(time, &[]));
        let garbage = XrHandJointLocationEXT { location_flags: 0xff, radius: -1.0, ..Default::default() };
        let mut speeds = vec![XrHandJointVelocityEXT { velocity_flags: 0xff, ..Default::default() }; COUNT];
        let mut places = vec![garbage; COUNT];
        let mut velocities = XrHandJointVelocitiesEXT { joint_count: COUNT as u32, joint_velocities: speeds.as_mut_ptr(), ..Default::default() };
        let mut locations = XrHandJointLocationsEXT {
            next: (&raw mut velocities).cast(),
            joint_count: COUNT as u32,
            joint_locations: places.as_mut_ptr(),
            ..Default::default()
        };
        let range = range.map(|hand_joints_motion_range| XrHandJointsMotionRangeInfoEXT { hand_joints_motion_range, ..Default::default() });
        let next = range.as_ref().map_or(std::ptr::null_mut(), link);
        let info = XrHandJointsLocateInfoEXT { next, base_space: base, time, ..Default::default() };
        ok(call!(app.xr.xrLocateHandJointsEXT(tracker, &info, &mut locations)));
        Self { active: locations.is_active == XR_TRUE, places, speeds }
    }

    fn position(&self, joint: usize) -> Vec3 {
        let p = self.places[joint].pose.position;
        Vec3::new(p.x, p.y, p.z)
    }

    fn rotation(&self, joint: usize) -> Quat {
        let q = self.places[joint].pose.orientation;
        Quat::from_xyzw(q.x, q.y, q.z, q.w)
    }

    /// Fails unless nothing is said about any joint.
    #[track_caller]
    fn are_unknown(&self) {
        assert!(!self.active && self.places.iter().all(|place| place.location_flags == 0));
        assert!(self.speeds.iter().all(|speed| speed.velocity_flags == 0));
    }
}

/// Bones that aren't turned at all, so that their positions can be added in
/// the head: the wrist 5 cm behind the controller, every finger a straight
/// line of 3 cm bones along the left hand's X axis, shorter by `bent`.
fn straight_hand(bent: f32) -> Vec<([f32; 3], Quat)> {
    let bone = |i: usize| match i {
        0 => [0.0; 3],
        1 => [0.0, 0.0, 0.05],
        // Where each finger begins, relative to the wrist.
        2 | 6 | 11 | 16 | 21 => [0.02, i as f32 * 0.001, -0.01],
        26.. => [0.0; 3],
        _ => [0.03 - bent, 0.0, 0.0],
    };
    (0..31).map(|i| (bone(i), Quat::IDENTITY)).collect()
}

#[test]
fn fingers_are_where_the_controller_says() {
    let extensions = ["XR_EXT_hand_tracking", "XR_EXT_hand_joints_motion_range"];
    let wants = Wants { extensions: &extensions, ..Default::default() };
    play(Setup::default(), |world| {
        const SKELETON: &str = "/input/skeleton/left";
        let mut app = App::focused(&wants, Drawing::Direct3D11);
        let mut hands = XrSystemHandTrackingPropertiesEXT::default();
        let mut system = XrSystemProperties { next: (&raw mut hands).cast(), ..Default::default() };
        ok(call!(app.xr.xrGetSystemProperties(app.instance, app.system, &mut system)));
        assert_eq!(hands.supports_hand_tracking, XR_TRUE);
        let [left, right] = [XR_HAND_LEFT_EXT, XR_HAND_RIGHT_EXT].map(|hand| {
            let info = XrHandTrackerCreateInfoEXT { hand, hand_joint_set: XR_HAND_JOINT_SET_DEFAULT_EXT, ..Default::default() };
            let mut tracker = XrHandTrackerEXT::NULL;
            ok(call!(app.xr.xrCreateHandTrackerEXT(app.session, &info, &mut tracker)));
            tracker
        });
        let stage = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
        let find = |app: &App, tracker, range| Joints::find(app, tracker, stage, range);
        // These controllers know nothing about fingers.
        find(&app, left, None).are_unknown();
        let [device, _] = world.take("knuckles", true);
        world.set_motion(device, Motion::at([1.0, 1.0, 1.0]));
        find(&app, left, None).are_unknown();

        // A hand that is open, and closed around the controller.
        world.set_bones(device, SKELETON, false, &straight_hand(0.0));
        world.set_bones(device, SKELETON, true, &straight_hand(0.01));
        let open = find(&app, left, None);
        assert!(open.active);
        let everything = XR_SPACE_LOCATION_ORIENTATION_VALID_BIT
            | XR_SPACE_LOCATION_POSITION_VALID_BIT
            | XR_SPACE_LOCATION_ORIENTATION_TRACKED_BIT
            | XR_SPACE_LOCATION_POSITION_TRACKED_BIT;
        assert!(open.places.iter().all(|place| place.location_flags == everything && (0.005..0.03).contains(&place.radius)));
        assert!(open.speeds.iter().all(|speed| speed.velocity_flags == 0), "nobody measures how fast fingers move");
        let near = |found: Vec3, wanted: [f32; 3]| assert!(found.distance(wanted.into()) < 1e-4, "{found} instead of {wanted:?}");
        near(open.position(1), [1.0, 1.0, 1.05]);
        near(open.position(6), [1.02, 1.006, 1.04]);
        near(open.position(10), [1.14, 1.006, 1.04]);
        near(open.position(25), [1.14, 1.021, 1.04]);
        near(open.position(0), [1.035, 1.011, 1.04]);
        // A joint looks along its bone, with the back of the hand above.
        for joint in [0, 6, 10, 14, 25] {
            near(open.rotation(joint) * Vec3::NEG_Z, [1.0, 0.0, 0.0]);
            near(open.rotation(joint) * Vec3::Y, [0.0, -1.0, 0.0]);
        }
        // The user would hold nothing, or holds the controller.
        let tip = |range| find(&app, left, Some(range)).position(10);
        near(tip(XR_HAND_JOINTS_MOTION_RANGE_UNOBSTRUCTED_EXT), [1.14, 1.006, 1.04]);
        near(tip(XR_HAND_JOINTS_MOTION_RANGE_CONFORMING_TO_CONTROLLER_EXT), [1.10, 1.006, 1.04]);
        find(&app, right, None).are_unknown();

        // The dashboard takes the hands as well.
        world.show_dashboard(true);
        app.until(XrSessionState::VISIBLE);
        find(&app, left, None).are_unknown();
        world.show_dashboard(false);
        app.until(XrSessionState::FOCUSED);
        assert!(find(&app, left, None).active);
        for tracker in [left, right] {
            ok(call!(app.xr.xrDestroyHandTrackerEXT(tracker)));
        }
        app.leave();
    });
}

#[test]
fn what_the_lenses_never_show_is_told() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants { extensions: &["XR_KHR_visibility_mask"], ..Default::default() }, Drawing::Direct3D11);
        let mask = |app: &App, eye: u32, kind: XrVisibilityMaskTypeKHR| {
            let mut mask = XrVisibilityMaskKHR::default();
            let get = |mask: &mut XrVisibilityMaskKHR| {
                ok(call!(app.xr.xrGetVisibilityMaskKHR(app.session, XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO, eye, kind, mask)));
            };
            get(&mut mask);
            let mut vertices = vec![XrVector2f::default(); mask.vertex_count_output as usize];
            let mut indices = vec![u32::MAX; mask.index_count_output as usize];
            if !vertices.is_empty() {
                (mask.vertex_capacity_input, mask.index_capacity_input) = (mask.vertex_count_output, mask.index_count_output);
                (mask.vertices, mask.indices) = (vertices.as_mut_ptr(), indices.as_mut_ptr());
                get(&mut mask);
            }
            assert!(indices.iter().all(|index| (*index as usize) < vertices.len()));
            (vertices, indices)
        };
        let every = [
            XR_VISIBILITY_MASK_TYPE_HIDDEN_TRIANGLE_MESH_KHR,
            XR_VISIBILITY_MASK_TYPE_VISIBLE_TRIANGLE_MESH_KHR,
            XR_VISIBILITY_MASK_TYPE_LINE_LOOP_KHR,
        ];
        for kind in every {
            assert!(mask(&app, 0, kind).0.is_empty(), "nothing is known about the lenses");
        }

        // The upper left corner is cut off, and the lower right one.
        world.hide(&[[0.0, 0.0], [0.5, 0.0], [0.0, 0.5], [1.0, 1.0], [1.0, 0.75], [0.75, 1.0]]);
        app.go_on("the mask changes", |app| app.heard::<XrEventDataVisibilityMaskChangedKHR>().len() >= 2);
        let news = app.heard::<XrEventDataVisibilityMaskChangedKHR>();
        assert_eq!(news.iter().map(|event| event.view_index).collect::<Vec<_>>(), [0, 1]);
        let frame = app.begin_frame();
        app.end_frame(&frame, &[]);
        let (_, views) = app.eyes(app.space(XR_REFERENCE_SPACE_TYPE_VIEW), frame.predicted_display_time);
        for (eye, view) in views.iter().enumerate() {
            let [left, right, up, down] = [view.fov.angle_left, view.fov.angle_right, view.fov.angle_up, view.fov.angle_down].map(f32::tan);
            let (hidden, indices) = mask(&app, eye as u32, XR_VISIBILITY_MASK_TYPE_HIDDEN_TRIANGLE_MESH_KHR);
            assert_eq!((hidden.len(), indices.len()), (6, 6));
            for corner in [[left, up], [(left + right) / 2.0, up], [left, (up + down) / 2.0], [right, down]] {
                let is_there = hidden.iter().any(|v| (v.x - corner[0]).abs() < 1e-4 && (v.y - corner[1]).abs() < 1e-4);
                assert!(is_there, "eye {eye}: {corner:?} isn't in {hidden:?}");
            }
            let (outline, around) = mask(&app, eye as u32, XR_VISIBILITY_MASK_TYPE_LINE_LOOP_KHR);
            assert_eq!(outline.len(), around.len());
            assert!(outline.iter().all(|v| v.x - left + up - v.y > 0.3), "the corner is outside");
            assert_eq!(mask(&app, eye as u32, XR_VISIBILITY_MASK_TYPE_VISIBLE_TRIANGLE_MESH_KHR).1.len() % 3, 0);
        }
        app.leave();
    });
}

#[test]
fn the_rate_of_the_display_is_told() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants { extensions: &["XR_FB_display_refresh_rate"], ..Default::default() }, Drawing::Direct3D11);
        let rates = |app: &App| {
            let all = list(0.0, |capacity, count, room| call!(app.xr.xrEnumerateDisplayRefreshRatesFB(app.session, capacity, count, room)));
            let mut now = 0.0;
            ok(call!(app.xr.xrGetDisplayRefreshRateFB(app.session, &mut now)));
            (all, now)
        };
        let ask = |app: &App, rate: f32| call!(app.xr.xrRequestDisplayRefreshRateFB(app.session, rate));
        assert_eq!(rates(&app), (vec![90.0], 90.0));
        assert_eq!(
            [0.0, 90.0, 120.0].map(|rate| ask(&app, rate)),
            [XrResult::SUCCESS, XrResult::SUCCESS, XrResult::ERROR_DISPLAY_REFRESH_RATE_UNSUPPORTED_FB]
        );
        // The user changes it.
        world.set_refresh_rate(72.0);
        app.go_on("the rate changes", |app| !app.heard::<XrEventDataDisplayRefreshRateChangedFB>().is_empty());
        let news = app.heard::<XrEventDataDisplayRefreshRateChangedFB>();
        assert_eq!((news[0].from_display_refresh_rate, news[0].to_display_refresh_rate), (90.0, 72.0));
        assert_eq!(rates(&app), (vec![72.0], 72.0));
        app.leave();
    });
}

#[test]
fn a_program_hears_whether_the_headset_is_worn() {
    play(Setup::default(), |world| {
        let wants = Wants { extensions: &["XR_EXT_user_presence"], ..Default::default() };
        let mut app = App::start(&wants, Drawing::Direct3D11);
        let can_tell = |app: &App| {
            let mut presence = XrSystemUserPresencePropertiesEXT::default();
            let mut system = XrSystemProperties { next: (&raw mut presence).cast(), ..Default::default() };
            ok(call!(app.xr.xrGetSystemProperties(app.instance, app.system, &mut system)));
            presence.supports_user_presence == XR_TRUE
        };
        let told =
            |app: &App| app.heard::<XrEventDataUserPresenceChangedEXT>().iter().map(|event| event.is_user_present == XR_TRUE).collect::<Vec<_>>();
        assert!(!can_tell(&app), "this headset has no sensor");
        world.set_worn(true);
        app.go_on("the sensor is there", |app| can_tell(app));
        app.until(XrSessionState::FOCUSED);
        assert_eq!(told(&app), [true], "told once at the beginning");
        world.set_worn(false);
        app.go_on("the headset is taken off", |app| told(app) == [true, false]);
        world.set_worn(true);
        app.go_on("it is put on again", |app| told(app) == [true, false, true]);
        app.leave();
    });
}

/// A message, as a program hears it.
#[derive(Debug, Clone, PartialEq)]
struct Heard {
    severity: XrDebugUtilsMessageSeverityFlagsEXT,
    kind: XrDebugUtilsMessageTypeFlagsEXT,
    function: String,
    id: String,
    text: String,
    /// Names of the objects it is about.
    objects: Vec<String>,
    /// What the program was doing.
    labels: Vec<String>,
}

/// Everything a messenger was told.
#[derive(Default)]
struct Ear(Mutex<Vec<Heard>>);

impl Ear {
    /// A messenger that writes down what it hears.
    fn messenger(&self, severities: XrDebugUtilsMessageSeverityFlagsEXT) -> XrDebugUtilsMessengerCreateInfoEXT {
        XrDebugUtilsMessengerCreateInfoEXT {
            message_severities: severities,
            message_types: XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT | XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT,
            user_callback: Some(listen),
            user_data: (&raw const *self).cast_mut().cast(),
            ..Default::default()
        }
    }

    /// What was said about a function since the last time.  The loader has
    /// messages of its own.
    fn about(&self, function: &str) -> Vec<Heard> {
        std::mem::take(&mut *self.0.lock().unwrap()).into_iter().filter(|heard| heard.function == function).collect()
    }
}

unsafe extern "system" fn listen(
    severity: XrDebugUtilsMessageSeverityFlagsEXT,
    kind: XrDebugUtilsMessageTypeFlagsEXT,
    data: *const XrDebugUtilsMessengerCallbackDataEXT,
    ear: *mut c_void,
) -> XrBool32 {
    let text = |text: *const c_char| {
        // SAFETY: texts are null or end with a zero.
        if text.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
        }
    };
    // SAFETY: whoever calls this passes complete data, and `messenger` put
    // the ear there.
    unsafe {
        let (data, ear) = (&*data, &*ear.cast::<Ear>());
        let objects = (0..data.object_count as usize).map(|i| text((*data.objects.add(i)).object_name)).collect();
        let labels = (0..data.session_label_count as usize).map(|i| text((*data.session_labels.add(i)).label_name)).collect();
        let (function, id, text) = (text(data.function_name), text(data.message_id), text(data.message));
        ear.0.lock().unwrap().push(Heard { severity, kind, function, id, text, objects, labels });
    }
    XR_FALSE
}

#[test]
fn a_developer_hears_what_went_wrong() {
    let (error, info) = (XR_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT, XR_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT);
    play(Setup { careless: true, ..Default::default() }, |world| {
        let wants = Wants { extensions: &["XR_EXT_debug_utils"], ..Default::default() };
        // Somebody listens already while the instance is created, which
        // can't work without a runtime.
        world.end_runtime();
        let first = Ear::default();
        let linked = Wants { listener: Some(&first.messenger(error)), ..wants };
        assert_eq!(create_instance(load(), &linked, Drawing::Direct3D11), Err(XrResult::ERROR_RUNTIME_UNAVAILABLE));
        let heard = first.about("xrCreateInstance");
        let reason = heard.iter().find(|heard| heard.id == "XR_ERROR_RUNTIME_UNAVAILABLE").unwrap_or_else(|| panic!("{heard:?}"));
        assert_eq!((reason.severity, reason.kind), (error, XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT));
        assert!(reason.text.contains("OpenVRX"), "{}", reason.text);
        world.start_runtime();

        let app = App::start(&wants, Drawing::Direct3D11);
        let ear = Ear::default();
        let mut messenger = XrDebugUtilsMessengerEXT::NULL;
        ok(call!(app.xr.xrCreateDebugUtilsMessengerEXT(app.instance, &ear.messenger(error | info), &mut messenger)));
        // A mistake, and what it is called.
        assert_eq!(call!(app.xr.xrEndSession(app.session)), XrResult::ERROR_SESSION_NOT_RUNNING);
        let heard = ear.about("xrEndSession");
        let [mistake] = heard.as_slice() else { panic!("{heard:?}") };
        assert_eq!((mistake.severity, mistake.kind), (error, XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT));
        assert_eq!((mistake.id.as_str(), mistake.labels.len()), ("XR_ERROR_SESSION_NOT_RUNNING", 0));

        // A message of the program, about an object that has a name, while
        // it does something that has one too.
        let text = |text: &str| CString::new(text).unwrap();
        let (space_name, frame, shadows) = (text("Floor"), text("Frame"), text("Shadows"));
        let space = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
        let object = |name: *const c_char| XrDebugUtilsObjectNameInfoEXT {
            object_type: XR_OBJECT_TYPE_SPACE,
            object_handle: space.0,
            object_name: name,
            ..Default::default()
        };
        ok(call!(app.xr.xrSetDebugUtilsObjectNameEXT(app.instance, &object(space_name.as_ptr()))));
        let label = |name: &CString| XrDebugUtilsLabelEXT { label_name: name.as_ptr(), ..Default::default() };
        ok(call!(app.xr.xrSessionBeginDebugUtilsLabelRegionEXT(app.session, &label(&frame))));
        ok(call!(app.xr.xrSessionInsertDebugUtilsLabelEXT(app.session, &label(&shadows))));
        let (id, function, message) = (text("7"), text("drawing"), text("It is dark."));
        let mut objects = [object(std::ptr::null())];
        let data = XrDebugUtilsMessengerCallbackDataEXT {
            message_id: id.as_ptr(),
            function_name: function.as_ptr(),
            message: message.as_ptr(),
            object_count: 1,
            objects: objects.as_mut_ptr(),
            ..Default::default()
        };
        let say = |severity| call!(app.xr.xrSubmitDebugUtilsMessageEXT(app.instance, severity, XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, &data));
        ok(say(info));
        ok(say(XR_DEBUG_UTILS_MESSAGE_SEVERITY_VERBOSE_BIT_EXT));
        let own = Heard {
            severity: info,
            kind: XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT,
            function: "drawing".into(),
            id: "7".into(),
            text: "It is dark.".into(),
            objects: vec!["Floor".into()],
            labels: vec!["Shadows".into(), "Frame".into()],
        };
        assert_eq!(ear.about("drawing"), [own]);
        ok(call!(app.xr.xrSessionEndDebugUtilsLabelRegionEXT(app.session)));
        ok(say(info));
        assert!(ear.about("drawing")[0].labels.is_empty());

        ok(call!(app.xr.xrDestroyDebugUtilsMessengerEXT(messenger)));
        ok(say(info));
        assert!(ear.about("drawing").is_empty(), "nobody listens any more");
        app.leave();
    });
}

/// A program that doesn't ask for an extension doesn't get it, and one that
/// asks for something nobody has gets nothing.
#[test]
fn extensions_have_to_be_asked_for() {
    play(Setup { careless: true, ..Default::default() }, |_| {
        let get = load();
        let instance = create_instance(get, &Wants::default(), Drawing::Direct3D11).expect("an instance");
        let xr = Functions::of(get, instance);
        assert!(xr.xrGetD3D11GraphicsRequirementsKHR.is_some() && xr.xrLocateSpace.is_some());
        let others = [
            ("xrGetVisibilityMaskKHR", xr.xrGetVisibilityMaskKHR.is_some()),
            ("xrCreateHandTrackerEXT", xr.xrCreateHandTrackerEXT.is_some()),
            ("xrGetDisplayRefreshRateFB", xr.xrGetDisplayRefreshRateFB.is_some()),
            ("xrEnumerateViveTrackerPathsHTCX", xr.xrEnumerateViveTrackerPathsHTCX.is_some()),
            ("xrConvertWin32PerformanceCounterToTimeKHR", xr.xrConvertWin32PerformanceCounterToTimeKHR.is_some()),
            ("xrGetOpenGLGraphicsRequirementsKHR", xr.xrGetOpenGLGraphicsRequirementsKHR.is_some()),
            ("xrGetVulkanGraphicsDeviceKHR", xr.xrGetVulkanGraphicsDeviceKHR.is_some()),
            ("xrLocateSpacesKHR", xr.xrLocateSpacesKHR.is_some()),
        ];
        assert_eq!(others.iter().filter(|(_, there)| *there).collect::<Vec<_>>(), [] as [&(&str, bool); 0]);
        ok(call!(xr.xrDestroyInstance(instance)));
        let wants = Wants { extensions: &["XR_FB_body_tracking"], ..Default::default() };
        assert_eq!(create_instance(get, &wants, Drawing::Direct3D11), Err(XrResult::ERROR_EXTENSION_NOT_PRESENT));
    });
}
