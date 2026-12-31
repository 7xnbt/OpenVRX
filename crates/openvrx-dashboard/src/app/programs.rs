//! Other programs' pages in the dashboard, and their overlays in the world.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use openvrx_client::RuntimeLink;
use openvrx_ipc::events;
use openvrx_ipc::session::{AppRequest, AppResponse, OverlayDetail, OverlayState};

use super::beams::DOT;
use super::App;
use crate::pointer::{Part, Pointing};
use crate::remote::{Message, RemoteMouse, Target};
use crate::state::Page;

/// The game gets its input back this long after the pointer left an overlay,
/// so that a trembling hand doesn't pull two triggers.
const LET_GO: Duration = Duration::from_millis(150);

/// What the dashboard knows about other programs' overlays.
#[derive(Default)]
pub(super) struct Programs {
    mouse: RemoteMouse,
    /// Overlays in the world that want the pointer.
    pub(super) targets: Vec<OverlayDetail>,
    /// How the pages and icons of others were placed.
    placed: BTreeMap<u32, OverlayState>,
    /// The game gets no input because of an overlay; and when the pointer was
    /// on one last.
    captured: bool,
    last_on: Option<Instant>,
}

/// Ask the runtime something that may fail without doing harm: the overlay
/// may have been removed a moment ago.
fn tell(link: &RuntimeLink, request: AppRequest) {
    if let Err(error) = link.tell(request) {
        tracing::debug!(%error, "the runtime refused");
    }
}

fn send(link: &RuntimeLink, messages: &[Message]) {
    for message in messages {
        tell(link, AppRequest::SendOverlayEvent { overlay: message.overlay, kind: message.kind, data: message.data });
    }
}

impl Programs {
    /// Whether there is something in the world to point at although the
    /// dashboard is closed.
    pub(super) fn wants_pointer(&self, open: bool) -> bool {
        !open && self.targets.iter().any(|t| t.input.always)
    }

    /// The session is gone, and everything that was placed with it.
    pub(super) fn forget(&mut self) {
        *self = Self::default();
    }

    /// Take the pointer off everything.
    pub(super) fn leave(&mut self, link: &RuntimeLink) {
        send(link, &self.mouse.follow(None, &Pointing::default()));
        self.capture(link, false);
        self.last_on = None;
    }

    fn capture(&mut self, link: &RuntimeLink, captured: bool) {
        if captured != self.captured {
            self.captured = captured;
            tell(link, AppRequest::CaptureInput { captured });
        }
    }

    /// Show a page or an icon of another program like this.
    pub(super) fn place(&mut self, link: &RuntimeLink, overlay: u32, state: OverlayState) {
        if self.placed.get(&overlay) != Some(&state) {
            tell(link, AppRequest::SetOverlay { overlay, state: state.clone() });
            self.placed.insert(overlay, state);
        }
    }

    /// Hide whatever isn't among these.
    pub(super) fn keep_only(&mut self, link: &RuntimeLink, shown: &[u32]) {
        let others: Vec<(u32, OverlayState)> =
            self.placed.iter().filter(|(o, s)| s.visible && !shown.contains(o)).map(|(o, s)| (*o, s.clone())).collect();
        for (overlay, state) in others {
            self.place(link, overlay, OverlayState { visible: false, ..state });
        }
    }
}

impl App {
    /// Ask the runtime a question.  `None` when it can't answer.
    pub(super) fn ask(&self, request: AppRequest) -> Option<AppResponse> {
        self.link.app(request).inspect_err(|error| tracing::debug!(%error, "the runtime doesn't tell")).ok()
    }

    pub(super) fn tell(&self, request: AppRequest) {
        tell(&self.link, request);
    }

    pub(super) fn read_pages(&mut self) {
        let Some(AppResponse::DashboardPages { pages }) = self.ask(AppRequest::GetDashboardPages) else { return };
        let there = |overlay: &u32| pages.iter().any(|p| p.overlay == *overlay || p.icon == Some(*overlay));
        self.programs.placed.retain(|overlay, _| there(overlay));
        self.state.others = pages;
        self.view.dirty = true;
    }

    pub(super) fn read_targets(&mut self) {
        if let Some(AppResponse::PointerTargets { overlays }) = self.ask(AppRequest::GetPointerTargets) {
            self.programs.targets = overlays;
        }
    }

    /// Pass the pointer on to the overlay it is on.
    pub(super) fn point_at_programs(&mut self, pointing: &Pointing) {
        let touch = pointing.touch;
        let target = touch.and_then(|touch| match (touch.part, self.state.page) {
            (Part::Page, Page::Other(_)) => {
                let page = self.state.other()?;
                Some(Target { overlay: page.overlay, scale: page.mouse_scale, input: page.input })
            }
            (Part::World(overlay), _) => {
                let detail = self.programs.targets.iter().find(|t| t.overlay == overlay)?;
                Some(Target { overlay, scale: detail.mouse_scale, input: detail.input })
            }
            _ => None,
        });
        if !self.view.open {
            let on = matches!(touch.map(|t| t.part), Some(Part::World(_)));
            if on {
                self.programs.last_on = Some(Instant::now());
            }
            // Before any button goes down, so that the game never sees it.
            let captured = on || self.programs.last_on.is_some_and(|t| t.elapsed() < LET_GO);
            self.programs.capture(&self.link, captured);
        }
        let messages = self.programs.mouse.follow(target.zip(touch.map(|t| t.hit.uv)), pointing);
        send(&self.link, &messages);
    }

    /// The user wants a page closed.  Only its program can do that.
    pub(super) fn close_page(&mut self, overlay: u32) {
        self.tell(AppRequest::SendOverlayEvent { overlay, kind: events::OVERLAY_CLOSED, data: [0; 8] });
    }

    /// How large the cursor is there.  `None` where a program shows its own.
    pub(super) fn cursor_on(&self, part: Part) -> Option<f32> {
        let own = match part {
            // Windows' mouse is in the picture of the desktop, but that comes
            // at the monitor's pace and later than the hand moves.
            Part::Desktop => return Some(DOT),
            Part::Page if self.state.page == Page::Desktop => return Some(DOT),
            Part::Page => self.state.other().is_some_and(|p| p.input.own_cursor),
            Part::World(overlay) => self.programs.targets.iter().any(|t| t.overlay == overlay && t.input.own_cursor),
            _ => false,
        };
        (!own).then_some(1.0)
    }
}
