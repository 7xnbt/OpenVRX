//! Actions: who does them and when, what they say, where they point, and
//! what the user feels.

use glam::{Quat, Vec3};
use openvrx_ipc::shared::{Placement, LAYER_QUAD};
use openvrx_openxr::sys::*;

use crate::app::{layer, link, placement, pose, same_pose, App, Wants};
use crate::call;
use crate::host::{play, Setup};
use crate::painter::Drawing;
use crate::world::{Motion, Vibration, World, LEFT, RIGHT};
use crate::xr::{list, ok};

/// A program with one action set, whose session has begun.
fn begin(wants: &Wants) -> (App, XrActionSet) {
    let app = App::focused(wants, Drawing::Direct3D11);
    let set = app.action_set("play", 0);
    (app, set)
}

/// Attach the only set and read it once.
#[track_caller]
fn attach(app: &App, set: XrActionSet) {
    assert_eq!(app.attach(&[set]), XrResult::SUCCESS);
    assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
}

/// A frame's time, for asking where something is.
fn moment(app: &App) -> XrTime {
    let frame = app.begin_frame();
    app.end_frame(&frame, &[]);
    frame.predicted_display_time
}

/// An action for one input of one user, and the input's whole path.
fn own_action(app: &App, set: XrActionSet, user: &str, input: &str) -> (XrAction, String) {
    let kind = if input.ends_with("/click") || input.ends_with("/touch") { XR_ACTION_TYPE_BOOLEAN_INPUT } else { XR_ACTION_TYPE_FLOAT_INPUT };
    let name = format!("{}_{}", user.rsplit('/').next().unwrap_or_default(), input.replace('/', "_"));
    let action = app.try_action(set, &name, &name, kind, &[app.path(user)]).expect("an action");
    (action, format!("{user}/input/{input}"))
}

/// What such an action says, and whether there is something to say it.
fn read(app: &App, action: XrAction, user: XrPath, path: &str) -> (f32, bool) {
    if path.ends_with("/click") || path.ends_with("/touch") {
        let said = app.boolean(action, user);
        (f32::from(u8::from(said.value)), said.active)
    } else {
        let said = app.number(action, user);
        (said.value, said.active)
    }
}

/// The runtime has no gamepads and knows no buttons on headsets, but many
/// programs are prepared for both.
#[test]
fn gamepads_and_buttons_on_headsets_are_never_there() {
    play(Setup::default(), |_| {
        let (app, set) = begin(&Wants::default());
        const GAMEPAD: &str = "menu/click view/click a/click b/click x/click y/click dpad_down/click dpad_right/click dpad_up/click \
                               dpad_left/click shoulder_left/click shoulder_right/click thumbstick_left/x thumbstick_left/y \
                               thumbstick_left/click thumbstick_right/x thumbstick_right/y thumbstick_right/click trigger_left/value \
                               trigger_right/value";
        const HEADSET: &str = "system/click volume_up/click volume_down/click mute_mic/click";
        let all = [("microsoft/xbox_controller", "/user/gamepad", GAMEPAD), ("htc/vive_pro", "/user/head", HEADSET)];
        let all = all.map(|(profile, user, inputs)| {
            let who = app.path(user);
            let inputs: Vec<_> = inputs.split_whitespace().map(|input| own_action(&app, set, user, input)).collect();
            let bindings: Vec<_> = inputs.iter().map(|(action, path)| (*action, path.as_str())).collect();
            assert_eq!(app.suggest(profile, &bindings), XrResult::SUCCESS, "{profile}");
            (who, inputs)
        });
        attach(&app, set);
        for (who, inputs) in all {
            assert_eq!(app.profile(who), None);
            for (action, path) in inputs {
                assert_eq!(read(&app, action, who, &path), (0.0, false), "{path}");
            }
        }
        app.leave();
    });
}

#[test]
fn profiles_follow_the_controllers_in_the_hands() {
    play(Setup::default(), |world| {
        let (mut app, set) = begin(&Wants::default());
        let [left, right] = app.hands();
        let (grab, aim) = (app.action(set, "grab", XR_ACTION_TYPE_BOOLEAN_INPUT), app.action(set, "aim", XR_ACTION_TYPE_POSE_INPUT));
        let bindings = [(grab, "input/trigger/click"), (aim, "input/aim/pose")];
        assert_eq!(app.suggest("valve/index_controller", &bindings), XrResult::SUCCESS);
        assert_eq!(app.suggest("htc/vive_controller", &bindings), XrResult::SUCCESS);
        assert_eq!(app.attach(&[set]), XrResult::SUCCESS);
        assert_eq!((app.profile(left), app.profile(right)), (None, None), "nothing is chosen before the first sync");
        app.poll();
        app.events.clear();

        let (index, vive) = (Some("valve/index_controller".to_owned()), Some("htc/vive_controller".to_owned()));
        let sync = |app: &mut App| {
            assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
            app.poll();
            let news = app.heard::<XrEventDataInteractionProfileChanged>().len();
            app.events.clear();
            (app.profile(left), app.profile(right), news)
        };
        assert_eq!(sync(&mut app), (index.clone(), index.clone(), 1));
        assert_eq!(sync(&mut app), (index.clone(), index.clone(), 0), "nothing new");
        assert!(app.has_pose(aim, left) && app.has_pose(aim, right));

        // One is switched off.
        world.set_connected(LEFT, false);
        assert_eq!(sync(&mut app), (None, index.clone(), 1));
        assert!(!app.has_pose(aim, left) && app.has_pose(aim, right) && app.has_pose(aim, XR_NULL_PATH));
        assert!(!app.boolean(grab, left).active && app.boolean(grab, right).active);
        world.set_connected(LEFT, true);
        assert_eq!(sync(&mut app), (index.clone(), index, 1));

        // The user takes up two others.
        world.take("vive_controller", false);
        assert_eq!(sync(&mut app), (vive.clone(), vive, 1));
        app.leave();
    });
}

#[test]
fn an_input_belongs_to_the_most_important_action_set() {
    let wants = Wants { extensions: &["XR_EXT_active_action_set_priority"], ..Default::default() };
    play(Setup::default(), |world| {
        let (app, walk) = begin(&wants);
        let menu = app.action_set("menu", 5);
        let [left, right] = app.hands();
        let shoot = app.action(walk, "shoot", XR_ACTION_TYPE_FLOAT_INPUT);
        let jump = app.action(walk, "jump", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let choose = app.action(menu, "choose", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let bindings = [(shoot, "input/trigger/value"), (jump, "input/a/click"), (choose, "input/trigger/click")];
        assert_eq!(app.suggest("valve/index_controller", &bindings), XrResult::SUCCESS);
        assert_eq!(app.attach(&[walk, menu]), XrResult::SUCCESS);
        for device in [LEFT, RIGHT] {
            world.set_input(device, "/input/trigger/value", 1.0);
            world.set_input(device, "/input/trigger/click", 1.0);
            world.set_input(device, "/input/a/click", 1.0);
        }
        // Which of shooting and choosing is possible with each hand.
        let possible = |app: &App| [left, right].map(|hand| (app.number(shoot, hand).active, app.boolean(choose, hand).active));
        assert_eq!(app.sync(&[walk, menu]), XrResult::SUCCESS);
        assert_eq!(possible(&app), [(false, true); 2]);
        assert!(app.boolean(choose, left).value && app.boolean(jump, left).value, "the A button is wanted by one set only");
        assert_eq!(app.sync(&[walk]), XrResult::SUCCESS);
        assert_eq!(possible(&app), [(true, false); 2]);
        assert_eq!(app.number(shoot, right).value, 1.0);
        // The menu is only open for the left hand.
        assert_eq!(app.sync_for(&[(walk, XR_NULL_PATH), (menu, left)]), XrResult::SUCCESS);
        assert_eq!(possible(&app), [(false, true), (true, false)]);
        // Nothing at all.
        assert_eq!(app.sync(&[]), XrResult::SUCCESS);
        assert_eq!(possible(&app), [(false, false); 2]);

        // The program changes its mind about the priorities.
        let priorities = XrActiveActionSetPriorityEXT { action_set: walk, priority_override: 9 };
        let priorities = XrActiveActionSetPrioritiesEXT { action_set_priority_count: 1, action_set_priorities: &priorities, ..Default::default() };
        let sets = [walk, menu].map(|action_set| XrActiveActionSet { action_set, subaction_path: XR_NULL_PATH });
        let info =
            XrActionsSyncInfo { next: link(&priorities), count_active_action_sets: 2, active_action_sets: sets.as_ptr(), ..Default::default() };
        ok(call!(app.xr.xrSyncActions(app.session, &info)));
        assert_eq!(possible(&app), [(true, false); 2]);
        app.leave();
    });
}

#[test]
fn a_press_has_to_be_clear_and_the_hand_that_does_more_counts() {
    play(Setup::default(), |world| {
        let (app, set) = begin(&Wants::default());
        let [left, right] = app.hands();
        let press = app.action(set, "press", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let pull = app.action(set, "pull", XR_ACTION_TYPE_FLOAT_INPUT);
        let walk = app.action(set, "walk", XR_ACTION_TYPE_VECTOR2F_INPUT);
        let bindings = [(press, "input/trigger/value"), (pull, "input/trigger/value"), (walk, "input/thumbstick")];
        assert_eq!(app.suggest("valve/index_controller", &bindings), XrResult::SUCCESS);
        attach(&app, set);
        // A finger that trembles where a press begins presses once.
        let mut since = app.boolean(press, left).since;
        for (value, pressed, changed) in
            [(0.55, false, false), (0.65, true, true), (0.55, true, false), (0.62, true, false), (0.45, false, true), (0.55, false, false)]
        {
            world.set_input(LEFT, "/input/trigger/value", value);
            assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
            let said = app.boolean(press, left);
            assert_eq!((said.value, said.changed, said.active), (pressed, changed, true), "at {value}");
            assert_eq!(said.since > since, changed, "at {value}: {} and {since}", said.since);
            since = said.since;
            assert_eq!(app.number(pull, left).value, value);
        }
        // Both hands.
        world.set_input(RIGHT, "/input/trigger/value", 1.0);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert_eq!((app.boolean(press, left).value, app.boolean(press, right).value), (false, true));
        assert!(app.boolean(press, XR_NULL_PATH).value);
        assert_eq!(app.number(pull, XR_NULL_PATH).value, 1.0);
        for (device, x, y) in [(LEFT, -0.5, 0.25), (RIGHT, 0.75, -0.5)] {
            world.set_input(device, "/input/thumbstick/x", x);
            world.set_input(device, "/input/thumbstick/y", y);
        }
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert_eq!((app.vector(walk, left).value, app.vector(walk, right).value), ([-0.5, 0.25], [0.75, -0.5]));
        assert_eq!(app.vector(walk, XR_NULL_PATH).value, [0.75, -0.5]);
        // Asking doesn't change anything; only the next sync does.
        world.set_input(RIGHT, "/input/thumbstick/x", 0.0);
        assert_eq!(app.vector(walk, right).value, [0.75, -0.5]);
        app.leave();
    });
}

#[test]
fn without_the_focus_nothing_is_active() {
    play(Setup::default(), |world| {
        let (mut app, set) = begin(&Wants::default());
        let [left, _] = app.hands();
        let grab = app.action(set, "grab", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let shake = app.action(set, "shake", XR_ACTION_TYPE_VIBRATION_OUTPUT);
        let aim = app.action(set, "aim", XR_ACTION_TYPE_POSE_INPUT);
        let bindings = [(grab, "input/trigger/click"), (shake, "output/haptic"), (aim, "input/aim/pose")];
        assert_eq!(app.suggest("valve/index_controller", &bindings), XrResult::SUCCESS);
        attach(&app, set);
        world.set_input(LEFT, "/input/trigger/click", 1.0);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert!(app.boolean(grab, left).value && app.has_pose(aim, left));

        world.show_dashboard(true);
        app.until(XrSessionState::VISIBLE);
        assert_eq!(app.sync(&[set]), XrResult::SESSION_NOT_FOCUSED);
        let said = app.boolean(grab, left);
        assert_eq!((said.value, said.active, app.has_pose(aim, left)), (false, false, false), "the dashboard has the controllers now");
        assert_eq!(app.vibrate(shake, left, (XR_MIN_HAPTIC_DURATION, 0.0, 1.0)), XrResult::SESSION_NOT_FOCUSED);
        assert!(world.vibrations().is_empty());

        world.show_dashboard(false);
        app.until(XrSessionState::FOCUSED);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert!(app.boolean(grab, left).value);
        app.leave();
    });
}

/// The user points at a screen in the room with the right hand: its trigger
/// is for that, and everything else for the program.
#[test]
fn a_trigger_the_dashboard_took_is_released_and_the_rest_goes_on() {
    play(Setup::default(), |world| {
        let (mut app, set) = begin(&Wants::default());
        let [left, right] = app.hands();
        let grab = app.action(set, "grab", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let shoot = app.action(set, "shoot", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let pull = app.action(set, "pull", XR_ACTION_TYPE_FLOAT_INPUT);
        let hold = app.action(set, "hold", XR_ACTION_TYPE_FLOAT_INPUT);
        let aim = app.action(set, "aim", XR_ACTION_TYPE_POSE_INPUT);
        let shake = app.action(set, "shake", XR_ACTION_TYPE_VIBRATION_OUTPUT);
        // One press is the button's, the other is made from how far it is pulled.
        let trigger = [(grab, "input/trigger/click"), (shoot, "input/trigger/value"), (pull, "input/trigger/value")];
        let others = [(hold, "input/squeeze/value"), (aim, "input/aim/pose"), (shake, "output/haptic")];
        assert_eq!(app.suggest("valve/index_controller", &[&trigger[..], &others].concat()), XrResult::SUCCESS);
        attach(&app, set);
        let taken = ["/input/trigger/click", "/input/trigger/touch", "/input/trigger/value"];
        let squeeze = |device: u32, value: f32| {
            for path in taken.iter().chain(&["/input/grip/value"]) {
                world.set_input(device, path, value);
            }
        };
        let pulled = |app: &App, hand: XrPath| (app.boolean(grab, hand).value, app.boolean(shoot, hand).value, app.number(pull, hand).value);
        let changed = |app: &App, hand: XrPath| (app.boolean(grab, hand).changed, app.boolean(shoot, hand).changed, app.number(pull, hand).changed);
        const FREE: (bool, bool, f32) = (false, false, 0.0);
        const HELD: (bool, bool, f32) = (true, true, 1.0);
        let sync = |app: &App| assert_eq!(app.sync(&[set]), XrResult::SUCCESS);

        world.take_inputs(RIGHT, &taken);
        squeeze(LEFT, 1.0);
        squeeze(RIGHT, 1.0);
        sync(&app);
        assert_eq!((pulled(&app, left), pulled(&app, right)), (HELD, FREE));
        assert_eq!(changed(&app, right), (false, false, false), "as if nobody had touched it");
        assert_eq!((app.number(hold, left).value, app.number(hold, right).value), (1.0, 1.0));
        assert!(app.boolean(grab, right).active && app.number(pull, right).active, "it is only at rest");
        assert!(app.has_pose(aim, right));
        let stage = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
        let hand = app.action_space(aim, right, XrPosef::IDENTITY);
        assert_ne!(app.locate(hand, stage, moment(&app)).0.location_flags & XR_SPACE_LOCATION_POSITION_TRACKED_BIT, 0);
        assert_eq!(app.vibrate(shake, right, (XR_MIN_HAPTIC_DURATION, 0.0, 1.0)), XrResult::SUCCESS);
        assert_eq!(world.vibrations().last().map(|felt| felt.device), Some(RIGHT));
        app.poll();
        assert_eq!(app.states().last(), Some(&XrSessionState::FOCUSED), "the program has the controllers as before");

        // Given back while it is held, it is pressed; taken then, it lets go.
        world.take_inputs(RIGHT, &[]);
        sync(&app);
        assert_eq!((pulled(&app, right), changed(&app, right)), (HELD, (true, true, true)));
        let since = app.boolean(grab, right).since;
        world.take_inputs(RIGHT, &taken);
        sync(&app);
        assert_eq!((pulled(&app, right), changed(&app, right)), (FREE, (true, true, true)));
        assert!(app.boolean(grab, right).since > since, "it was let go of now");
        assert_eq!((pulled(&app, left), changed(&app, left)), (HELD, (false, false, false)));

        // The other hand is taken instead.
        world.take_inputs(LEFT, &["/input/trigger/value"]);
        sync(&app);
        assert_eq!((pulled(&app, left), pulled(&app, right)), ((true, false, 0.0), HELD));
        // The dashboard ends without a word.
        world.end_dashboard();
        sync(&app);
        assert_eq!((pulled(&app, left), pulled(&app, right)), (HELD, HELD));
        app.leave();
    });
}

#[test]
fn vibrations_reach_the_right_hand_and_the_left() {
    play(Setup::default(), |world| {
        let (app, set) = begin(&Wants::default());
        let [left, right] = app.hands();
        let shake = app.action(set, "shake", XR_ACTION_TYPE_VIBRATION_OUTPUT);
        assert_eq!(app.suggest("valve/index_controller", &[(shake, "output/haptic")]), XrResult::SUCCESS);
        attach(&app, set);
        let felt = |device, seconds, hz, strength| Vibration { device, path: Some("/output/haptic".into()), seconds, hz, strength };
        assert_eq!(app.vibrate(shake, left, (250_000_000, 160.0, 0.5)), XrResult::SUCCESS);
        assert_eq!(world.vibrations(), [felt(LEFT, 0.25, 160.0, 0.5)]);
        // The shortest there is, for both hands.
        assert_eq!(app.vibrate(shake, XR_NULL_PATH, (XR_MIN_HAPTIC_DURATION, XR_FREQUENCY_UNSPECIFIED, 1.0)), XrResult::SUCCESS);
        assert_eq!(world.vibrations()[1..], [felt(LEFT, 0.0, 0.0, 1.0), felt(RIGHT, 0.0, 0.0, 1.0)]);
        assert_eq!(app.hold_still(shake, right), XrResult::SUCCESS);
        assert_eq!(world.vibrations()[3..], [felt(RIGHT, 0.0, 0.0, 0.0)]);
        // Another controller has its own motor.
        let [other, _] = world.take("oculus_touch", false);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert_eq!(app.vibrate(shake, left, (1_000_000_000, 0.0, 0.25)), XrResult::SUCCESS);
        assert_eq!(world.vibrations().last(), Some(&felt(other, 1.0, 0.0, 0.25)));
        app.leave();
    });
}

#[test]
fn inputs_are_called_what_is_printed_on_the_real_controller() {
    play(Setup::default(), |_| {
        let (app, set) = begin(&Wants::default());
        let jump = app.action(set, "jump", XR_ACTION_TYPE_BOOLEAN_INPUT);
        let unused = app.action(set, "unused", XR_ACTION_TYPE_BOOLEAN_INPUT);
        // This program doesn't know the controllers the user has.
        let bindings = [(jump, "/user/hand/left/input/x/click"), (jump, "/user/hand/right/input/trigger/value")];
        assert_eq!(app.suggest("oculus/touch_controller", &bindings), XrResult::SUCCESS);
        attach(&app, set);
        assert!(app.sources(unused).is_empty());
        let sources = app.sources(jump);
        let paths: Vec<_> = sources.iter().map(|source| app.path_text(*source)).collect();
        assert_eq!(paths, ["/user/hand/left/input/x/click", "/user/hand/right/input/trigger/value"]);
        let (user, kind, input) = (
            XR_INPUT_SOURCE_LOCALIZED_NAME_USER_PATH_BIT,
            XR_INPUT_SOURCE_LOCALIZED_NAME_INTERACTION_PROFILE_BIT,
            XR_INPUT_SOURCE_LOCALIZED_NAME_COMPONENT_BIT,
        );
        assert_eq!(app.source_name(sources[0], user | kind | input), "Left hand Index controller A button");
        assert_eq!(app.source_name(sources[0], input), "A button");
        assert_eq!(app.source_name(sources[1], user | input), "Right hand Trigger");
        assert_eq!(app.source_name(sources[1], kind), "Index controller");
        app.leave();
    });
}

/// Poses on the controllers, how they move, and a sign that hangs on one.
#[test]
fn controllers_point_where_they_are_held() {
    let wants = Wants { extensions: &["XR_EXT_palm_pose"], ..Default::default() };
    play(Setup::default(), |world| {
        let (app, set) = begin(&wants);
        let [left, right] = app.hands();
        let stage = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
        let names = ["grip", "aim", "palm", "nothing"];
        let [grip, aim, palm, nothing] = names.map(|name| app.action(set, name, XR_ACTION_TYPE_POSE_INPUT));
        let bindings = [(grip, "input/grip/pose"), (aim, "input/aim/pose"), (palm, "input/palm_ext/pose")];
        assert_eq!(app.suggest("valve/index_controller", &bindings), XrResult::SUCCESS);
        let space = |action, hand| app.action_space(action, hand, XrPosef::IDENTITY);
        let [grips, aims] = [grip, aim].map(|action| [space(action, left), space(action, right)]);
        let time = moment(&app);
        let valid = |space| app.locate(space, stage, time).0.location_flags;
        assert_eq!(valid(grips[0]), 0, "before the actions are attached");
        attach(&app, set);

        // Both hold their controllers the same way.
        let held = Motion::at([0.3, 1.2, -0.4]).turned(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.3));
        let still = |position: [f32; 3]| Motion { position: position.into(), ..held };
        world.set_motion(LEFT, still([-0.3, 1.2, -0.4]));
        world.set_motion(RIGHT, held);
        let device = |motion: &Motion| Placement::new(motion.position, motion.rotation);
        let on_device = |space, motion: &Motion| {
            let (location, _) = app.locate(space, stage, moment(&app));
            assert_eq!(location.location_flags & XR_SPACE_LOCATION_POSITION_TRACKED_BIT, XR_SPACE_LOCATION_POSITION_TRACKED_BIT);
            device(motion).inverse().then(&placement(&location.pose))
        };
        let on_left = [grips[0], aims[0]].map(|space| on_device(space, &still([-0.3, 1.2, -0.4])));
        let on_right = [grips[1], aims[1]].map(|space| on_device(space, &held));
        for (l, r) in on_left.iter().zip(&on_right) {
            let [x, y, z] = l.position;
            assert!(Vec3::from(r.position).distance(Vec3::new(-x, y, z)) < 1e-4, "{r:?} isn't the mirror image of {l:?}");
        }
        let angle = on_left[1].rotation().angle_between(on_left[0].rotation()).to_degrees();
        assert!((45.0..65.0).contains(&angle), "the aim is {angle} degrees from the grip");
        // The palm faces to the side the hand is on.
        let palm = on_device(space(palm, right), &held);
        let beside = on_right[0].inverse().then(&palm).position[0];
        assert!((0.01..0.03).contains(&beside), "the right palm is {beside} m beside the middle of the handle");

        // The driver knows better where the tip is.
        world.set_offset(RIGHT, "/pose/tip", [0.01, 0.02, -0.03], Quat::from_rotation_x(-0.7));
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        let tip = Placement::new(Vec3::new(0.01, 0.02, -0.03), Quat::from_rotation_x(-0.7));
        same_pose(&on_device(aims[1], &held), &tip, "the tip");

        // It moves and turns: what is further out moves faster.
        let moving = Motion { velocity: Vec3::new(0.0, 0.0, -1.0), spin: Vec3::new(0.0, 3.0, 0.0), ..held };
        world.set_motion(RIGHT, moving);
        let (location, velocity) = app.locate(aims[1], stage, moment(&app));
        let (middle, _) = app.locate(app.action_space(aim, right, pose([0.0, 0.0, 0.0], Quat::IDENTITY)), stage, moment(&app));
        assert_ne!(location.pose.position.z, middle.pose.position.z, "a moment later it is somewhere else");
        let spin = velocity.angular_velocity;
        assert!((spin.x.abs() + spin.z.abs() + (spin.y - 3.0).abs()) < 1e-3, "{spin:?}");
        let out = Vec3::from(tip.position).length();
        let speed = Vec3::new(velocity.linear_velocity.x, velocity.linear_velocity.y, velocity.linear_velocity.z);
        let extra = speed.distance(moving.velocity);
        assert!(extra > 0.01 && extra <= 3.0 * out + 1e-4, "{extra} m/s at {out} m from the axis");

        // Nothing does this action, and nobody tracks the other controller.
        assert_eq!(app.locate(space(nothing, left), stage, moment(&app)).0.location_flags, 0);
        world.set_motion(LEFT, Motion { lost: true, ..held });
        let flags = app.locate(grips[0], stage, moment(&app)).0.location_flags;
        assert_eq!(flags, XR_SPACE_LOCATION_ORIENTATION_VALID_BIT | XR_SPACE_LOCATION_POSITION_VALID_BIT);

        hang_a_sign(world, &app, &held, &on_right[0], [space(grip, right), space(nothing, left)]);
        app.leave();
    });
}

/// A picture that is fixed to the controller, and one that is fixed to
/// something that isn't there.
fn hang_a_sign(world: &World, app: &App, held: &Motion, grip: &Placement, [there, nowhere]: [XrSpace; 2]) {
    world.set_motion(RIGHT, *held);
    let canvas = app.canvas([16, 16, 1]);
    app.paint(&canvas, &[(0, [0, 0, 16, 16], [1.0; 4])]);
    let frame = app.begin_frame();
    let offset = pose([0.0, 0.1, -0.05], Quat::from_rotation_x(-0.5));
    let sign = XrCompositionLayerQuad {
        space: there,
        sub_image: canvas.sub_image(0),
        pose: offset,
        size: XrExtent2Df { width: 0.2, height: 0.1 },
        ..Default::default()
    };
    let lost = XrCompositionLayerQuad { space: nowhere, ..sign };
    app.end_frame(&frame, &[layer(&lost), layer(&sign)]);
    let arrived = world.frame(frame.predicted_display_time);
    let [shown] = arrived.layers() else { panic!("{} layers arrived", arrived.layer_count) };
    let controller = Placement::new(held.position, held.rotation);
    same_pose(&shown.placement, &controller.then(grip).then(&placement(&offset)), "the sign");
    assert_eq!((shown.kind, shown.flags, shown.size), (LAYER_QUAD, 0, [0.2, 0.1]));
}

#[test]
fn trackers_are_found_by_what_they_are_worn_on() {
    let wants = Wants { extensions: &["XR_HTCX_vive_tracker_interaction"], ..Default::default() };
    play(Setup::default(), |world| {
        let belt = world.add_device("vive_tracker_waist", "LHR-1A2B3C4D", "", false);
        let (mut app, set) = begin(&wants);
        let trackers = |app: &App| {
            let found = list(XrViveTrackerPathsHTCX::default(), |capacity, count, room| {
                call!(app.xr.xrEnumerateViveTrackerPathsHTCX(app.instance, capacity, count, room))
            });
            let text = |path| if path == XR_NULL_PATH { String::new() } else { app.path_text(path) };
            found.iter().map(|paths| [text(paths.persistent_path), text(paths.role_path)]).collect::<Vec<_>>()
        };
        const WAIST: &str = "/user/vive_tracker_htcx/role/waist";
        let own = |serial: &str| format!("/devices/htc/vive_tracker{serial}");
        assert_eq!(trackers(&app), [[own("lhr-1a2b3c4d"), WAIST.into()]]);

        let waist = app.path(WAIST);
        let hip = app.try_action(set, "hip", "Hip", XR_ACTION_TYPE_POSE_INPUT, &[waist]).expect("an action");
        let button = app.try_action(set, "button", "Button", XR_ACTION_TYPE_BOOLEAN_INPUT, &[waist]).expect("an action");
        let (grip, menu) = (format!("{WAIST}/input/grip/pose"), format!("{WAIST}/input/menu/click"));
        // What can be plugged into its contacts, and what does it.  It has
        // no touchpad, only a contact that stands for the click of one.
        let contacts = [
            ("trigger/click", "trigger/click"),
            ("trigger/value", "trigger/value"),
            ("squeeze/click", "grip/click"),
            ("trackpad/click", "trackpad/click"),
            ("trackpad/x", ""),
            ("trackpad/y", ""),
            ("trackpad/touch", ""),
            ("system/click", ""),
        ];
        let contacts = contacts.map(|(input, component)| (own_action(&app, set, WAIST, input), component));
        let mut bindings = vec![(hip, grip.as_str()), (button, menu.as_str())];
        bindings.extend(contacts.iter().map(|((action, path), _)| (*action, path.as_str())));
        assert_eq!(app.suggest("htc/vive_tracker_htcx", &bindings), XrResult::SUCCESS);
        attach(&app, set);
        assert_eq!(app.profile(waist).as_deref(), Some("htc/vive_tracker_htcx"));
        let place = Motion::at([0.1, 1.0, -0.1]).turned(Quat::from_rotation_y(1.0));
        world.set_motion(belt, place);
        world.set_input(belt, "/input/application_menu/click", 1.0);
        assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
        assert!(app.boolean(button, waist).value);
        for ((action, path), component) in &contacts {
            assert_eq!(read(&app, *action, waist, path), (0.0, !component.is_empty()), "{path} at rest");
            if !component.is_empty() {
                world.set_input(belt, &format!("/input/{component}"), 1.0);
                assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
                assert_eq!(read(&app, *action, waist, path), (1.0, true), "{path}");
                world.set_input(belt, &format!("/input/{component}"), 0.0);
                assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
            }
        }
        let space = app.action_space(hip, waist, XrPosef::IDENTITY);
        let (location, _) = app.locate(space, app.space(XR_REFERENCE_SPACE_TYPE_STAGE), moment(&app));
        same_pose(&placement(&location.pose), &Placement::new(place.position, place.rotation), "the tracker");
        assert_eq!(app.source_name(app.sources(button)[0], XR_INPUT_SOURCE_LOCALIZED_NAME_USER_PATH_BIT), "Waist");

        // Another one is switched on, one that nobody has a use for yet.
        app.poll();
        app.events.clear();
        world.add_device("vive_tracker", "LHR-5", "", false);
        app.go_on("the program hears of it", |app| !app.heard::<XrEventDataViveTrackerConnectedHTCX>().is_empty());
        assert_eq!(trackers(&app)[1], [own("lhr-5"), String::new()]);
        app.leave();
    });
}

/// Hands that fit both sides are told apart by where they are.
#[test]
fn controllers_without_a_side_are_shared_out() {
    play(Setup::default(), |world| {
        for device in [LEFT, RIGHT] {
            world.set_connected(device, false);
        }
        let one = world.add_device("vive_controller", "W-1", "", false);
        let other = world.add_device("vive_controller", "W-2", "", false);
        // The one that was switched on first is on the right.
        world.set_motion(one, Motion::at([0.3, 1.0, -0.3]));
        world.set_motion(other, Motion::at([-0.3, 1.0, -0.3]));
        let (app, set) = begin(&Wants::default());
        let grab = app.action(set, "grab", XR_ACTION_TYPE_BOOLEAN_INPUT);
        assert_eq!(app.suggest("htc/vive_controller", &[(grab, "input/trigger/click")]), XrResult::SUCCESS);
        attach(&app, set);
        let grabs = |device| {
            world.set_input(device, "/input/trigger/click", 1.0);
            assert_eq!(app.sync(&[set]), XrResult::SUCCESS);
            world.set_input(device, "/input/trigger/click", 0.0);
            app.hands().map(|hand| app.boolean(grab, hand).value)
        };
        assert_eq!((grabs(one), grabs(other)), ([false, true], [true, false]));
        // They cross, and stay in the hands they are in.
        world.set_motion(one, Motion::at([-0.3, 1.0, -0.3]));
        world.set_motion(other, Motion::at([0.3, 1.0, -0.3]));
        assert_eq!((grabs(one), grabs(other)), ([false, true], [true, false]));
        app.leave();
    });
}
