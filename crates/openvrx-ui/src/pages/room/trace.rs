//! The controllers while the edge of the space is made: whose trigger is
//! held and where it is, and the line that people see in the headset
//! meanwhile.

use glam::Vec2;
use openvrx_core::device::{DeviceClass, DeviceSnapshot};
use openvrx_room_setup::{Seen, Wizard};

use crate::backend::Command;
use crate::pages::PageCtx;

/// How often the line is sent to the headset, and how often again when
/// nothing changed (the runtime forgets it otherwise), in seconds.
const SEND: f64 = 0.1;
const REMIND: f64 = 3.0;

/// Who draws, and what the headset was told.
#[derive(Default)]
pub struct Trace {
    /// The controller whose trigger is held.
    hand: Option<u32>,
    /// The place it means.
    at: Option<Vec2>,
    /// The triggers belong to the dashboard in the headset, also the one
    /// that closes it, until it was let go.
    theirs: bool,
    /// The line that was sent, whether it was wrong, and when.
    sent: Option<(Vec<Vec2>, bool, f64)>,
}

impl Trace {
    /// The place on the floor that a controller means at the moment.
    pub fn pointed(&self) -> Option<Vec2> {
        self.at
    }

    /// A line of this page is on the floor in the headset.
    pub fn is_shown(&self) -> bool {
        self.sent.is_some()
    }

    /// Follow the controllers.  Their triggers don't count while the
    /// `dashboard` is open in the headset.
    fn follow(&mut self, wizard: &mut Wizard, devices: &[DeviceSnapshot], dashboard: bool) {
        let hands = || devices.iter().filter(|d| d.descriptor.class == DeviceClass::Controller && d.connected);
        let place = |d: &DeviceSnapshot| d.pose.result.is_valid().then(|| Vec2::new(d.pose.position.x, d.pose.position.z));
        self.theirs = dashboard || (self.theirs && hands().any(pulled));
        let pulled = |d: &DeviceSnapshot| !self.theirs && pulled(d);
        let held = self.hand.and_then(|id| hands().find(|d| d.descriptor.id.0 == id && pulled(d)));
        let Some(hand) = held.or_else(|| hands().find(|d| pulled(d) && d.pose.result.is_valid())) else {
            // The one that was used last shows where the next corner goes.
            let last = hands().filter(|d| place(d).is_some()).min_by_key(|d| self.hand != Some(d.descriptor.id.0));
            self.at = last.and_then(place);
            wizard.trigger(self.at, false);
            return;
        };
        if self.hand != Some(hand.descriptor.id.0) {
            // Another hand begins a part of its own.
            if self.hand.is_some() {
                wizard.trigger(None, false);
            }
            self.hand = Some(hand.descriptor.id.0);
        }
        self.at = place(hand).or(self.at);
        wizard.trigger(place(hand), true);
    }
}

fn pulled(device: &DeviceSnapshot) -> bool {
    let input = &device.input;
    input.axes.get("trigger").is_some_and(|v| *v > 0.5) || input.buttons.get("trigger").is_some_and(|v| *v)
}

/// Tell the runtime while the room is set up here.
fn claim(ctx: &mut PageCtx<'_>) {
    let (holder, now) = (ctx.model.room_status.set_up_by, ctx.now);
    let state = &mut ctx.state.room;
    if let Some(told) = state.claim.step(state.wizard.as_ref(), holder, now) {
        ctx.send(Command::SetUpRoom(told));
    }
}

/// Take the line off the floor.
pub fn stop(ctx: &mut PageCtx<'_>) {
    if std::mem::take(&mut ctx.state.room.trace).is_shown() {
        ctx.send(Command::DrawRoom(Vec::new(), None, false));
    }
}

/// Keep the setup up to date with the headset and the controllers, and show
/// in the headset what it has so far.
pub fn update(ctx: &mut PageCtx<'_>, seen: &Seen) {
    claim(ctx);
    if super::elsewhere(ctx).is_some() {
        stop(ctx);
        return;
    }
    let dashboard = ctx.model.live.dashboard;
    let state = &mut ctx.state.room;
    let Some(wizard) = &mut state.wizard else {
        stop(ctx);
        return;
    };
    wizard.follow(seen);
    state.trace.follow(wizard, &ctx.model.devices, dashboard);
    let line = wizard.outline(state.trace.at);
    if line.is_empty() {
        stop(ctx);
        return;
    }
    let (wrong, floor, now) = (wizard.is_wrong(), wizard.floor(), ctx.now);
    let due = match &state.trace.sent {
        Some((sent, was_wrong, at)) => now - at >= if (sent, *was_wrong) == (&line, wrong) { REMIND } else { SEND },
        None => true,
    };
    if due {
        let places = line.iter().map(|at| at.to_array()).collect();
        state.trace.sent = Some((line, wrong, now));
        ctx.send(Command::DrawRoom(places, floor, wrong));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_device;
    use glam::Vec3;
    use openvrx_core::pose::{Pose, TrackingResult};
    use openvrx_room_setup::{CalibrationQuality, Method, RoomSetup, SpaceKind};

    fn hand(id: u32, at: (f32, f32), trigger: f32) -> DeviceSnapshot {
        let mut device = test_device(id, DeviceClass::Controller);
        device.pose = Pose { position: Vec3::new(at.0, 0.8, at.1), ..Pose::identity_valid() };
        device.input.axes.insert("trigger".into(), trigger);
        device
    }

    /// On the page of the area, with the trigger of the click on "Next"
    /// let go.
    fn drawing() -> (Wizard, Trace) {
        let mut room = RoomSetup::default();
        room.set_floor(0.0, CalibrationQuality::Good, None);
        let mut wizard = Wizard::edge_again(&room);
        wizard.choose(SpaceKind::RoomScale);
        wizard.use_method(Method::Draw);
        (wizard, Trace::default())
    }

    #[test]
    fn any_controller_draws_and_the_line_closes() {
        let (mut wizard, mut trace) = drawing();
        let walk = |trace: &mut Trace, wizard: &mut Wizard, id: u32, from: (f32, f32), to: (f32, f32)| {
            for i in 0..=40 {
                let at = Vec2::from(from).lerp(to.into(), i as f32 / 40.0);
                trace.follow(wizard, &[hand(3 - id, (9.0, 9.0), 0.0), hand(id, at.into(), 1.0)], false);
            }
        };
        walk(&mut trace, &mut wizard, 1, (0.0, 0.0), (3.0, 0.0));
        walk(&mut trace, &mut wizard, 1, (3.0, 0.0), (3.0, 2.0));
        assert_eq!(trace.hand, Some(1));
        trace.follow(&mut wizard, &[hand(1, (3.0, 2.0), 0.0)], false);
        assert!(!wizard.drawing().is_growing());
        // The other hand goes on.
        walk(&mut trace, &mut wizard, 2, (3.0, 2.0), (0.0, 2.0));
        assert!(!wizard.has_edge());
        walk(&mut trace, &mut wizard, 2, (0.0, 2.0), (0.0, 0.0));
        assert!(wizard.has_edge() && !wizard.is_wrong());
        let size = wizard.preview().play_area_size;
        assert!((size.x * size.y - 6.0).abs() < 0.3, "{size:?}");
    }

    #[test]
    fn triggers_mean_nothing_while_they_belong_to_the_dashboard() {
        let (mut wizard, mut trace) = drawing();
        let pull = |trace: &mut Trace, wizard: &mut Wizard, trigger: f32, dashboard: bool| {
            for i in 0..5 {
                trace.follow(wizard, &[hand(1, (i as f32 * 0.2, 0.0), trigger)], dashboard);
            }
        };
        pull(&mut trace, &mut wizard, 0.0, true);
        pull(&mut trace, &mut wizard, 1.0, true);
        // The click that closed the dashboard is still held.
        pull(&mut trace, &mut wizard, 1.0, false);
        assert!(wizard.drawing().line().is_empty());
        pull(&mut trace, &mut wizard, 0.0, false);
        pull(&mut trace, &mut wizard, 1.0, false);
        assert!(!wizard.drawing().line().is_empty());
    }

    #[test]
    fn a_controller_that_is_lost_for_a_moment_leaves_no_mark() {
        let (mut wizard, mut trace) = drawing();
        trace.follow(&mut wizard, &[], false);
        trace.follow(&mut wizard, &[hand(1, (0.0, 0.0), 1.0)], false);
        let mut lost = hand(1, (50.0, 0.0), 1.0);
        lost.pose.result = TrackingResult::Lost;
        trace.follow(&mut wizard, &[lost], false);
        assert_eq!(trace.pointed(), Some(Vec2::ZERO));
        trace.follow(&mut wizard, &[hand(1, (0.2, 0.0), 1.0)], false);
        assert_eq!(wizard.drawing().line(), [Vec2::ZERO, Vec2::new(0.2, 0.0)]);
    }
}
