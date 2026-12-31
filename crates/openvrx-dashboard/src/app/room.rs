//! Setting up the room in the headset: the map, measuring the floor, and
//! what the steps of the setup need of the user's hands and head.

use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_core::components::HapticEvent;
use openvrx_ipc::shared::DEVICE_POSE_VALID;
use openvrx_room_setup::{
    needs_setup, CalibrationQuality, FloorStep, HeadsetFloor, HeadsetFloorStep, Lying, Method, Seen, Stage, Step, Wizard, SETUP_KEPT,
};

use super::{floor, App};
use crate::geometry::Ray;
use crate::hands::HandState;
use crate::placement::heading_of;
use crate::pointer::Pointing;
use crate::state::{Floor, Page, SetupStep};
use crate::worker::Order;

/// How often the map of the room follows the user.
const MAP: Duration = Duration::from_millis(60);
/// How often the line on the floor follows the hand.
const LINE: Duration = Duration::from_millis(70);
/// The runtime forgets a line that isn't sent again.
const REMIND: Duration = Duration::from_secs(3);
/// Places on the floor farther away than this can't be pointed at well.
const FARTHEST: f32 = 6.0;
/// A controller this close to the floor draws where it is, wherever it
/// points.
const ON_THE_FLOOR: f32 = 0.12;
/// A corner was marked.
const MARKED: HapticEvent = HapticEvent { duration_secs: 0.04, frequency_hz: 0.0, amplitude: 0.6 };
/// The edge is complete.
const DONE: HapticEvent = HapticEvent { duration_secs: 0.12, frequency_hz: 0.0, amplitude: 0.7 };
/// The line crosses itself, or what was made can't be used.
const WRONG: HapticEvent = HapticEvent { duration_secs: 0.3, frequency_hz: 0.0, amplitude: 1.0 };

/// Who makes the edge, and what the runtime was told about it.
#[derive(Default)]
pub(super) struct Tracer {
    /// The hand that holds its trigger.
    hand: Option<u32>,
    /// When the user left the setup.
    left: Option<Instant>,
    /// The line that was sent, whether it was wrong, and when.
    sent: Option<(Vec<Vec2>, bool, Instant)>,
}

impl Tracer {
    /// The user has left a setup that isn't finished.
    pub(super) fn is_interrupted(&self) -> bool {
        self.left.is_some()
    }
}

/// The place on the floor (x and z) that a controller means.
fn on_the_floor(position: Vec3, ray: &Ray, floor: f32) -> Option<Vec2> {
    let above = position.y - floor;
    if above.abs() < ON_THE_FLOOR {
        return Some(Vec2::new(position.x, position.z));
    }
    let direction = ray.direction.normalize_or_zero();
    if ray.origin.y <= floor || direction.y > -0.05 {
        return None;
    }
    let far = (floor - ray.origin.y) / direction.y;
    let at = ray.origin + direction * far;
    (far <= FARTHEST).then_some(Vec2::new(at.x, at.z))
}

impl App {
    /// Start or stop measuring the floor.
    pub(super) fn measure_floor(&mut self, start: bool) {
        self.floor = start.then(|| floor::Measuring::new(Instant::now()));
        self.headset_floor = None;
        self.state.room.floor = if start { Floor::Measuring(0.0) } else { Floor::Idle };
        self.view.dirty = true;
    }

    /// The user leaves the page, or closes the dashboard: nothing is
    /// measured or drawn any more.  A setup that was begun is kept for a
    /// while: it may have been a long walk.
    pub(super) fn stop_room_work(&mut self) {
        self.measure_floor(false);
        self.take_line();
        let Some(wizard) = &self.state.room.wizard else { return };
        if !wizard.is_under_way() {
            (self.state.room.wizard, self.tracer) = (None, Tracer::default());
        } else if self.tracer.left.is_none() {
            (self.tracer.left, self.tracer.hand) = (Some(Instant::now()), None);
            // The PC goes on with it, and this page would only say so.
            if self.state.room.elsewhere.is_some() {
                return;
            }
            let text = "Nothing has changed yet. Open Room within ten minutes to go on where you were.";
            self.notices.add(icons::BOUNDING_BOX, Tone::Info, "Your play area isn't finished", text);
        }
    }

    /// Take the line off the floor.
    fn take_line(&mut self) {
        if self.tracer.sent.take().is_some() {
            self.worker.order(Order::RoomLine(Vec::new(), None, false));
        }
    }

    /// End the setup.
    fn end_setup(&mut self) {
        self.measure_floor(false);
        self.take_line();
        (self.state.room.wizard, self.state.room.pointed, self.tracer) = (None, None, Tracer::default());
    }

    /// Something was clicked in the setup.
    pub(super) fn set_up_room(&mut self, step: SetupStep) {
        self.view.dirty = true;
        let seen = self.state.room.seen;
        match step {
            SetupStep::Start { only_edge } => {
                self.start_setup(only_edge);
                return;
            }
            SetupStep::TakeOver => {
                self.claim.take_over(self.seconds());
                if self.state.room.wizard.as_ref().is_none_or(|wizard| wizard.stage() == Stage::Done) {
                    self.start_setup(false);
                }
                return;
            }
            _ => {}
        }
        let Some(wizard) = &mut self.state.room.wizard else { return };
        let before = wizard.stage();
        match step {
            SetupStep::Start { .. } | SetupStep::TakeOver => {}
            SetupStep::Next if before == Stage::Check => {
                let saved = self.state.room.setup.as_ref();
                if let Some(done) = saved.and_then(|saved| wizard.finish(saved)) {
                    let size = done.shape_text();
                    tracing::info!(kind = done.kind_name(), size, "the play area was set up");
                    self.change_room(|room| *room = done);
                    self.take_line();
                }
            }
            SetupStep::Next => _ = wizard.next(&seen),
            SetupStep::Back => _ = wizard.back(),
            SetupStep::End => self.end_setup(),
            SetupStep::Choose(kind) => wizard.choose(kind),
            SetupStep::Use(method) => wizard.use_method(method),
            SetupStep::Size(size) => wizard.set_size(size),
            SetupStep::Radius(radius) => wizard.set_radius(radius),
            SetupStep::MoveFloor(by) => wizard.nudge_floor(by),
            SetupStep::KeepFloor => _ = wizard.keep_floor(&seen),
            SetupStep::FloorAgain => {
                wizard.forget_floor();
                self.measure_floor(true);
            }
            SetupStep::HeadsetOnFloor => {
                self.measure_floor(false);
                self.headset_floor = Some(HeadsetFloor::new(self.seconds()));
                self.follow_headset_floor();
            }
            SetupStep::Free => wizard.free(),
            SetupStep::Undo => wizard.undo(),
            SetupStep::Clear => wizard.clear(),
            SetupStep::Front => {
                if let Some((_, yaw)) = seen.head {
                    wizard.turn_front(yaw);
                }
            }
        }
        // Measuring is over when its page is left or the floor is known.
        let measures = self.state.room.wizard.as_ref().is_some_and(|w| w.stage() == Stage::Floor && w.floor().is_none());
        if !measures && self.state.room.floor != Floor::Idle {
            self.measure_floor(false);
        }
    }

    /// Seconds since the start, as the shared parts of the setup count them.
    pub(super) fn seconds(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn start_setup(&mut self, only_edge: bool) {
        let room = &self.state.room;
        let Some(setup) = &room.setup else { return };
        let wizard = if only_edge { Wizard::edge_again(setup) } else { Wizard::new(setup) };
        let wizard = wizard.in_space(room.status.space.as_deref());
        self.end_setup();
        self.state.room.wizard = Some(wizard);
    }

    /// Tell the runtime while the room is set up here, and find out whether
    /// somebody does it on the PC.  A setup that was left doesn't count.
    pub(super) fn claim_room(&mut self) {
        let (now, holder) = (self.seconds(), self.state.room.status.set_up_by);
        let wizard = self.state.room.wizard.as_ref().filter(|_| self.state.page == Page::Room && self.view.open);
        if let Some(told) = self.claim.step(wizard, holder, now) {
            // An update of OpenVRX waits for it as long as the user can go on.
            let left = !told.under_way && self.tracer.is_interrupted();
            self.worker.order(Order::RoomSetup(told, left));
        }
        let elsewhere = self.claim.elsewhere(holder, now);
        // Also while the dashboard is closed.
        if let Some(wizard) = self.state.room.wizard.as_mut().filter(|_| elsewhere.is_some()) {
            wizard.give_way();
        }
        if elsewhere != self.state.room.elsewhere {
            tracing::info!(?elsewhere, "where the room is set up has changed");
            (self.state.room.elsewhere, self.view.dirty) = (elsewhere, true);
            if elsewhere.is_some() {
                self.measure_floor(false);
                self.take_line();
            }
        }
    }

    /// Keep the map of the room, the measuring of the floor and the setup
    /// going.
    pub(super) fn follow_room(&mut self, hands: &[HandState], pointing: &Pointing, now: Instant) {
        self.keep_setup(hands, now);
        self.follow_floor(hands, now);
        self.follow_headset_floor();
        self.follow_trigger(hands, pointing);
        self.send_line(now);
        if self.state.page != Page::Room || self.view.map.is_some_and(|last| now.duration_since(last) < MAP) {
            return;
        }
        self.view.map = Some(now);
        let from_above = |at: Vec3| Vec2::new(at.x, at.z);
        let tracked = || hands.iter().filter(|h| h.ray.is_some());
        let round = |height: f32| (height * 50.0).round() / 50.0;
        // The last place stays known, but nobody can stand there.
        let sees = self.link.device_pose(0).has(DEVICE_POSE_VALID);
        let room = &mut self.state.room;
        let before = (room.seen, std::mem::take(&mut room.hands), room.heights.clone());
        room.seen = Seen {
            headset: true,
            head: self.view.head.filter(|_| sees).map(|head| (head.translation(), heading_of(&head))),
            controllers_on: hands.len(),
            controllers: tracked().count(),
            tracking: room.seen.tracking,
        };
        room.hands = tracked().map(|h| from_above(h.pose.translation())).collect();
        room.heights = tracked().map(|h| round(h.pose.translation().y)).collect();
        if let Some(wizard) = &mut room.wizard {
            wizard.follow(&room.seen);
        }
        self.view.dirty |= before != (room.seen, room.hands.clone(), room.heights.clone());
    }

    /// Begin by itself while there is no play area, and end when the room
    /// has become another one.
    fn keep_setup(&mut self, hands: &[HandState], now: Instant) {
        let on_page = self.state.page == Page::Room && self.view.open;
        if self.tracer.left.is_some_and(|since| now.saturating_duration_since(since) > SETUP_KEPT) {
            self.end_setup();
        }
        let elsewhere = self.state.room.elsewhere.is_some();
        let (seconds, holder) = (self.seconds(), self.state.room.status.set_up_by);
        let (Some(setup), space) = (&self.state.room.setup, self.state.room.status.space.as_deref()) else { return };
        let Some(wizard) = &mut self.state.room.wizard else {
            if on_page && !elsewhere && needs_setup(Some(setup)) {
                self.set_up_room(SetupStep::Start { only_edge: false });
            }
            return;
        };
        let stage = wizard.stage();
        let lost = if stage == Stage::Done { needs_setup(Some(setup)) } else { !self.claim.fits(wizard, setup, space, holder, seconds) };
        if lost {
            let tell = wizard.is_under_way();
            self.end_setup();
            if tell {
                let text = "It was set up somewhere else, or belongs to other base stations. Begin again if you still want to.";
                self.notices.add(icons::BOUNDING_BOX, Tone::Warn, "The room has changed", text);
            }
            return;
        }
        if on_page {
            self.tracer.left = None;
            let waits = stage == Stage::Floor && wizard.floor().is_none() && self.state.room.floor == Floor::Idle;
            // It begins by itself as soon as there is something to lay down.
            if waits && !elsewhere && hands.iter().any(|h| h.ray.is_some()) {
                self.measure_floor(true);
            }
        }
    }

    fn follow_floor(&mut self, hands: &[HandState], now: Instant) {
        let Some(measuring) = &mut self.floor else { return };
        let head = self.view.head.map(|head| head.translation().y);
        self.view.dirty = true;
        match measuring.follow(hands, head, now) {
            FloorStep::Waiting(part) => self.state.room.floor = Floor::Measuring(part),
            FloorStep::Found(lying) => self.use_floor(lying),
            FloorStep::Ask(lying) => (self.floor, self.state.room.floor) = (None, Floor::Unsure(lying)),
            FloorStep::Failed(flaw) => {
                self.floor = None;
                self.state.room.floor = Floor::Failed(flaw.advice());
            }
        }
    }

    /// Look at the headset while it is laid on the floor.
    fn follow_headset_floor(&mut self) {
        let now = self.seconds();
        let sees = self.link.device_pose(0).has(DEVICE_POSE_VALID);
        let Some(search) = &mut self.headset_floor else { return };
        let step = search.follow(self.view.head.filter(|_| sees).map(|head| head.translation()), now);
        let floor = match step {
            HeadsetFloorStep::LayDown(left) => Floor::LayDown(left),
            HeadsetFloorStep::Waiting => Floor::Lies,
            HeadsetFloorStep::Found(height) => {
                self.use_headset_floor(height);
                return;
            }
            HeadsetFloorStep::Ask(height, question) => {
                self.headset_floor = None;
                Floor::UnsureHeadset(height, question)
            }
            HeadsetFloorStep::Failed(advice) => {
                self.headset_floor = None;
                Floor::Failed(advice)
            }
        };
        if floor != self.state.room.floor {
            (self.state.room.floor, self.view.dirty) = (floor, true);
        }
    }

    /// The floor is where the headset lay.
    fn use_headset_floor(&mut self, height: f32) {
        self.measure_floor(false);
        tracing::info!(height, "the floor was measured with the headset");
        if let Some(wizard) = &mut self.state.room.wizard {
            wizard.set_floor(height, CalibrationQuality::Rough);
        }
    }

    /// The user says that the controller, or the headset, they were asked
    /// about is on the floor.
    pub(super) fn confirm_floor(&mut self) {
        match self.state.room.floor {
            Floor::Unsure(lying) => self.use_floor(lying),
            Floor::UnsureHeadset(height, _) => self.use_headset_floor(height),
            _ => {}
        }
    }

    /// The floor is where this controller lies.
    fn use_floor(&mut self, lying: Lying) {
        self.measure_floor(false);
        let height = lying.place.y;
        tracing::info!(height, below_head = lying.below_head, "the floor was measured");
        if let Some(wizard) = &mut self.state.room.wizard {
            // It is saved along with the rest.
            wizard.set_floor(height, CalibrationQuality::Good);
            self.hands.vibrate(&self.link, lying.device, DONE);
            return;
        }
        self.state.problem = None;
        let user = self.view.head.map(|head| (head.translation(), heading_of(&head)));
        self.change_room(|room| room.set_floor(height, CalibrationQuality::Good, user));
        if self.state.problem.is_none() {
            self.notices.add(icons::RULER, Tone::Ok, "The floor is measured", &lying.result());
        }
    }

    /// Triggers that are pulled past the dashboard make the edge, or fix the
    /// one around the user.
    fn follow_trigger(&mut self, hands: &[HandState], pointing: &Pointing) {
        let on_page = self.state.page == Page::Room && self.view.open && self.state.room.elsewhere.is_none();
        let Some(wizard) = self.state.room.wizard.as_mut().filter(|_| on_page) else { return };
        let holds = |device: u32| hands.iter().any(|h| h.device == device && h.trigger);
        if self.tracer.hand.is_some_and(|device| !holds(device)) {
            self.tracer.hand = None;
            wizard.trigger(None, false);
            self.view.dirty = true;
        }
        let Some(floor) = wizard.floor().filter(|_| wizard.wants_trigger()) else {
            self.state.room.pointed = None;
            return;
        };
        // There it doesn't matter what they point at.
        let around = wizard.is_around_user();
        // A trigger that is pulled on a button is a click, not a line.
        let free = |device: u32| pointing.beams.iter().find(|b| b.device == device).is_none_or(|b| b.touch.is_none());
        let place = |hand: &HandState| {
            let beam = pointing.beams.iter().find(|b| b.device == hand.device).map(|b| b.ray);
            on_the_floor(hand.pose.translation(), &beam.or(hand.ray)?, floor)
        };
        let next = match self.tracer.hand {
            Some(device) => hands.iter().find(|h| h.device == device).map(|h| (h.device, place(h))),
            // It has to be let go once after a click on a button.
            None => hands.iter().filter(|h| h.trigger && free(h.device) && !pointing.held).find_map(|h| {
                let at = place(h);
                (around || at.is_some()).then_some((h.device, at))
            }),
        };
        let pointed = next.map_or_else(|| hands.iter().filter(|h| free(h.device)).find_map(place), |(_, at)| at);
        let pointed = pointed.filter(|_| !around);
        if pointed != self.state.room.pointed {
            (self.state.room.pointed, self.view.dirty) = (pointed, true);
        }
        let Some((device, at)) = next else {
            if !hands.iter().any(|h| h.trigger) {
                wizard.trigger(None, false);
            }
            return;
        };
        self.tracer.hand = Some(device);
        let step = wizard.trigger(at, true);
        let feel = match step {
            Step::Closed if wizard.has_edge() => Some(DONE),
            Step::Closed | Step::Crossed => Some(WRONG),
            Step::Grew if around || wizard.method() == Method::Corners => Some(MARKED),
            Step::Grew | Step::Nothing => None,
        };
        self.view.dirty |= step != Step::Nothing;
        if let Some(feel) = feel {
            self.hands.vibrate(&self.link, device, feel);
        }
    }

    /// Show on the floor what there is so far.
    fn send_line(&mut self, now: Instant) {
        let on_page = self.state.page == Page::Room && self.view.open && self.state.room.elsewhere.is_none();
        let Some(wizard) = self.state.room.wizard.as_ref().filter(|_| on_page) else { return };
        let line = wizard.outline(self.state.room.pointed);
        if line.is_empty() {
            self.take_line();
            return;
        }
        let wrong = wizard.is_wrong();
        let due = match &self.tracer.sent {
            Some((sent, was_wrong, at)) => now.duration_since(*at) >= if (sent, *was_wrong) == (&line, wrong) { REMIND } else { LINE },
            None => true,
        };
        if due {
            let places = line.iter().map(|at| at.to_array()).collect();
            self.tracer.sent = Some((line, wrong, now));
            self.worker.order(Order::RoomLine(places, wizard.floor(), wrong));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_means_the_place_on_the_floor_it_points_at() {
        let ray = |origin: Vec3, direction: Vec3| Ray { origin, direction };
        let hand = Vec3::new(1.0, 1.1, 0.0);
        let ahead = on_the_floor(hand, &ray(hand, Vec3::new(0.0, -1.0, -1.0)), 0.1).unwrap();
        assert!((ahead - Vec2::new(1.0, -1.0)).length() < 1e-5, "{ahead:?}");
        assert_eq!(on_the_floor(hand, &ray(hand, Vec3::NEG_Z), 0.1), None, "along the floor");
        assert_eq!(on_the_floor(hand, &ray(hand, Vec3::Y), 0.1), None);
        assert_eq!(on_the_floor(hand, &ray(hand, Vec3::new(0.0, -0.1, -1.0)), 0.1), None, "ten metres away");
        // Lying on it, the controller itself is the place.
        let low = Vec3::new(0.4, 0.13, 0.5);
        assert_eq!(on_the_floor(low, &ray(low, Vec3::Y), 0.1), Some(Vec2::new(0.4, 0.5)));
    }
}
