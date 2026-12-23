//! The first start: the room setup opens by itself while a headset that needs
//! base stations has no play area, and keeps being asked for until there is
//! one.  The decisions are [`openvrx_room_setup::Asking`]'s; this opens the
//! window and tells the user.

use openvrx_brand::theme::Tone;
use openvrx_room_setup::{headset_tracking, Ask, Asking, HeadsetTracking, SetupPlace};

use super::{AppAction, WindowKind};
use crate::model::{Model, Notice};

/// Asks for a play area.
pub(super) struct FirstRoom {
    /// `None` while nothing is asked (the screenshot tour).
    asking: Option<Asking>,
}

impl FirstRoom {
    /// `tour`: the screenshot tour runs, and nothing is asked.
    pub(super) fn new(tour: bool) -> Self {
        Self { asking: (!tour).then(Asking::default) }
    }

    /// Look at the runtime now.  `showing`: the room setup is on screen, in
    /// its window or in Settings.  `now` is in seconds.
    pub(super) fn step(&mut self, model: &Model, showing: bool, now: f64) -> Option<AppAction> {
        let asking = self.asking.as_mut()?;
        let room = model.room.as_ref().filter(|_| model.connected());
        let tracking = headset_tracking(&model.devices);
        let elsewhere = model.room_status.set_up_by == Some(SetupPlace::Headset);
        match asking.step(room, tracking, tracking != HeadsetTracking::Unknown, showing, elsewhere, now) {
            Ask::Nothing => None,
            Ask::Show => {
                tracing::info!("no play area is set up for these base stations; opening the room setup");
                Some(AppAction::Open(WindowKind::RoomSetup))
            }
            Ask::Closed => Some(AppAction::Notify(Notice::new(
                Tone::Warn,
                "Your play area isn't set up",
                "Games don't know where your floor is and how much room you have. Room setup opens again when the headset connects.",
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::device::DeviceClass;
    use openvrx_room_setup::RoomSetup;

    use super::*;
    use crate::backend::Conn;
    use crate::model::test_device;

    fn opens(action: Option<AppAction>) -> bool {
        matches!(action, Some(AppAction::Open(WindowKind::RoomSetup)))
    }

    fn warns(action: Option<AppAction>) -> bool {
        matches!(action, Some(AppAction::Notify(notice)) if notice.tone == Tone::Warn)
    }

    /// Connected, with a headset that is tracked like this and no play area.
    fn model(tracking: &str) -> Model {
        let mut headset = test_device(0, DeviceClass::HeadMountedDisplay);
        headset.descriptor.tracking_system = tracking.into();
        let mut model = Model::default();
        (model.conn, model.room, model.devices) = (Conn::Connected, Some(RoomSetup::default()), vec![headset]);
        model
    }

    #[test]
    fn the_room_setup_opens_for_base_stations_without_a_play_area() {
        let mut model = model("lighthouse");
        let mut first = FirstRoom::new(false);
        model.conn = Conn::Connecting;
        assert!(first.step(&model, false, 0.0).is_none() && first.step(&model, false, 60.0).is_none(), "a room from before doesn't count");
        model.conn = Conn::Connected;
        assert!(first.step(&model, false, 100.0).is_none(), "the headset may still be coming");
        assert!(opens(first.step(&model, false, 110.0)));
        assert!(first.step(&model, true, 111.0).is_none());
        assert!(warns(first.step(&model, false, 112.0)), "closed without a play area");
        let headset = model.devices.pop().unwrap();
        assert!(first.step(&model, false, 120.0).is_none());
        model.devices.push(headset);
        assert!(first.step(&model, false, 121.0).is_none());
        assert!(opens(first.step(&model, false, 130.0)), "the headset came back");
        first.step(&model, true, 131.0);
        model.room = Some(RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() });
        assert!(first.step(&model, true, 132.0).is_none());
        assert!(first.step(&model, false, 133.0).is_none(), "set up, then closed");
    }

    #[test]
    fn nobody_is_asked_while_it_is_set_up_in_the_headset() {
        let (mut model, mut first) = (model("lighthouse"), FirstRoom::new(false));
        model.room_status.set_up_by = Some(SetupPlace::Headset);
        assert!((0..60).all(|i| first.step(&model, false, f64::from(i)).is_none()));
        model.room_status.set_up_by = None;
        assert!((60..70).any(|i| opens(first.step(&model, false, f64::from(i)))), "they have given up there");
    }

    #[test]
    fn nobody_else_is_asked() {
        for tracking in ["oculus", "vrlink", "holographic", ""] {
            let (model, mut first) = (model(tracking), FirstRoom::new(false));
            assert!((0..100).all(|i| first.step(&model, (40..60).contains(&i), f64::from(i)).is_none()), "{tracking}");
        }
        let mut nothing = model("lighthouse");
        nothing.devices.clear();
        let mut first = FirstRoom::new(false);
        assert!((0..100).all(|i| first.step(&nothing, false, f64::from(i)).is_none()), "no headset, nothing to ask");
        let (model, mut tour) = (model("lighthouse"), FirstRoom::new(true));
        assert!((0..100).all(|i| tour.step(&model, false, f64::from(i)).is_none()));
    }
}
