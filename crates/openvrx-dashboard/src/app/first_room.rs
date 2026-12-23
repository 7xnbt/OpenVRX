//! The first start in the headset: while a headset that needs base stations
//! has no play area, the dashboard opens on the room page whenever it is put
//! on.  When to ask is [`openvrx_room_setup::Asking`]'s decision.

use std::sync::atomic::Ordering;

use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_ipc::session::AppRequest;
use openvrx_ipc::shared::RUNTIME_HEADSET_WORN;
use openvrx_room_setup::Ask;

use super::App;
use crate::state::Page;

impl App {
    /// Show the room page if the play area is missing and it is time to ask.
    pub(super) fn ask_for_room(&mut self) {
        let Some(asking) = self.first_room.as_mut() else { return };
        let now = self.start.elapsed().as_secs_f64();
        let worn = self.link.block().flags.load(Ordering::Acquire) & RUNTIME_HEADSET_WORN != 0;
        let elsewhere = self.claim.elsewhere(self.state.room.status.set_up_by, now).is_some();
        match asking.step(self.state.room.setup.as_ref(), self.state.room.seen.tracking, worn, self.view.open, elsewhere, now) {
            Ask::Nothing => {}
            Ask::Show => {
                tracing::info!("no play area is set up for these base stations; showing the room page");
                self.show_page(Page::Room);
                if !self.view.open {
                    self.tell(AppRequest::ShowDashboard { visible: true, page: None });
                }
            }
            // They were just told that it isn't finished, and how to go on.
            Ask::Closed if self.tracer.is_interrupted() => {}
            Ask::Closed => self.notices.add(
                icons::BOUNDING_BOX,
                Tone::Warn,
                "Your play area isn't set up",
                "Set it up on the Room page, or in Settings, Play Area on the PC. You are asked again when you put the headset on.",
            ),
        }
    }
}
