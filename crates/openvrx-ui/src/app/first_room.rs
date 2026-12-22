//! The first start: the room setup opens by itself while there is no play
//! area, and keeps being asked for until there is one.  The decisions are
//! [`openvrx_room_setup::Asking`]'s; this opens the window and tells the user.

use openvrx_brand::theme::Tone;
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::{Ask, Asking};

use super::{AppAction, WindowKind};
use crate::model::{Model, Notice};

/// Asks for a play area.
pub(super) struct FirstRoom {
    /// `None` while nothing is asked (the screenshot tour).
    asking: Option<Asking>,
}

impl FirstRoom {
    /// `background`: OpenVRX was started at login, so the window waits for
    /// the headset.  `tour`: the screenshot tour runs, and nothing is asked.
    pub(super) fn new(background: bool, tour: bool) -> Self {
        Self { asking: (!tour).then(|| Asking::new(background)) }
    }

    /// Look at the runtime now.  `showing`: the room setup is on screen, in
    /// its window or in Settings.
    pub(super) fn step(&mut self, model: &Model, showing: bool) -> Option<AppAction> {
        let asking = self.asking.as_mut()?;
        let room = model.room.as_ref().filter(|_| model.connected());
        match asking.step(room, headset_connected(model), showing) {
            Ask::Nothing => None,
            Ask::Show => {
                tracing::info!("no play area is set up; opening the room setup");
                Some(AppAction::Open(WindowKind::RoomSetup))
            }
            Ask::Closed => Some(AppAction::Notify(Notice::new(
                Tone::Warn,
                "Your play area isn't set up",
                "Apps don't know where your floor and space are. Room setup opens again when the headset connects.",
            ))),
        }
    }
}

/// Whether the runtime has a headset that is switched on.
fn headset_connected(model: &Model) -> bool {
    model.devices.iter().any(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.connected)
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn the_room_setup_opens_while_the_runtime_has_no_play_area() {
        let mut model = Model::default();
        let mut first = FirstRoom::new(false, false);
        assert!(first.step(&model, false).is_none(), "nothing is known yet");
        model.room = Some(RoomSetup::default());
        assert!(first.step(&model, false).is_none(), "a room from a runtime that isn't connected doesn't count");
        model.conn = Conn::Connected;
        assert!(opens(first.step(&model, false)));
        assert!(first.step(&model, true).is_none());
        assert!(warns(first.step(&model, false)), "closed without a play area");
        model.devices.push(test_device(0, DeviceClass::HeadMountedDisplay));
        assert!(opens(first.step(&model, false)), "the headset came");
        model.room = Some(RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() });
        assert!(first.step(&model, true).is_none());
        assert!(first.step(&model, false).is_none(), "set up, then closed");
    }

    #[test]
    fn started_at_login_it_waits_for_the_headset_and_the_tour_never_asks() {
        let mut model = Model::default();
        (model.conn, model.room) = (Conn::Connected, Some(RoomSetup::default()));
        let mut first = FirstRoom::new(true, false);
        assert!(first.step(&model, false).is_none());
        model.devices.push(test_device(0, DeviceClass::HeadMountedDisplay));
        assert!(opens(first.step(&model, false)));
        let mut tour = FirstRoom::new(false, true);
        assert!(tour.step(&model, false).is_none());
    }
}
