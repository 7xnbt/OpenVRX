//! Setting up the room in the headset: the map, measuring the floor, and
//! drawing the boundary on the floor with a controller.

use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_core::components::HapticEvent;
use openvrx_room_setup::{size_text, CalibrationQuality, Drawing, FloorStep, Lying, Step};

use super::{floor, App};
use crate::geometry::Ray;
use crate::hands::HandState;
use crate::placement::heading_of;
use crate::pointer::Pointing;
use crate::state::{AfterFloor, DrawStep, Floor, Page};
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
/// A line that was interrupted is kept for this long.
const KEPT: Duration = Duration::from_secs(600);
/// The line is closed.
const DONE: HapticEvent = HapticEvent { duration_secs: 0.12, frequency_hz: 0.0, amplitude: 0.7 };
/// The line crosses itself, or can't be used.
const WRONG: HapticEvent = HapticEvent { duration_secs: 0.3, frequency_hz: 0.0, amplitude: 1.0 };

/// What the runtime was told about the line, and who draws it.
#[derive(Default)]
pub(super) struct Tracer {
    /// The hand that holds its trigger.
    hand: Option<u32>,
    /// Where the user looked in the beginning: the front.
    facing: f32,
    /// The floor, if it was measured for this line: it is saved along with
    /// the walls, so that nobody who gives up is left with half a room.
    floor: Option<f32>,
    /// The saved floor in the beginning.  Another one belongs to another
    /// tracking space, where the line would be anywhere.
    saved_floor: Option<f32>,
    /// When the line was interrupted.
    parked: Option<Instant>,
    /// Number of points and whether it was wrong, and when that was sent.
    sent: Option<(usize, bool, Instant)>,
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
    /// Start or stop measuring the floor, for something else or for itself.
    pub(super) fn measure_floor(&mut self, start: bool, then: Option<AfterFloor>) {
        self.floor = start.then(|| floor::Measuring::new(Instant::now()));
        self.state.room.floor = if start { Floor::Measuring(0.0) } else { Floor::Idle };
        self.state.room.after_floor = then.filter(|_| start);
        self.view.dirty = true;
    }

    /// The user leaves the page, or closes the dashboard: nothing is
    /// measured or drawn any more.  A line that was begun is kept for a
    /// while: it may have been a long walk.
    pub(super) fn stop_room_work(&mut self) {
        if self.floor.take().is_some() || matches!(self.state.room.floor, Floor::Unsure(_)) {
            self.state.room.floor = Floor::Idle;
            self.state.room.after_floor = None;
        }
        let Some(mut drawing) = self.take_line() else { return };
        if drawing.line().is_empty() {
            self.tracer = Tracer::default();
            return;
        }
        drawing.follow(None, false);
        self.state.room.parked = Some(drawing);
        (self.tracer.parked, self.tracer.hand, self.tracer.sent) = (Some(Instant::now()), None, None);
        let text = "Your play area hasn't changed. The line is kept for ten minutes: open Room to go on with it.";
        self.notices.add(icons::BOUNDING_BOX, Tone::Info, "The boundary isn't finished", text);
    }

    /// Take the line off the floor.
    fn take_line(&mut self) -> Option<Drawing> {
        let drawing = self.state.room.drawing.take()?;
        self.state.room.flaw = None;
        self.worker.order(Order::RoomLine(Vec::new(), None, false));
        self.view.dirty = true;
        Some(drawing)
    }

    fn stop_drawing(&mut self) {
        if self.take_line().is_some() {
            self.tracer = Tracer::default();
        }
    }

    /// Begin a line, on a floor that was just measured or on the saved one.
    fn begin_line(&mut self, floor: Option<f32>) {
        let Some(head) = self.view.head else {
            self.state.problem = Some("The headset isn't tracked at the moment. Look around until it is, and try again.".into());
            return;
        };
        let saved_floor = self.state.room.setup.as_ref().and_then(|setup| setup.floor_height);
        (self.state.room.drawing, self.state.room.flaw, self.state.room.parked) = (Some(Drawing::default()), None, None);
        self.tracer = Tracer { facing: heading_of(&head), floor, saved_floor, ..Tracer::default() };
    }

    /// Go on with a line that was interrupted.
    fn resume_line(&mut self) {
        let Some(drawing) = self.state.room.parked.take() else { return };
        let saved_floor = self.state.room.setup.as_ref().and_then(|setup| setup.floor_height);
        if saved_floor != self.tracer.saved_floor {
            self.tracer = Tracer::default();
            self.state.problem = Some("The room has changed since you began that line. Draw it again.".into());
            return;
        }
        self.measure_floor(false, None);
        self.tracer.parked = None;
        self.state.room.flaw = drawing.is_closed().then(|| drawing.finish().err()).flatten();
        self.state.room.drawing = Some(drawing);
    }

    /// Draw the boundary.
    pub(super) fn draw_room(&mut self, step: DrawStep) {
        self.view.dirty = true;
        match step {
            DrawStep::Start => {
                let Some(setup) = &self.state.room.setup else { return };
                if setup.floor_height.is_none() {
                    self.measure_floor(true, Some(AfterFloor::Draw));
                    return;
                }
                self.measure_floor(false, None);
                self.begin_line(None);
            }
            DrawStep::Resume => self.resume_line(),
            DrawStep::StandInstead => {
                let saved = self.state.room.setup.as_ref().and_then(|setup| setup.floor_height);
                if let Some(floor) = self.tracer.floor.or(saved) {
                    self.state.problem = None;
                    self.make_stationary(floor);
                    if self.state.problem.is_none() {
                        self.stop_drawing();
                    }
                }
            }
            DrawStep::Undo | DrawStep::Again => {
                self.state.room.flaw = None;
                if let Some(drawing) = &mut self.state.room.drawing {
                    if step == DrawStep::Undo {
                        drawing.undo();
                    } else {
                        drawing.clear();
                    }
                }
            }
            DrawStep::Finish => {
                self.finish_drawing();
            }
            DrawStep::Cancel => self.stop_drawing(),
        }
    }

    /// Use the line.  Returns false when that isn't possible.
    fn finish_drawing(&mut self) -> bool {
        let Some(drawing) = &self.state.room.drawing else { return false };
        let walls = match drawing.finish() {
            Ok(walls) => walls,
            Err(flaw) => {
                tracing::info!(?flaw, "the line that was drawn can't be used");
                self.state.room.flaw = Some(flaw);
                return false;
            }
        };
        let size = size_text(walls.play_area.size);
        tracing::info!(corners = walls.corners.len(), size, "the boundary was drawn");
        let more = if walls.is_roomy() { "" } else { " Some games for walking around ask for at least 2 × 1.5 m." };
        let (facing, floor) = (self.tracer.facing, self.tracer.floor);
        // The new room first, so that the old boundary never shows.
        self.change_room(|room| {
            room.floor_height = floor.or(room.floor_height);
            room.set_walls(walls, facing);
        });
        self.stop_drawing();
        self.notices.add(icons::BOUNDING_BOX, Tone::Ok, "Your play area is ready", &format!("The largest rectangle in it is {size}.{more}"));
        true
    }

    /// Keep the map of the room, the measuring of the floor and the drawing
    /// going.
    pub(super) fn follow_room(&mut self, hands: &[HandState], pointing: &Pointing, now: Instant) {
        self.follow_floor(hands, now);
        self.follow_drawing(hands, pointing, now);
        if self.tracer.parked.is_some_and(|since| now.saturating_duration_since(since) > KEPT) {
            (self.state.room.parked, self.tracer, self.view.dirty) = (None, Tracer::default(), true);
        }
        if self.state.page != Page::Room || self.view.map.is_some_and(|last| now.duration_since(last) < MAP) {
            return;
        }
        self.view.map = Some(now);
        let from_above = |at: Vec3| Vec2::new(at.x, at.z);
        let user = self.view.head.map(|head| (from_above(head.translation()), heading_of(&head)));
        let hands: Vec<Vec2> = hands.iter().filter(|h| h.ray.is_some()).map(|h| from_above(h.pose.translation())).collect();
        let eyes = self.view.head.map(|head| (head.translation().y * 20.0).round() / 20.0);
        if (user, &hands, eyes) != (self.state.room.user, &self.state.room.hands, self.state.room.eyes) {
            (self.state.room.user, self.state.room.hands, self.state.room.eyes, self.view.dirty) = (user, hands, eyes, true);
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
                self.state.room.after_floor = None;
                self.state.room.floor = Floor::Failed(flaw.advice());
            }
        }
    }

    /// The user says that the controller they were asked about is on the
    /// floor.
    pub(super) fn confirm_floor(&mut self) {
        if let Floor::Unsure(lying) = self.state.room.floor {
            self.use_floor(lying);
        }
    }

    /// The floor is where this controller lies.
    fn use_floor(&mut self, lying: Lying) {
        (self.floor, self.state.room.floor, self.view.dirty) = (None, Floor::Idle, true);
        let height = lying.place.y;
        self.state.problem = None;
        tracing::info!(height, below_head = lying.below_head, "the floor was measured");
        match self.state.room.after_floor.take() {
            Some(AfterFloor::StandingOnly) => self.make_stationary(height),
            Some(AfterFloor::Draw) => self.begin_line(Some(height)),
            None => {
                let user = self.view.head.map(|head| (head.translation(), heading_of(&head)));
                self.change_room(|room| room.set_floor(height, CalibrationQuality::Good, user));
                // A line that is kept is still on this floor.
                self.tracer.saved_floor = self.state.room.setup.as_ref().and_then(|setup| setup.floor_height);
            }
        }
        if self.state.problem.is_none() {
            self.notices.add(icons::RULER, Tone::Ok, "The floor is measured", &lying.result());
        }
    }

    fn follow_drawing(&mut self, hands: &[HandState], pointing: &Pointing, now: Instant) {
        if self.state.room.drawing.is_none() {
            return;
        }
        let saved = self.state.room.setup.as_ref().and_then(|setup| setup.floor_height);
        let Some(floor) = self.tracer.floor.or(saved).filter(|_| saved == self.tracer.saved_floor) else {
            // The room of another tracking space has come meanwhile.
            self.stop_drawing();
            self.notices.add(icons::BOUNDING_BOX, Tone::Warn, "The room has changed", "The line you were drawing doesn't fit it any more. Draw it again.");
            return;
        };
        let Some(drawing) = &mut self.state.room.drawing else { return };
        let holds = |device: u32| hands.iter().any(|h| h.device == device && h.trigger);
        if self.tracer.hand.is_some_and(|device| !holds(device)) {
            self.tracer.hand = None;
            drawing.follow(None, false);
            self.view.dirty = true;
        }
        // A trigger that is pulled on a button is a click, not a line.
        let free = |device: u32| pointing.beams.iter().find(|b| b.device == device).is_none_or(|b| b.touch.is_none());
        let place = |hand: &HandState| {
            let beam = pointing.beams.iter().find(|b| b.device == hand.device).map(|b| b.ray);
            on_the_floor(hand.pose.translation(), &beam.or(hand.ray)?, floor)
        };
        let next = match self.tracer.hand {
            Some(device) => hands.iter().find(|h| h.device == device).map(|h| (h.device, place(h))),
            // It has to be let go once after a click on "Draw".
            None => hands.iter().filter(|h| h.trigger && free(h.device) && !pointing.held).find_map(|h| Some((h.device, Some(place(h)?)))),
        };
        if let Some((device, at)) = next {
            self.tracer.hand = Some(device);
            match drawing.follow(at, true) {
                Step::Nothing => {}
                Step::Grew => {
                    self.state.room.flaw = None;
                    self.view.dirty = true;
                }
                Step::Crossed => {
                    self.view.dirty = true;
                    self.hands.vibrate(&self.link, device, WRONG);
                }
                Step::Closed => {
                    self.view.dirty = true;
                    let done = self.finish_drawing();
                    self.hands.vibrate(&self.link, device, if done { DONE } else { WRONG });
                }
            }
        }
        self.send_line(now);
    }

    /// Show the line on the floor.
    fn send_line(&mut self, now: Instant) {
        let Some(drawing) = &self.state.room.drawing else { return };
        let points = drawing.line().len();
        let wrong = drawing.crosses_itself() || self.state.room.flaw.is_some();
        let due = match self.tracer.sent {
            Some((sent, was_wrong, at)) => now.duration_since(at) >= if (sent, was_wrong) == (points, wrong) { REMIND } else { LINE },
            None => points > 0,
        };
        if due {
            self.tracer.sent = Some((points, wrong, now));
            let line = drawing.outline().iter().map(|at| at.to_array()).collect();
            self.worker.order(Order::RoomLine(line, self.tracer.floor, wrong));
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
