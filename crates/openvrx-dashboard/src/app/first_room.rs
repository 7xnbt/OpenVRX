//! The first start in the headset: while no play area is set up, the
//! dashboard opens on the room page whenever the headset is put on, and the
//! user can make a standing-only play area there.  When to ask is
//! [`openvrx_room_setup::Asking`]'s decision.

use std::sync::atomic::Ordering;

use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_ipc::session::AppRequest;
use openvrx_ipc::shared::RUNTIME_HEADSET_WORN;
use openvrx_room_setup::{Ask, CalibrationQuality};

use super::App;
use crate::placement::heading_of;
use crate::state::Page;

impl App {
    /// Show the room page if the play area is missing and it is time to ask.
    pub(super) fn ask_for_room(&mut self) {
        let Some(asking) = self.first_room.as_mut() else { return };
        let worn = self.link.block().flags.load(Ordering::Acquire) & RUNTIME_HEADSET_WORN != 0;
        match asking.step(self.state.room.setup.as_ref(), worn, self.view.open) {
            Ask::Nothing => {}
            Ask::Show => {
                tracing::info!("no play area is set up; showing the room page");
                self.show_page(Page::Room);
                if !self.view.open {
                    self.tell(AppRequest::ShowDashboard { visible: true, page: None });
                }
            }
            Ask::Closed => self.notices.add(
                icons::BOUNDING_BOX,
                Tone::Warn,
                "Your play area isn't set up",
                "Set it up on the Room page, or in Settings, Play Area on the PC. You are asked again when you put the headset on.",
            ),
        }
    }

    /// The floor was measured for a standing-only play area: a small square
    /// around where the user stands, its front where they look.
    pub(super) fn make_stationary(&mut self, floor: f32) {
        let Some(head) = self.view.head else {
            self.state.problem = Some("The headset isn't tracked at the moment, so nobody knows where you stand.".into());
            return;
        };
        let (center, yaw) = (head.translation(), heading_of(&head));
        tracing::info!(floor, "standing-only play area set up");
        self.state.room.parked = None;
        self.change_room(|room| {
            room.make_stationary(center, yaw, floor, CalibrationQuality::Good);
        });
    }
}
