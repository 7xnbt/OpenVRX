//! Drawing the boundary by walking along it with a controller.

use egui::{vec2, RichText, Ui};
use glam::Vec2;
use openvrx_brand::icons;
use openvrx_brand::theme::{palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::{DeviceClass, DeviceSnapshot};
use openvrx_room_setup::{size_text, CalibrationQuality, Drawing, Flaw, RoomSetup, Step};

use super::{change_now, head};
use crate::backend::Command;
use crate::pages::PageCtx;

/// How often the line is sent to the headset, and how often again when
/// nothing changed (the runtime forgets it otherwise), in seconds.
const SEND: f64 = 0.1;
const REMIND: f64 = 3.0;

/// The boundary while it is being drawn.
pub struct Trace {
    drawing: Drawing,
    /// The controller whose trigger is held.
    hand: Option<u32>,
    /// Where the headset looked in the beginning: the front.
    facing: f32,
    /// The floor, if it was measured for this line: it is saved along with
    /// the walls, so that nobody who gives up is left with half a room.
    floor: Option<f32>,
    /// Why the line can't be used.
    flaw: Option<Flaw>,
    /// Triggers count once all of them were let go.
    ready: bool,
    /// Number of points, whether it was wrong, and when that was sent.
    sent: Option<(usize, bool, f64)>,
}

impl Trace {
    fn new(facing: f32, floor: Option<f32>) -> Self {
        Self { drawing: Drawing::default(), hand: None, facing, floor, flaw: None, ready: false, sent: None }
    }

    /// The line so far.
    pub fn line(&self) -> &[Vec2] {
        self.drawing.line()
    }

    /// The floor that was measured for it.
    pub fn floor(&self) -> Option<f32> {
        self.floor
    }

    /// The controller that draws.
    pub fn device(&self) -> Option<u32> {
        self.hand
    }

    fn is_wrong(&self) -> bool {
        self.flaw.is_some() || self.drawing.crosses_itself()
    }

    /// Follow the controllers.
    fn follow(&mut self, devices: &[DeviceSnapshot]) -> Step {
        let hands = || devices.iter().filter(|d| d.descriptor.class == DeviceClass::Controller && d.connected);
        if !self.ready {
            self.ready = !hands().any(pulled);
            return Step::Nothing;
        }
        let held = self.hand.and_then(|id| hands().find(|d| d.descriptor.id.0 == id && pulled(d)));
        let Some(hand) = held.or_else(|| hands().find(|d| pulled(d) && d.pose.result.is_valid())) else {
            self.hand = None;
            return self.drawing.follow(None, false);
        };
        if self.hand != Some(hand.descriptor.id.0) {
            // Another hand begins a part of its own.
            self.drawing.follow(None, false);
            self.hand = Some(hand.descriptor.id.0);
        }
        let at = hand.pose.result.is_valid().then(|| Vec2::new(hand.pose.position.x, hand.pose.position.z));
        self.drawing.follow(at, true)
    }
}

fn pulled(device: &DeviceSnapshot) -> bool {
    let input = &device.input;
    input.axes.get("trigger").is_some_and(|v| *v > 0.5) || input.buttons.get("trigger").is_some_and(|v| *v)
}

/// Begin, on a floor that was just measured or on the room's.  The front will
/// be where the headset looks.
pub fn start(ctx: &mut PageCtx<'_>, room: &RoomSetup, floor: Option<f32>) {
    let facing = head(ctx).map_or(room.play_area_yaw, |(_, yaw)| yaw);
    ctx.state.room.trace = Some(Trace::new(facing, floor));
}

/// Give it up.
pub fn stop(ctx: &mut PageCtx<'_>) {
    if ctx.state.room.trace.take().is_some_and(|trace| trace.sent.is_some()) {
        ctx.send(Command::DrawRoom(Vec::new(), None, false));
    }
}

/// Keep it going, and use the line once it is closed.
pub fn update(ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let Some(trace) = ctx.state.room.trace.as_mut() else { return };
    let step = trace.follow(&ctx.model.devices);
    if step == Step::Grew {
        trace.flaw = None;
    }
    if step == Step::Closed {
        finish(ctx, room);
    }
    let now = ctx.now;
    let Some(trace) = ctx.state.room.trace.as_mut() else { return };
    let (points, wrong) = (trace.line().len(), trace.is_wrong());
    let due = match trace.sent {
        Some((sent, was_wrong, at)) => now - at >= if (sent, was_wrong) == (points, wrong) { REMIND } else { SEND },
        None => points > 0,
    };
    if due {
        trace.sent = Some((points, wrong, now));
        let line = trace.drawing.outline().iter().map(|at| at.to_array()).collect();
        let floor = trace.floor;
        ctx.send(Command::DrawRoom(line, floor, wrong));
    }
}

fn finish(ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let Some(trace) = ctx.state.room.trace.as_mut() else { return };
    match trace.drawing.finish() {
        Ok(walls) => {
            let size = size_text(walls.play_area.size);
            let more = if walls.is_roomy() { "" } else { " Some games for walking around ask for at least 2 × 1.5 m." };
            let (facing, floor) = (trace.facing, trace.floor);
            let sent = change_now(ctx, room, |room| {
                room.floor_height = floor.or(room.floor_height);
                room.set_walls(walls.clone(), facing);
            });
            if sent {
                ctx.state.room.news = Some(("Your play area is ready".into(), format!("The largest rectangle in it is {size}.{more}")));
            }
            stop(ctx);
        }
        Err(flaw) => trace.flaw = Some(flaw),
    }
}

/// Forget the line, and make a small area around the headset.
fn stand_instead(ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let floor = ctx.state.room.trace.as_ref().and_then(Trace::floor).or(room.floor_height);
    let (Some((place, yaw)), Some(floor)) = (head(ctx), floor) else { return };
    let sent = change_now(ctx, room, |room| {
        room.make_stationary(place, yaw, floor, CalibrationQuality::Good);
    });
    if sent {
        stop(ctx);
    }
}

/// What to do now, and the buttons for it.
pub fn steps(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let Some(trace) = &ctx.state.room.trace else { return };
    let begun = !trace.line().is_empty();
    let crossed = Flaw::CrossesItself.advice();
    let flaw = trace.flaw.map(|flaw| trace.drawing.advice(flaw));
    let too_small = matches!(trace.flaw, Some(Flaw::TooSmall(_)));
    let (tone, text) = match &flaw {
        Some(flaw) => (Tone::Bad, flaw.as_str()),
        None if trace.drawing.crosses_itself() => (Tone::Bad, crossed.as_str()),
        None if trace.hand.is_some() => (Tone::Info, "Go on until you are back where you began. Let go of the trigger to pause."),
        None if begun => (Tone::Info, "Hold the trigger again to go on from the end of the line, or finish: a straight line closes it."),
        None => (Tone::Info, "Hold the trigger of a controller and walk once along the edge of your space. The line follows the controller."),
    };
    let icon = if tone == Tone::Bad { icons::WARNING_CIRCLE } else { icons::HAND_POINTING };
    widgets::callout(ui, icon, tone, text);
    ui.add_space(6.0);
    let can_finish = trace.drawing.can_finish() && !trace.drawing.crosses_itself() && !too_small;
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(can_finish, Btn::primary("Finish").icon(icons::CHECK).small()).clicked() {
            finish(ctx, room);
        }
        if ui.add_enabled(begun, Btn::secondary("Undo").small()).on_hover_text("Take back a crossing, or the part you drew last").clicked() {
            if let Some(trace) = &mut ctx.state.room.trace {
                trace.drawing.undo();
                trace.flaw = None;
            }
        }
        if ui.add_enabled(begun, Btn::ghost("Start again").small()).clicked() {
            if let Some(trace) = &mut ctx.state.room.trace {
                trace.drawing.clear();
                trace.flaw = None;
            }
        }
        if too_small {
            let r = ui.add_enabled(head(ctx).is_some(), Btn::secondary("Standing only").small());
            if r.on_hover_text("A small area around the headset instead").on_disabled_hover_text("Needs a tracked headset.").clicked() {
                stand_instead(ctx, room);
            }
        }
        if ui.add(Btn::ghost("Cancel").small()).clicked() {
            stop(ctx);
        }
    });
    let length: f32 = ctx.state.room.trace.as_ref().map_or(0.0, |t| t.line().windows(2).map(|w| w[0].distance(w[1])).sum());
    ui.allocate_space(vec2(0.0, 2.0));
    ui.label(RichText::new(format!("{length:.1} m drawn")).color(palette().text_dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_device;
    use glam::Vec3;

    fn hand(id: u32, at: (f32, f32), trigger: f32) -> DeviceSnapshot {
        let mut device = test_device(id, DeviceClass::Controller);
        device.pose = openvrx_core::pose::Pose { position: Vec3::new(at.0, 0.8, at.1), ..openvrx_core::pose::Pose::identity_valid() };
        device.input.axes.insert("trigger".into(), trigger);
        device
    }

    #[test]
    fn any_controller_draws_and_the_line_closes() {
        let mut trace = Trace::new(0.0, None);
        let mut last = Step::Nothing;
        let mut walk = |trace: &mut Trace, id: u32, from: (f32, f32), to: (f32, f32)| {
            for i in 0..=40 {
                let at = Vec2::from(from).lerp(to.into(), i as f32 / 40.0);
                let other = hand(3 - id, (9.0, 9.0), 0.0);
                match trace.follow(&[other, hand(id, at.into(), 1.0)]) {
                    Step::Nothing | Step::Grew => {}
                    step => last = step,
                }
            }
            last
        };
        // The trigger that is still held from before draws nothing.
        assert_eq!(trace.follow(&[hand(1, (0.0, 0.0), 1.0)]), Step::Nothing);
        assert!(trace.line().is_empty());
        trace.follow(&[hand(1, (0.0, 0.0), 0.0)]);
        walk(&mut trace, 1, (0.0, 0.0), (3.0, 0.0));
        walk(&mut trace, 1, (3.0, 0.0), (3.0, 2.0));
        assert_eq!(trace.device(), Some(1));
        trace.follow(&[hand(1, (3.0, 2.0), 0.0)]);
        assert_eq!(trace.device(), None);
        // The other hand goes on.
        walk(&mut trace, 2, (3.0, 2.0), (0.0, 2.0));
        assert_eq!(walk(&mut trace, 2, (0.0, 2.0), (0.0, 0.0)), Step::Closed);
        let walls = trace.drawing.finish().unwrap();
        assert!((walls.play_area.area() - 6.0).abs() < 0.3, "{walls:?}");
        assert!(!trace.is_wrong());
    }

    #[test]
    fn a_controller_that_is_lost_for_a_moment_leaves_no_mark() {
        let mut trace = Trace::new(0.0, None);
        trace.follow(&[]);
        trace.follow(&[hand(1, (0.0, 0.0), 1.0)]);
        let mut lost = hand(1, (50.0, 0.0), 1.0);
        lost.pose.result = openvrx_core::pose::TrackingResult::Lost;
        trace.follow(&[lost]);
        trace.follow(&[hand(1, (0.2, 0.0), 1.0)]);
        assert_eq!(trace.line(), [Vec2::ZERO, Vec2::new(0.2, 0.0)]);
    }
}
