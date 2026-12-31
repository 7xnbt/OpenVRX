//! The desktop in the room while the dashboard is closed and a game runs:
//! who may use it, what reaches the PC, and what the game gets meanwhile.
#![cfg(windows)]

mod bench;

use std::time::{Duration, Instant};

use bench::{on_overlay, wait_until, Bench, Program, TestOptions, HEADSET, LEFT, RIGHT};
use glam::{Quat, Vec2, Vec3};
use openvrx_client::Inputs;
use openvrx_config::DesktopConfig;
use openvrx_core::pose::Pose;
use openvrx_dashboard::desktop::{InputEvent, MouseButton};
use openvrx_dashboard::easel::Panel;
use openvrx_dashboard::screen::{STRIP, STRIP_USED};
use openvrx_dashboard::ui::STRIP_PLACE;
use openvrx_ipc::session::{AppKind, OverlayAnchor};
use openvrx_ipc::shared::{component_bit, SessionState};

/// Height of the bench's monitor for its width.
const FLAT: f32 = 360.0 / 640.0;
/// Nothing is there.
const ELSEWHERE: Vec3 = Vec3::new(0.0, 2.6, -1.0);
const TRIGGER: [&str; 1] = ["trigger"];
/// What a pointer uses, and nothing else.
const EVERYTHING: [&str; 5] = ["a", "b", "thumbstick", "trackpad", "trigger"];
const CLICK: [(MouseButton, bool); 2] = [(MouseButton::Left, true), (MouseButton::Left, false)];

/// A game runs, the desktop is in the room, and the dashboard is closed.
struct Playing {
    bench: Bench,
    game: Program,
}

impl Playing {
    /// Put the desktop somewhere with a button of the dashboard.
    fn with(button: &str, set: impl FnOnce(&mut DesktopConfig)) -> Self {
        let mut options = TestOptions::default();
        set(&mut options.config.dashboard.desktop);
        let bench = Bench::with(options);
        let game = Program::start("a.game", AppKind::Scene);
        bench.open();
        bench.click("desktop");
        wait_until("the desktop is shown", || bench.visible().iter().any(|name| name == "desktop"));
        bench.click(button);
        bench.point(RIGHT, ELSEWHERE);
        let playing = Self { bench, game };
        playing.close();
        playing
    }

    fn start() -> Self {
        Self::with("dock-detach", |_| {})
    }

    fn close(&self) {
        self.bench.close();
        wait_until("only the desktop is left", || self.bench.visible() == ["desktop"]);
        wait_until("the game goes on", || self.game.session.state() == SessionState::Focused);
        self.bench.pc.events.lock().unwrap().clear();
    }

    fn shows(&self, name: &str) -> bool {
        self.bench.visible().iter().any(|visible| visible == name)
    }

    fn on_desktop(&self, x: f32, y: f32) -> Vec3 {
        on_overlay(&self.bench.overlay("desktop"), Vec2::new(x, y), FLAT)
    }

    /// The parts of a controller that the game doesn't get.
    fn taken(&self, hand: u32) -> Vec<String> {
        let link = self.game.session.link();
        let taken = link.block().devices[hand as usize].taken.load(std::sync::atomic::Ordering::Acquire);
        let detail = link.device(hand).expect("the controller");
        let is_taken = |index: usize| taken & component_bit(index) != 0;
        let mut names = Vec::new();
        for (index, component) in detail.components.iter().enumerate().filter(|(index, _)| is_taken(*index)) {
            let (name, part) = component.path["/input/".len()..].split_once('/').unwrap();
            assert!(part != "touch" || name == "trackpad", "the game may know that a finger lies on {name}, component {index}");
            names.push(name.to_owned());
        }
        names.sort();
        names.dedup();
        names
    }

    /// What the game reads of a controller.
    fn reads(&self, hand: u32, path: &str) -> f32 {
        let component = self.bench.test().component(hand, path) as usize;
        let block = &self.game.session.link().block().devices[hand as usize];
        Inputs::new(block, AppKind::Scene).get(component).expect("a component").value
    }

    /// Point at the desktop until the hand may use it.
    fn get_ready(&self, hand: u32) {
        self.bench.point(hand, self.on_desktop(0.5, 0.5));
        wait_until("the hand is ready", || !self.taken(hand).is_empty());
    }

    fn select(&self, hand: u32) {
        self.get_ready(hand);
        self.bench.pull(hand);
        wait_until("the buttons are below the desktop", || self.shows("strip") && self.taken(hand) == EVERYTHING);
        assert_eq!(self.clicks(), [], "the pull that selects it is no click");
    }

    /// What the buttons of the PC's mouse have done since the last time.
    fn clicks(&self) -> Vec<(MouseButton, bool)> {
        let events = std::mem::take(&mut *self.bench.pc.events.lock().unwrap());
        events.iter().filter_map(|e| if let InputEvent::Button { button, down } = e { Some((*button, *down)) } else { None }).collect()
    }

    /// Keys the PC got since the last time, and whether they went down.
    fn keys(&self) -> Vec<(u16, bool)> {
        let events = std::mem::take(&mut *self.bench.pc.events.lock().unwrap());
        events.iter().filter_map(|e| if let InputEvent::Key(stroke) = e { Some((stroke.code, stroke.down)) } else { None }).collect()
    }

    /// Nobody uses the desktop any more, and the game has everything.
    fn is_over(&self) -> bool {
        self.bench.visible() == ["desktop"] && [LEFT, RIGHT].iter().all(|hand| self.taken(*hand).is_empty())
    }
}

#[test]
fn a_ray_that_rests_on_the_desktop_makes_a_hand_ready_and_the_next_pull_selects_it() {
    let playing = Playing::start();
    let bench = &playing.bench;
    assert!(playing.is_over());
    let felt = |hand: u32| bench.test().vibrations().iter().filter(|v| v.device == hand).count();
    let before = felt(RIGHT);
    playing.get_ready(RIGHT);
    assert_eq!(playing.taken(RIGHT), TRIGGER);
    wait_until("it can be seen", || playing.shows("corner") && playing.shows("cursor"));
    assert_eq!(felt(RIGHT), before + 1, "a tick");
    assert!(!playing.shows("strip") && playing.taken(LEFT).is_empty());
    assert!(bench.pc.events.lock().unwrap().is_empty(), "the PC's mouse stays where it is");

    bench.trigger(RIGHT, 1.0);
    assert_eq!((playing.reads(RIGHT, "/input/trigger/value"), playing.reads(RIGHT, "/input/trigger/click")), (0.0, 0.0));
    wait_until("the buttons appear", || playing.shows("strip") && bench.overlay("strip").state.color[3] > 0.999);
    bench.trigger(RIGHT, 0.0);
    assert_eq!(playing.clicks(), [], "it only selects");
    assert_eq!(playing.taken(RIGHT), EVERYTHING);
    // They are right under the desktop, in the middle of it.
    let marks = bench.seen().marks.into_iter().find(|(panel, _)| *panel == Panel::Strip).expect("they are drawn").1;
    let (end, top) = (playing.on_desktop(0.5, 1.0), bench.place(Panel::Strip, marks.places[STRIP_PLACE].center_top()));
    let down = (end - playing.on_desktop(0.5, 0.0)).normalize();
    let gap = (top - end) / (bench.overlay("strip").state.width_m / STRIP.x);
    assert!((8.0..=10.5).contains(&gap.length()) && gap.normalize().dot(down) > 0.999, "{gap} is not along {down}");

    // From now on a pull is a click, and the game knows nothing of it.
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.reads(RIGHT, "/input/trigger/value"), 0.0);
    bench.trigger(RIGHT, 0.0);
    assert_eq!(playing.clicks(), CLICK);
    assert!(!bench.seen().open && playing.game.session.state() == SessionState::Focused, "the game isn't paused");
    // The other hand plays on.
    bench.trigger(LEFT, 1.0);
    assert_eq!((playing.reads(LEFT, "/input/trigger/value"), playing.taken(LEFT)), (1.0, Vec::new()));
}

#[test]
fn a_selected_desktop_works_as_with_the_open_dashboard() {
    let playing = Playing::start();
    let bench = &playing.bench;
    let place = || bench.test().config().dashboard.desktop.detached;
    playing.select(RIGHT);
    bench.point(RIGHT, playing.on_desktop(0.25, 0.5));
    let at = |event: &InputEvent| if let InputEvent::Move(to) = event { Some(*to) } else { None };
    let last = bench.pc.events.lock().unwrap().iter().rev().find_map(at).expect("the mouse moves");
    let wanted = [bench::MONITOR[0] + 160, bench::MONITOR[1] + 180];
    assert!((last[0] - wanted[0]).abs() <= 3 && (last[1] - wanted[1]).abs() <= 3, "{last:?} instead of {wanted:?}");

    // The right mouse button and the wheel.  The game hears of neither.
    playing.clicks();
    bench.test().set_input(RIGHT, "/input/b/click", 1.0);
    bench.frames(8);
    assert_eq!(playing.reads(RIGHT, "/input/b/click"), 0.0);
    bench.test().set_input(RIGHT, "/input/b/click", 0.0);
    bench.frames(8);
    assert_eq!(playing.clicks(), [(MouseButton::Right, true), (MouseButton::Right, false)]);
    bench.test().set_input(RIGHT, "/input/thumbstick/y", 1.0);
    let steps = |event: &InputEvent| matches!(event, InputEvent::Wheel { sideways: false, steps } if *steps > 0);
    wait_until("the desktop is scrolled", || bench.pc.events.lock().unwrap().iter().any(steps));
    assert_eq!(playing.reads(RIGHT, "/input/thumbstick/y"), 0.0);
    bench.test().set_input(RIGHT, "/input/thumbstick/y", 0.0);

    // Its buttons and its keyboard, which stands below them.
    playing.keys();
    bench.click("hotkey-copy");
    assert_eq!(playing.keys().first(), Some(&(0x1D, true)));
    bench.click("strip-keyboard");
    wait_until("the keyboard is there", || playing.shows("keyboard"));
    let used = on_overlay(&bench.overlay("strip"), Vec2::new(0.5, STRIP_USED / STRIP.y), STRIP.y / STRIP.x);
    let (_, key) = bench.find("key:Enter");
    assert!(bench.place(Panel::Keyboard, key).y < used.y);
    playing.keys();
    bench.click("key:Enter");
    assert_eq!(playing.keys(), [(0x1C, true), (0x1C, false)]);
    assert_eq!(playing.taken(RIGHT), EVERYTHING);
    bench.click("key:Hide");
    wait_until("the keyboard is gone", || !playing.shows("keyboard"));
    assert!(playing.shows("strip"));

    // The corner and the handle, and where it was put is kept.
    let (width, before) = (place().width, playing.on_desktop(0.5, 0.5));
    let corner = on_overlay(&bench.overlay("corner"), Vec2::splat(0.5), 1.0);
    bench.point(RIGHT, corner);
    bench.trigger(RIGHT, 1.0);
    bench.point(RIGHT, corner + (corner - before) * 0.3);
    bench.trigger(RIGHT, 0.0);
    wait_until("the size is saved", || place().width > width * 1.15);
    bench.point_at(RIGHT, "strip-handle");
    bench.trigger(RIGHT, 1.0);
    bench.point(RIGHT, Vec3::new(-0.5, 1.4, -0.9));
    bench.trigger(RIGHT, 0.0);
    wait_until("the place is saved", || place().place.is_some());
    bench.frames(40);
    let after = playing.on_desktop(0.5, 0.5);
    assert!(after.x < before.x - 0.6, "{before} {after}");
    assert_eq!(playing.clicks(), [], "none of that was a click");
    // It is kept seen from where the dashboard would be: straight ahead.
    let (turn, seen) = (place().place.expect("it was saved").turn, after - Vec3::Y * 1.7);
    assert!((turn + seen.x.atan2(-seen.z).to_degrees()).abs() < 1.5, "{turn} {seen}");
}

#[test]
fn a_desktop_that_is_too_far_away_is_brought_before_the_user() {
    // Straight ahead, and small to the eye.
    let far = openvrx_config::desktop::DetachedPlace { turn: 0.0, lift: 0.2, away: 3.0 };
    let playing = Playing::with("dock-detach", |desktop| desktop.detached.place = Some(far));
    let bench = &playing.bench;
    let seen = |look: Quat| look.inverse() * (playing.on_desktop(0.5, 0.5) - Vec3::Y * 1.7);
    assert!((seen(Quat::IDENTITY) - Vec3::new(0.0, 0.2, -3.0)).length() < 0.05, "{}", seen(Quat::IDENTITY));
    playing.select(RIGHT);
    bench.click("strip-keyboard");
    wait_until("the keyboard is there", || playing.shows("keyboard"));
    // The user looks a little to the left by then.
    let look = Quat::from_rotation_y(0.3);
    bench.test().set_pose(HEADSET, Pose { position: Vec3::Y * 1.7, orientation: look, ..Pose::identity_valid() });
    bench.click("strip-bring");
    wait_until("it is right before them", || seen(look).z > -1.3);
    let there = seen(look);
    assert!(there.x.atan2(-there.z).to_degrees().abs() < 10.0 && (there.z + 1.15).abs() < 0.05, "{there}");
    assert!(playing.shows("strip"), "it is still selected");
    let keyboard = || look.inverse() * (on_overlay(&bench.overlay("keyboard"), Vec2::splat(0.5), FLAT) - Vec3::Y * 1.7);
    wait_until("the keyboard is before it", || keyboard().x.atan2(-keyboard().z).to_degrees().abs() < 3.0);
    // Where it belongs beside the dashboard isn't forgotten.
    assert_eq!(bench.test().config().dashboard.desktop.detached.place, Some(far));
}

#[test]
fn a_desktop_that_was_brought_before_the_user_is_moved_from_there() {
    let playing = Playing::start();
    let bench = &playing.bench;
    let saved = || bench.test().config().dashboard.desktop.detached;
    // In degrees to the left of where the user looks.
    let direction = || {
        let way = playing.on_desktop(0.5, 0.5) - Vec3::Y * 1.7;
        -way.x.atan2(-way.z).to_degrees()
    };
    playing.select(RIGHT);
    bench.click("strip-bring");
    wait_until("it is before them", || direction().abs() < 1.0);
    // Another size is no other place.
    let (width, middle) = (saved().width, playing.on_desktop(0.5, 0.5));
    let corner = on_overlay(&bench.overlay("corner"), Vec2::splat(0.5), 1.0);
    bench.point(RIGHT, corner);
    bench.trigger(RIGHT, 1.0);
    bench.point(RIGHT, corner + (corner - middle) * 0.2);
    bench.trigger(RIGHT, 0.0);
    wait_until("the size is saved", || saved().width > width * 1.1);
    assert_eq!(saved().place, None);
    // To the left, and then farther: beside a dashboard it is there too.
    for (to, least) in [(Vec3::new(-0.7, 1.2, -0.85), 30.0), (Vec3::new(-1.0, 1.2, -0.5), 50.0)] {
        bench.point_at(RIGHT, "strip-handle");
        bench.trigger(RIGHT, 1.0);
        bench.point(RIGHT, to);
        bench.trigger(RIGHT, 0.0);
        assert!(direction() > least, "{}", direction());
        wait_until("the place is saved", || saved().place.is_some_and(|place| (place.turn - direction()).abs() < 2.0));
    }
}

#[test]
fn a_desktop_that_was_brought_before_the_user_comes_along_to_there() {
    let playing = Playing::with("dock-detach", |desktop| desktop.detached.follow = true);
    let bench = &playing.bench;
    // In degrees to the right of straight ahead.
    let direction = |look: Quat| {
        let seen = look.inverse() * (playing.on_desktop(0.5, 0.5) - Vec3::Y * 1.7);
        seen.x.atan2(-seen.z).to_degrees()
    };
    playing.select(RIGHT);
    bench.click("strip-bring");
    wait_until("it is before them", || direction(Quat::IDENTITY).abs() < 1.0);
    bench.point(RIGHT, ELSEWHERE);
    let look = Quat::from_rotation_y(-60.0_f32.to_radians());
    bench.test().set_pose(HEADSET, Pose { position: Vec3::Y * 1.7, orientation: look, ..Pose::identity_valid() });
    bench.frames(200);
    assert!(direction(look).abs() < 3.0, "{}", direction(look));
}

#[test]
fn a_trigger_that_is_pulled_already_stays_with_the_game() {
    let playing = Playing::start();
    let bench = &playing.bench;
    bench.trigger(RIGHT, 1.0);
    bench.point(RIGHT, playing.on_desktop(0.5, 0.5));
    bench.frames(60);
    assert!(playing.is_over(), "{:?}", bench.visible());
    assert_eq!(playing.reads(RIGHT, "/input/trigger/value"), 1.0);
    // Pulled again at once it still is the game's, for the ray hasn't rested
    // with the trigger up.
    bench.trigger(RIGHT, 0.0);
    wait_until("the hand is ready", || playing.taken(RIGHT) == TRIGGER);
    // The stick is pushed for the game while the desktop is selected: that is
    // still seen there until it is let go.
    bench.test().set_input(RIGHT, "/input/thumbstick/x", 0.8);
    bench.pull(RIGHT);
    wait_until("it is selected", || playing.taken(RIGHT) == ["a", "b", "trackpad", "trigger"]);
    assert_eq!(playing.reads(RIGHT, "/input/thumbstick/x"), 0.8);
    bench.test().set_input(RIGHT, "/input/thumbstick/x", 0.0);
    wait_until("the stick is the desktop's too", || playing.taken(RIGHT) == EVERYTHING);
}

#[test]
fn what_is_held_on_the_desktop_stays_there_until_it_is_let_go() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.select(RIGHT);
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.clicks(), CLICK[..1]);
    bench.point(RIGHT, ELSEWHERE);
    bench.frames(60);
    assert_eq!(playing.clicks(), [], "a drag goes on beyond the edge");
    assert_eq!(playing.reads(RIGHT, "/input/trigger/value"), 0.0, "the game sees no pull that began elsewhere");
    assert_eq!(playing.taken(RIGHT), EVERYTHING);
    // Half pulled it is no click any more, but not at rest either.
    bench.trigger(RIGHT, 0.4);
    assert_eq!(playing.clicks(), CLICK[1..]);
    bench.frames(30);
    assert_eq!((playing.reads(RIGHT, "/input/trigger/value"), playing.taken(RIGHT)), (0.0, EVERYTHING.map(String::from).into()));
    bench.trigger(RIGHT, 0.0);
    wait_until("the game has the trigger back", || playing.taken(RIGHT).is_empty());
    assert!(playing.shows("strip"), "it is still selected");
}

#[test]
fn a_pull_elsewhere_ends_it_and_belongs_to_the_game() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.select(RIGHT);
    bench.point(RIGHT, ELSEWHERE);
    wait_until("the game has the hand back", || playing.taken(RIGHT).is_empty());
    assert!(playing.shows("strip"));
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.reads(RIGHT, "/input/trigger/value"), 1.0);
    wait_until("it is over", || playing.is_over());
    bench.trigger(RIGHT, 0.0);
    assert_eq!(playing.clicks(), []);
}

#[test]
fn it_is_over_when_nobody_has_pointed_at_it_for_a_while() {
    let playing = Playing::start();
    playing.select(RIGHT);
    playing.bench.point(RIGHT, ELSEWHERE);
    let start = Instant::now();
    while !playing.is_over() {
        assert!(start.elapsed() < Duration::from_secs(20), "it is still selected");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(start.elapsed() > Duration::from_millis(2500), "{:?}", start.elapsed());
    // It can be selected again.
    playing.select(RIGHT);
}

#[test]
fn opening_the_dashboard_lets_go_of_everything() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.select(RIGHT);
    bench.click("strip-keyboard");
    wait_until("the keyboard is there", || playing.shows("keyboard"));
    bench.point(RIGHT, playing.on_desktop(0.5, 0.5));
    playing.clicks();
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.clicks(), CLICK[..1]);
    bench.open();
    assert_eq!(playing.clicks(), CLICK[1..], "the PC's mouse doesn't stay pressed");
    assert_eq!(playing.taken(RIGHT), [""; 0]);
    assert!(!playing.shows("keyboard"), "{:?}", bench.visible());
    let order = |name: &str| bench.overlay(name).state.sort_order;
    assert!(order("main") > order("desktop") && order("main") > order("strip"), "the dashboard is in front");
    bench.trigger(RIGHT, 0.0);
    // Closed again nobody has selected it.
    bench.point(RIGHT, ELSEWHERE);
    playing.close();
    assert!(playing.is_over());
}

#[test]
fn a_controller_that_gets_lost_lets_go_of_the_mouse() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.select(RIGHT);
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.clicks(), CLICK[..1]);
    bench.test().set_pose(RIGHT, Pose::default());
    let mut heard = Vec::new();
    wait_until("the mouse is let go", || {
        heard.extend(playing.clicks());
        !heard.is_empty()
    });
    assert_eq!(heard, CLICK[1..]);
    assert_eq!(playing.reads(RIGHT, "/input/trigger/value"), 0.0, "still pulled, it is no pull for the game");
    bench.trigger(RIGHT, 0.0);
    wait_until("the game has everything back", || playing.taken(RIGHT).is_empty());
    wait_until("it is over", || playing.is_over());

    // One that is switched off keeps nothing either.
    playing.select(RIGHT);
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.clicks(), CLICK[..1]);
    bench.test().set_connected(RIGHT, false);
    wait_until("it is over", || playing.is_over());
    assert_eq!(playing.clicks(), CLICK[1..]);
}

#[test]
fn without_the_setting_the_desktop_is_only_looked_at() {
    let playing = Playing::with("dock-detach", |desktop| desktop.usable_in_games = false);
    let bench = &playing.bench;
    bench.point(RIGHT, playing.on_desktop(0.5, 0.5));
    bench.frames(60);
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.reads(RIGHT, "/input/trigger/value"), 1.0);
    bench.trigger(RIGHT, 0.0);
    assert!(playing.is_over() && bench.pc.events.lock().unwrap().is_empty(), "{:?}", bench.visible());
}

#[test]
fn switching_the_setting_off_ends_its_use_at_once() {
    let playing = Playing::start();
    playing.select(RIGHT);
    let since = Instant::now();
    playing.bench.test().change_config(|config| config.dashboard.desktop.usable_in_games = false);
    wait_until("it is over", || playing.is_over());
    assert!(since.elapsed() < Duration::from_secs(3), "after {:?}", since.elapsed());
}

#[test]
fn both_hands_can_use_it_and_take_turns() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.get_ready(LEFT);
    playing.get_ready(RIGHT);
    assert_eq!((playing.taken(LEFT), playing.taken(RIGHT)), (TRIGGER.map(String::from).into(), TRIGGER.map(String::from).into()));
    bench.pull(LEFT);
    wait_until("it is selected", || playing.shows("strip"));
    wait_until("both are the desktop's", || playing.taken(LEFT) == EVERYTHING && playing.taken(RIGHT) == EVERYTHING);
    assert_eq!(playing.clicks(), []);
    bench.pull(LEFT);
    assert_eq!(playing.clicks(), CLICK);
    // As with the dashboard the first pull of the other one takes over.
    bench.pull(RIGHT);
    assert_eq!(playing.clicks(), []);
    bench.pull(RIGHT);
    assert_eq!(playing.clicks(), CLICK);
    // One of them goes back to the game, and may fire there while the other
    // one still points at the desktop.
    bench.point(LEFT, ELSEWHERE);
    wait_until("the left one is the game's", || playing.taken(LEFT).is_empty());
    bench.trigger(LEFT, 1.0);
    assert_eq!(playing.reads(LEFT, "/input/trigger/value"), 1.0);
    bench.frames(30);
    assert!(playing.shows("strip") && playing.taken(RIGHT) == EVERYTHING);
}

#[test]
fn a_graphics_device_that_is_gone_leaves_nothing_behind() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.select(RIGHT);
    bench.trigger(RIGHT, 1.0);
    assert_eq!(playing.clicks(), CLICK[..1]);
    let stages = bench.seen().stages;
    bench.probe.break_graphics();
    let mut heard = Vec::new();
    wait_until("the mouse is let go", || {
        heard.extend(playing.clicks());
        !heard.is_empty()
    });
    assert_eq!(heard, CLICK[1..]);
    wait_until("the game has everything back", || playing.taken(RIGHT).is_empty());
    bench.trigger(RIGHT, 0.0);
    wait_until("the dashboard is back", || bench.seen().stages > stages);
}

#[test]
fn a_desktop_that_is_put_away_leaves_nothing_behind() {
    let playing = Playing::start();
    let bench = &playing.bench;
    playing.select(RIGHT);
    bench.click("strip-panel");
    wait_until("it is gone, and the game has everything", || bench.visible().is_empty() && playing.taken(RIGHT).is_empty());
}

#[test]
fn the_theater_is_used_the_same_way() {
    let playing = Playing::with("dock-theater", |_| {});
    playing.select(RIGHT);
    playing.bench.pull(RIGHT);
    assert_eq!(playing.clicks(), CLICK);
    let (before, theater) = (playing.on_desktop(0.5, 0.5), || playing.bench.test().config().dashboard.desktop.theater);
    let away = theater().distance;
    playing.bench.point_at(RIGHT, "strip-handle");
    playing.bench.trigger(RIGHT, 1.0);
    playing.bench.test().set_input(RIGHT, "/input/thumbstick/y", 1.0);
    playing.bench.frames(40);
    playing.bench.test().set_input(RIGHT, "/input/thumbstick/y", 0.0);
    playing.bench.trigger(RIGHT, 0.0);
    wait_until("the distance is saved", || theater().distance > away + 0.2);
    assert!(playing.on_desktop(0.5, 0.5).z < before.z - 0.2);
}

#[test]
fn a_desktop_on_a_hand_is_used_by_the_other_one() {
    let playing = Playing::with("dock-left", |_| {});
    let bench = &playing.bench;
    let hand = Pose { position: Vec3::new(-0.05, 1.05, -0.55), orientation: Quat::IDENTITY, ..Pose::identity_valid() };
    bench.test().set_pose(LEFT, hand);
    wait_until("the hand is calm", || matches!(bench.overlay("desktop").state.anchor, OverlayAnchor::Room { .. }));
    bench.frames(60);
    playing.select(RIGHT);
    assert!(playing.taken(LEFT).is_empty(), "the one that carries it only plays");
    assert!(!playing.shows("corner"), "its size is the settings'");
    bench.pull(RIGHT);
    assert_eq!(playing.clicks(), CLICK);
    bench.click("click-right");
    bench.point(RIGHT, playing.on_desktop(0.5, 0.5));
    playing.clicks();
    bench.pull(RIGHT);
    assert_eq!(playing.clicks(), [(MouseButton::Right, true), (MouseButton::Right, false)]);
    // The controller that carries it is switched off.
    bench.test().set_connected(LEFT, false);
    wait_until("nothing is left", || bench.visible().is_empty() && playing.taken(RIGHT).is_empty());
}
