use super::*;

/// A user with a headset and two controllers, 1.7 m tall.
fn seen() -> Seen {
    let head = Some((Vec3::new(0.5, 1.7, 0.25), 0.3));
    Seen { headset: true, head, controllers_on: 2, controllers: 2, tracking: HeadsetTracking::BaseStations }
}

fn pc() -> Here {
    Here { place: SetupPlace::Pc, boundary: Warning::Appears { by_headset: true }, dashboard: false, headset_lies: false }
}

fn headset() -> Here {
    Here { place: SetupPlace::Headset, dashboard: true, ..pc() }
}

fn at(stage: Stage, kind: SpaceKind) -> Wizard {
    let mut wizard = Wizard::new(&RoomSetup::default());
    wizard.choose(kind);
    wizard.set_floor(-0.02, CalibrationQuality::Good);
    for _ in 1..stage.number().unwrap() {
        wizard.follow(&seen());
        assert!(wizard.next(&seen()), "{:?}", wizard.obstacle(&seen()));
    }
    assert_eq!(wizard.stage(), stage);
    wizard.follow(&seen());
    wizard
}

/// Pull the trigger at a place and let it go.
fn click(wizard: &mut Wizard, x: f32, z: f32) -> Step {
    wizard.trigger(Some(Vec2::new(x, z)), false);
    let step = wizard.trigger(Some(Vec2::new(x, z)), true);
    wizard.trigger(Some(Vec2::new(x, z)), false);
    step
}

/// Hold the trigger along these places.
fn draw(wizard: &mut Wizard, places: &[(f32, f32)]) -> Step {
    wizard.trigger(None, false);
    let mut last = Step::Nothing;
    for pair in places.windows(2) {
        let (from, to) = (Vec2::from(pair[0]), Vec2::from(pair[1]));
        for i in 0..=20 {
            match wizard.trigger(Some(from.lerp(to, i as f32 / 20.0)), true) {
                Step::Nothing => {}
                step => last = step,
            }
            if last == Step::Closed {
                return last;
            }
        }
    }
    wizard.trigger(None, false);
    last
}

#[test]
fn the_steps_follow_each_other_and_say_what_is_missing() {
    let mut wizard = Wizard::new(&RoomSetup::default());
    assert_eq!((wizard.stage().number(), Stage::COUNT), (Some(1), 5));
    assert!(!wizard.next(&Seen::default()) && wizard.obstacle(&Seen::default()).unwrap().contains("Connect"));
    let blind = Seen { head: None, ..seen() };
    assert!(!wizard.next(&blind) && wizard.obstacle(&blind).unwrap().contains("tracked"));
    // Controllers would be nice, but there is a way without them.
    let bare = Seen { controllers_on: 0, controllers: 0, ..seen() };
    assert!(wizard.next(&bare));
    assert_eq!((wizard.stage(), wizard.stage().number()), (Stage::Space, Some(2)));
    assert!(!wizard.next(&seen()), "nothing was picked");
    wizard.choose(SpaceKind::RoomScale);
    assert!(wizard.next(&seen()));
    assert!(!wizard.next(&seen()) && wizard.stage() == Stage::Floor, "no floor yet");
    wizard.set_floor(0.01, CalibrationQuality::Good);
    assert!(wizard.next(&seen()));
    assert!(!wizard.next(&seen()) && wizard.stage() == Stage::Area, "no edge yet");
    assert!(wizard.finish(&RoomSetup::default()).is_none(), "not from here");
    // Back again, and everything is still there.
    assert!(wizard.back() && wizard.back() && wizard.back() && !wizard.back());
    assert_eq!((wizard.stage(), wizard.kind(), wizard.floor()), (Stage::Welcome, Some(SpaceKind::RoomScale), Some(0.01)));
}

#[test]
fn a_stationary_boundary_is_made_around_the_user() {
    let mut wizard = at(Stage::Area, SpaceKind::Stationary);
    wizard.set_radius(1.2);
    // It goes along until the page is left.
    wizard.follow(&Seen { head: Some((Vec3::new(1.0, 1.6, -1.0), -0.4)), ..seen() });
    assert!(wizard.next(&seen()));
    wizard.follow(&seen());
    let room = wizard.finish(&RoomSetup::default()).unwrap();
    assert_eq!(wizard.stage(), Stage::Done);
    assert!((room.stationary_radius().unwrap() - 1.2).abs() < 1e-3);
    assert_eq!((room.play_area_center.x, room.play_area_center.z, room.floor_height), (1.0, -1.0, Some(-0.02)));
    assert!((room.play_area_yaw + 0.4).abs() < 1e-5);
    assert_eq!((room.kind_name(), room.shape_text().as_str()), ("Stationary", "2.40 m (7.9 ft) across"));
    assert!(wizard.finish(&RoomSetup::default()).is_none(), "only once");
}

#[test]
fn a_boundary_is_drawn() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    assert!(wizard.wants_controller() && wizard.obstacle(&seen()).is_some());
    assert_eq!(draw(&mut wizard, &[(-1.5, -1.2), (1.5, -1.2), (1.5, 1.2), (-1.5, 1.2), (-1.5, -1.2)]), Step::Closed);
    assert!(!wizard.wants_controller() && wizard.has_edge());
    let outline = wizard.outline(None);
    assert_eq!(outline.first(), outline.last(), "closed");
    assert!(wizard.next(&seen()) && wizard.remark().is_none());
    let room = wizard.finish(&RoomSetup::default()).unwrap();
    assert!((room.play_area_size - Vec2::new(3.0, 2.4)).length() < 0.15, "{room:?}");
    assert!(room.chaperone.len() >= 4 && room.kind_name() == "Room scale" && room.stationary_radius().is_none());
}

#[test]
fn next_closes_a_line_that_is_nearly_around() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    draw(&mut wizard, &[(-1.5, -1.2), (1.5, -1.2), (1.5, 1.2), (-1.5, 1.2)]);
    assert!(!wizard.has_edge() && wizard.can_undo());
    assert!(wizard.next(&seen()), "{:?}", wizard.obstacle(&seen()));
    // Back to it: undoing opens it again.
    assert!(wizard.back() && wizard.has_edge());
    wizard.undo();
    assert!(!wizard.has_edge() && wizard.wants_controller());
    wizard.clear();
    assert!(!wizard.can_undo() && wizard.outline(None).is_empty());
}

#[test]
fn a_line_around_too_little_is_refused_and_stationary_is_the_way_out() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    draw(&mut wizard, &[(-0.36, -0.36), (0.36, -0.36), (0.36, 0.36), (-0.36, 0.36)]);
    wizard.next(&seen());
    assert_eq!(wizard.stage(), Stage::Area);
    assert!(wizard.is_too_small() && wizard.is_wrong() && wizard.says(&seen(), &headset()).wrong, "{:?}", wizard.says(&seen(), &headset()));
    wizard.choose(SpaceKind::Stationary);
    wizard.follow(&seen());
    assert!(!wizard.is_too_small() && wizard.next(&seen()));
}

#[test]
fn three_corners_make_a_rectangle_with_its_front_at_the_first_two() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    wizard.use_method(Method::Corners);
    assert_eq!(click(&mut wizard, -1.5, -1.0), Step::Grew);
    assert_eq!(click(&mut wizard, -1.2, -1.0), Step::Crossed, "too close");
    assert!(wizard.is_wrong() && wizard.says(&seen(), &pc()).wrong && wizard.marks().len() == 1);
    assert_eq!(click(&mut wizard, 1.5, -1.0), Step::Grew);
    assert!(!wizard.is_wrong());
    assert_eq!(wizard.outline(Some(Vec2::new(0.0, 1.0))).len(), 5, "the rest is shown where the controller points");
    assert_eq!(click(&mut wizard, 1.4, 1.0), Step::Closed);
    assert_eq!(click(&mut wizard, 3.0, 3.0), Step::Nothing, "there are enough");
    let room = wizard.preview();
    assert!((room.play_area_size - Vec2::new(3.0, 2.0)).length() < 1e-4 && room.play_area_yaw.abs() < 1e-4, "{room:?}");
    assert!(room.play_area_center.length() < 1e-4 && room.chaperone.is_empty());
    wizard.undo();
    assert_eq!(wizard.marks().len(), 2);
}

#[test]
fn the_front_of_marked_corners_is_right_in_every_direction() {
    for quarter in 0..8 {
        let yaw = quarter as f32 * std::f32::consts::FRAC_PI_4;
        let place = |x: f32, z: f32| turned(Vec2::new(x, z), yaw);
        let found = from_corners(place(-1.5, -1.0), place(1.5, -1.0), place(1.5, 1.0));
        assert!((found.size - Vec2::new(3.0, 2.0)).length() < 1e-4 && found.center.length() < 1e-4, "{found:?}");
        assert!(between_half_turns(found.yaw - yaw).abs() < 1e-4, "{yaw}: {found:?}");
    }
}

#[test]
fn a_held_trigger_marks_one_corner_and_the_one_that_pressed_next_marks_none() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    wizard.use_method(Method::Corners);
    wizard.back();
    wizard.next(&seen());
    assert_eq!(wizard.trigger(Some(Vec2::ZERO), true), Step::Nothing, "still held from the button");
    wizard.trigger(Some(Vec2::ZERO), false);
    assert_eq!(wizard.trigger(Some(Vec2::ZERO), true), Step::Grew);
    assert_eq!(wizard.trigger(Some(Vec2::new(2.0, 0.0)), true), Step::Nothing, "held");
}

#[test]
fn a_size_can_be_picked_without_controllers() {
    let bare = Seen { controllers_on: 0, controllers: 0, ..seen() };
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    assert!(wizard.trouble(&bare).unwrap().contains("pick a size"));
    wizard.use_method(Method::Size);
    assert_eq!(wizard.trouble(&bare), None);
    wizard.set_size(Vec2::new(3.0, 0.1));
    assert_eq!(wizard.size(), Vec2::new(3.0, SMALLEST_SIDE_M));
    wizard.set_size(Vec2::new(3.0, 1.2));
    wizard.follow(&bare);
    assert!(wizard.next(&bare));
    assert!(wizard.remark().unwrap().contains("1.2"), "small, but allowed: {:?}", wizard.remark());
    let room = wizard.finish(&RoomSetup::default()).unwrap();
    assert_eq!((room.play_area_center.x, room.play_area_center.z), (0.5, 0.25));
    assert!((room.play_area_size - Vec2::new(3.0, 1.2)).length() < 1e-5 && (room.play_area_yaw - 0.3).abs() < 1e-5);
}

#[test]
fn lost_tracking_loses_nothing() {
    let blind = Seen { head: None, controllers: 0, ..seen() };
    let mut wizard = at(Stage::Area, SpaceKind::Stationary);
    let before = wizard.outline(None);
    wizard.follow(&blind);
    assert_eq!(wizard.outline(None), before);
    assert!(wizard.trouble(&blind).is_some() && wizard.next(&blind), "where it was last");

    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    draw(&mut wizard, &[(-1.5, -1.2), (1.5, -1.2), (1.5, 0.0)]);
    let line = wizard.drawing().line().len();
    wizard.follow(&blind);
    assert_eq!(wizard.trigger(None, true), Step::Nothing);
    assert!(wizard.drawing().line().len() == line && wizard.trouble(&blind).unwrap().contains("lost"));
}

#[test]
fn the_floor_can_be_kept_or_corrected() {
    let mut wizard = Wizard::new(&RoomSetup::default());
    assert_eq!(wizard.known_floor(&seen()), None, "base stations know no floor");
    assert!(!wizard.keep_floor(&seen()));
    let itself = Seen { tracking: HeadsetTracking::Itself, ..seen() };
    assert!(wizard.keep_floor(&itself) && wizard.floor() == Some(0.0));
    wizard.nudge_floor(0.02);
    assert_eq!(wizard.floor(), Some(0.02));
    (0..100).for_each(|_| wizard.nudge_floor(-0.1));
    assert_eq!(wizard.floor(), Some(-0.5), "it stays near what was measured");
    let before = RoomSetup { floor_height: Some(-0.1), ..RoomSetup::default() };
    let mut wizard = Wizard::new(&before);
    assert!(wizard.keep_floor(&itself) && wizard.floor() == Some(-0.1), "the saved one comes first");
}

#[test]
fn only_the_edge_can_be_made_again() {
    let mut before = RoomSetup::default();
    assert_eq!(Wizard::edge_again(&before).stage(), Stage::Welcome, "there is no floor to keep");
    before.make_stationary(Vec3::ZERO, 0.0, 1.5, 0.1, CalibrationQuality::Good);
    let mut wizard = Wizard::edge_again(&before);
    assert_eq!((wizard.stage(), wizard.kind(), wizard.floor()), (Stage::Area, Some(SpaceKind::Stationary), Some(0.1)));
    assert!((wizard.radius() - 1.5).abs() < 1e-5 && wizard.is_under_way());
    assert!(wizard.back() && wizard.stage() == Stage::Floor);
}

#[test]
fn the_front_is_turned_at_the_end() {
    let mut wizard = at(Stage::Check, SpaceKind::Stationary);
    wizard.turn_front(-1.0);
    assert!((wizard.preview().play_area_yaw + 1.0).abs() < 1e-5);
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    wizard.use_method(Method::Corners);
    [(-1.5, -1.0), (1.5, -1.0), (1.5, 1.0)].into_iter().for_each(|(x, z)| _ = click(&mut wizard, x, z));
    assert!(wizard.next(&seen()));
    wizard.turn_front(1.4);
    let room = wizard.preview();
    assert!((room.play_area_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-4, "the nearest side: {room:?}");
    assert!((room.play_area_size - Vec2::new(2.0, 3.0)).length() < 1e-4);
}

#[test]
fn a_room_that_somebody_else_changed_no_longer_fits() {
    let before = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    let mut wizard = Wizard::new(&before);
    assert!(wizard.fits(&before, None));
    assert!(!wizard.fits(&RoomSetup::default(), None) && !wizard.fits(&RoomSetup { floor_height: Some(0.3), ..before.clone() }, None));
    // Recentering, or a tool that drags the room around.
    let dragged = RoomSetup { play_area_center: Vec3::X, play_area_yaw: 0.4, ..before.clone() };
    assert!(wizard.fits(&dragged, None));
    // After somebody else had a turn it is their play area.
    wizard.give_way();
    assert!(wizard.fits(&dragged, None), "as it was when their turn began");
    let sits = RoomSetup { origin_mode: crate::TrackingOriginMode::Seated, ..dragged.clone() };
    assert!(wizard.fits(&sits, None));
    for change in [
        |room: &mut RoomSetup| room.play_area_center.z = 0.2,
        |room: &mut RoomSetup| room.play_area_size.x = 3.0,
        |room: &mut RoomSetup| room.play_area_yaw = 0.0,
        |room: &mut RoomSetup| room.chaperone = circle(Vec2::ZERO, 1.0),
    ] {
        let mut theirs = dragged.clone();
        change(&mut theirs);
        assert!(!wizard.fits(&theirs, None), "{theirs:?}");
    }
    // They have left it as it was, and it goes on here.
    assert!(wizard.fits(&dragged, None));
    wizard.go_on();
    assert!(wizard.fits(&RoomSetup { play_area_center: Vec3::Z, ..dragged }, None));
}

#[test]
fn an_empty_room_of_other_base_stations_is_another_one() {
    let empty = RoomSetup::default();
    let mut wizard = Wizard::new(&empty).in_space(Some("lighthouse"));
    assert!(wizard.fits(&empty, None) && wizard.fits(&empty, Some("lighthouse:7")), "the number comes a little later");
    assert!(wizard.fits(&empty, Some("lighthouse")) && wizard.fits(&empty, Some("lighthouse:7")));
    assert!(!wizard.fits(&empty, Some("lighthouse:8")));
    assert!(wizard.fits(&empty, Some("lighthouse:7")), "back again");
}

#[test]
fn the_beginning_says_what_is_there() {
    let wizard = Wizard::new(&RoomSetup::default());
    let [headset, controllers] = wizard.needs(&Seen { controllers: 0, ..seen() }, &pc());
    assert!(headset.ready && !headset.optional && !controllers.ready && controllers.optional);
    assert!(controllers.text.contains("Not tracked"), "{controllers:?}");
    let [headset, _] = wizard.needs(&Seen { head: None, ..seen() }, &pc());
    assert!(headset.text.contains("base stations"));
    let [headset, _] = wizard.needs(&Seen { head: None, tracking: HeadsetTracking::Itself, ..seen() }, &pc());
    assert!(!headset.text.contains("base stations"));
    // Nobody can press a button in the headset without a controller.
    let none = Seen { controllers_on: 0, controllers: 0, ..seen() };
    let [[_, on_pc], [_, in_headset]] = [SetupPlace::Pc, SetupPlace::Headset].map(|place| wizard.needs(&none, &Here { place, ..pc() }));
    assert!(on_pc.optional && on_pc.text.contains("pick a size"));
    assert!(!in_headset.optional && in_headset.text.contains("on the PC"));
}

#[test]
fn a_trigger_fixes_the_spot_and_the_front_and_another_frees_them() {
    let elsewhere = Seen { head: Some((Vec3::new(3.0, 1.7, 3.0), 2.0)), ..seen() };
    for method in [None, Some(Method::Size)] {
        let mut wizard = at(Stage::Area, method.map_or(SpaceKind::Stationary, |_| SpaceKind::RoomScale));
        method.into_iter().for_each(|method| wizard.use_method(method));
        wizard.follow(&seen());
        assert!(wizard.wants_trigger() && !wizard.is_fixed());
        assert_eq!(wizard.trigger(None, true), Step::Nothing, "still held from the button");
        assert_eq!(click(&mut wizard, 9.0, 9.0), Step::Closed);
        assert!(wizard.is_fixed() && wizard.says(&seen(), &pc()).text.starts_with("Fixed here"));
        // They walk to the PC.
        wizard.follow(&elsewhere);
        let room = wizard.preview();
        assert_eq!((room.play_area_center.x, room.play_area_center.z), (0.5, 0.25));
        assert!((room.play_area_yaw - 0.3).abs() < 1e-5);
        assert_eq!(click(&mut wizard, 9.0, 9.0), Step::Grew);
        wizard.follow(&elsewhere);
        assert!(!wizard.is_fixed() && wizard.preview().play_area_center.x == 3.0);
        // Nobody knows where the headset is.
        wizard.follow(&Seen { head: None, ..seen() });
        assert_eq!(click(&mut wizard, 9.0, 9.0), Step::Crossed);
        assert!(!wizard.is_fixed());
    }
}

#[test]
fn a_spot_that_was_left_with_next_stays_with_its_front() {
    let elsewhere = Seen { head: Some((Vec3::new(3.0, 1.7, 3.0), 2.0)), ..seen() };
    let mut wizard = at(Stage::Check, SpaceKind::Stationary);
    // Here a trigger turns the front to where they look.
    wizard.follow(&elsewhere);
    wizard.trigger(None, false);
    assert_eq!(wizard.trigger(None, true), Step::Closed);
    assert!(wizard.back());
    wizard.follow(&elsewhere);
    let room = wizard.preview();
    assert!(wizard.is_fixed() && room.play_area_center.x == 0.5 && (room.play_area_yaw - 2.0).abs() < 1e-5, "{room:?}");
    assert!(wizard.next(&seen()) && (wizard.preview().play_area_yaw - 2.0).abs() < 1e-5);
    // Another spot has another front.
    wizard.back();
    wizard.free();
    wizard.follow(&seen());
    assert!((wizard.preview().play_area_yaw - 0.3).abs() < 1e-5);
}

#[test]
fn the_front_goes_only_with_its_edge() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    let around = [(-1.5, -1.2), (1.5, -1.2), (1.5, 1.2), (-1.5, 1.2), (-1.5, -1.2)];
    draw(&mut wizard, &around);
    let natural = wizard.preview().play_area_yaw;
    wizard.next(&seen());
    wizard.turn_front(natural + std::f32::consts::FRAC_PI_2);
    let turned = wizard.preview().play_area_yaw;
    assert!((turned - natural).abs() > 1.0);
    wizard.back();
    wizard.next(&seen());
    assert_eq!(wizard.preview().play_area_yaw, turned, "only looked at again");
    wizard.back();
    wizard.undo();
    draw(&mut wizard, &around);
    assert!(wizard.next(&seen()), "{:?}", wizard.obstacle(&seen()));
    assert!((wizard.preview().play_area_yaw - natural).abs() < 0.1);
}

#[test]
fn what_is_wrong_with_one_way_is_nothing_to_another() {
    // Around too little, a line that crosses itself, and a corner too close.
    let small = [(-0.36, -0.36), (0.36, -0.36), (0.36, 0.36), (-0.36, 0.36)];
    let crossed = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, -1.0)];
    let fine = |wizard: &mut Wizard| {
        assert!(wizard.is_wrong());
        for method in [Method::Size, Method::Corners] {
            wizard.use_method(method);
            assert!(!wizard.is_wrong() && !wizard.is_too_small() && !wizard.says(&seen(), &pc()).wrong, "{method:?}");
        }
        wizard.choose(SpaceKind::Stationary);
        assert!(!wizard.is_wrong() && !wizard.is_too_small());
        wizard.choose(SpaceKind::RoomScale);
    };
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    draw(&mut wizard, &small);
    wizard.next(&seen());
    assert!(wizard.is_too_small());
    fine(&mut wizard);
    wizard.use_method(Method::Draw);
    assert!(wizard.is_too_small(), "the line is still there");
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    draw(&mut wizard, &crossed);
    fine(&mut wizard);
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    wizard.use_method(Method::Corners);
    click(&mut wizard, 0.0, 0.0);
    assert_eq!(click(&mut wizard, 0.1, 0.0), Step::Crossed);
    assert!(wizard.is_wrong() && !wizard.is_too_small());
    wizard.use_method(Method::Draw);
    assert!(!wizard.is_wrong());
    wizard.use_method(Method::Corners);
    assert!(!wizard.is_wrong() && wizard.marks().len() == 1);
}

#[test]
fn recentering_meanwhile_is_not_undone() {
    let mut wizard = at(Stage::Check, SpaceKind::Stationary);
    let seated_origin = Some(crate::SeatedOrigin { position: Vec3::new(1.0, 1.2, 0.0), yaw: 0.5 });
    let now = RoomSetup { seated_origin, origin_mode: crate::TrackingOriginMode::Seated, ..RoomSetup::default() };
    let room = wizard.finish(&now).unwrap();
    assert_eq!((room.seated_origin, room.origin_mode), (now.seated_origin, now.origin_mode));
    assert!(room.stationary_radius().is_some() && room.floor_height == Some(-0.02));
}

#[test]
fn drawn_walls_have_two_sizes_with_names() {
    let mut wizard = at(Stage::Area, SpaceKind::RoomScale);
    assert!(wizard.sizes().is_empty());
    draw(&mut wizard, &[(-1.5, -1.2), (1.5, -1.2), (1.5, 0.0), (0.5, 1.2), (-1.5, 1.2), (-1.5, -1.2)]);
    let sizes = wizard.sizes();
    let [(boundary, whole), (area, inside)] = &sizes[..] else { panic!("{sizes:?}") };
    assert_eq!((*boundary, *area), ("Boundary", "Area for games"));
    assert!(whole.starts_with("3.0") && whole != inside, "{sizes:?}");
    let spot = at(Stage::Check, SpaceKind::Stationary);
    assert_eq!(spot.sizes().iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["Size"]);
}

#[test]
fn it_says_what_warns_the_user_and_whose_triggers_count() {
    let mut before = RoomSetup::default();
    before.make_stationary(Vec3::ZERO, 0.0, 1.5, 0.1, CalibrationQuality::Good);
    let mut again = Wizard::edge_again(&before);
    again.choose(SpaceKind::RoomScale);
    let off = Here { boundary: Warning::Off, ..pc() };
    assert!(again.care(&pc()).unwrap().contains("old boundary"));
    for nothing in [off, Here { boundary: Warning::Appears { by_headset: false }, ..pc() }] {
        assert!(again.care(&nothing).unwrap().contains("Nothing"));
    }
    assert!(at(Stage::Area, SpaceKind::RoomScale).care(&pc()).unwrap().contains("Nothing"), "there is no old one");
    let open = Here { dashboard: true, ..pc() };
    assert!(again.no_triggers(&seen(), &open).is_some() && again.no_triggers(&seen(), &pc()).is_none());
    assert!(again.no_triggers(&seen(), &headset()).is_none(), "the headset's own pages");
}

#[test]
fn the_last_page_says_what_the_boundary_does() {
    let mut done = at(Stage::Check, SpaceKind::Stationary);
    done.finish(&RoomSetup::default());
    let says = |boundary, here: Here| done.lead(&seen(), &Here { boundary, ..here }).unwrap_or_default().into_owned();
    let why = Some("Nothing makes it appear. Turn on your head or your hands");
    for headset in [true, false] {
        assert!(says(Warning::new(true, headset, !headset, None), pc()).contains("appears when you come close"));
        assert!(says(Warning::new(false, headset, headset, None), pc()).contains("switched off"));
    }
    // Switched on, but only its line on the floor shows, and always.
    let line = Warning::new(true, false, false, None);
    assert_eq!((says(line, pc()), says(Warning::Unknown, pc())), (String::new(), String::new()));
    let nobody = Warning::new(true, false, false, why);
    assert_eq!(says(nobody, pc()), "The boundary is switched on. Nothing makes it appear. Turn on your head or your hands.");
    assert!(says(nobody, headset()).ends_with("Turn on your head or your hands under Settings, Boundary."));
}

#[test]
fn nobody_is_told_to_lay_down_a_controller_while_they_lay_down_the_headset() {
    let mut wizard = at(Stage::Floor, SpaceKind::Stationary);
    wizard.forget_floor();
    let lead = |here: Here| wizard.lead(&seen(), &here).unwrap();
    assert!(lead(headset()).contains("Lay a controller"));
    assert!(!lead(Here { headset_lies: true, ..headset() }).contains("controller"));
}
