//! The desktop in the room while the dashboard is closed: what the hands may
//! do with it, and what the game doesn't get of them meanwhile.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use glam::Vec2;
use openvrx_ipc::session::AppRequest;

use super::frame::{Scene, CLICK, TICK};
use super::{typing, App};
use crate::direct::{Aim, Direct};
use crate::hands::{read, HandState};
use crate::pointer::Part;
use crate::taking::{Taking, Wanted};

/// A trigger that is pulled less than this isn't pulled.
const LOOSE: f32 = 0.2;
/// The runtime is told again after this time when it hasn't done what it was
/// told.
const AGAIN: Duration = Duration::from_millis(500);

/// Who uses the desktop, and what that takes.
#[derive(Default)]
pub(super) struct DirectUse {
    pub(super) who: Direct,
    taking: Taking,
    /// The hands that hold something down which the game doesn't get.
    holding: Vec<u32>,
    /// What the runtime was told to keep from the game, and when.
    told: Option<(Vec<(u32, u64)>, Instant)>,
}

impl App {
    /// It belongs to the desktop away from the dashboard.  So does the
    /// keyboard while it types into Windows.
    pub(super) fn is_of_desktop(&self, part: Part) -> bool {
        matches!(part, Part::Desktop | Part::Strip | Part::Corner) || part == Part::Keyboard && self.typing == typing::For::Desktop
    }

    /// The hand that carries the desktop doesn't point at it.
    pub(super) fn carries(&self, device: u32, part: Part) -> bool {
        self.pc.on_hand.is_some_and(|on| on.device == device) && matches!(part, Part::Desktop | Part::Strip)
    }

    /// Whether a part is there for the pointer of a hand.  While the dashboard
    /// is closed the desktop only is for hands that take part.
    pub(super) fn may_use(&self, device: u32, part: Part) -> bool {
        self.view.open || !self.is_of_desktop(part) || self.direct.who.takes_part(device)
    }

    /// There is something that the game doesn't get, or won't soon.
    pub(super) fn holds_inputs(&self) -> bool {
        !self.direct.taking.is_empty() || self.direct.told.is_some()
    }

    /// See what the hands do with the desktop while the dashboard is closed.
    /// Of `states` only what is meant for the dashboard is left.
    pub(super) fn use_directly(&mut self, scene: &Scene, states: &mut [HandState], seconds: f32) {
        if self.view.open {
            return;
        }
        if scene.places.surface(Part::Desktop).is_none() && self.direct.who.stop() {
            self.leave_desktop();
        }
        let aims: Vec<Aim> = states
            .iter()
            .filter_map(|state| {
                let ray = state.ray?;
                let on = self.touch(scene, state.device, &ray, None).map(|touch| touch.part);
                Some(Aim {
                    device: state.device,
                    direction: ray.direction,
                    on: on.filter(|part| self.is_of_desktop(*part)),
                    pulled: state.trigger,
                    loose: !state.trigger && state.squeeze < LOOSE,
                    held: self.direct.holding.contains(&state.device),
                })
            })
            .collect();
        let outcome = self.direct.who.update(&aims, seconds, self.look.appearance().reduce_motion);
        for device in outcome.ready {
            self.hands.vibrate(&self.link, device, TICK);
        }
        if let Some(device) = outcome.selected {
            tracing::debug!(device, "the desktop is used without the dashboard");
            self.pointer.lead_with(device);
            self.hands.vibrate(&self.link, device, CLICK);
        }
        if outcome.ended {
            self.leave_desktop();
        }
        self.direct.holding.clear();
        self.direct.taking.keep_only(|device| states.iter().any(|state| state.device == device));
        for state in states {
            self.keep_from_game(state);
        }
        self.tell_taken();
    }

    /// Take from the game what is needed of a hand, and leave in its state
    /// only what is the dashboard's.
    fn keep_from_game(&mut self, state: &mut HandState) {
        let (wanted, uses) = (self.direct.who.wants(state.device), self.direct.who.uses(state.device));
        if wanted == Wanted::Nothing && self.direct.taking.is_empty() {
            return;
        }
        let Some(detail) = self.link.device(state.device) else { return };
        let block = &self.link.block().devices[state.device as usize];
        let ours = self.direct.taking.update(state.device, &detail, &|component| read(block, Some(component)), wanted);
        if ours.held {
            self.direct.holding.push(state.device);
        }
        if wanted == Wanted::Nothing && !ours.any {
            return;
        }
        state.trigger &= uses && ours.trigger;
        if !(uses && ours.trigger) {
            state.squeeze = 0.0;
        }
        state.secondary &= uses && ours.secondary;
        if !(uses && ours.stick) {
            state.stick = Vec2::ZERO;
        }
        state.pad = state.pad.filter(|_| uses && ours.pad);
    }

    /// Have the runtime keep exactly that from the game.
    fn tell_taken(&mut self) {
        let taken = self.direct.taking.taken();
        let is_kept = |(device, bits): &(u32, u64)| self.link.block().devices[*device as usize].taken.load(Ordering::Acquire) == *bits;
        let is_known = match &self.direct.told {
            Some((told, when)) => *told == taken && (taken.iter().all(is_kept) || when.elapsed() < AGAIN),
            None => taken.is_empty(),
        };
        if !is_known {
            self.tell(AppRequest::TakeInputs { taken: taken.clone() });
            self.direct.told = (!taken.is_empty()).then(|| (taken, Instant::now()));
        }
    }

    /// Nobody uses the desktop without the dashboard any more: nothing that
    /// was held down on it stays so.
    fn leave_desktop(&mut self) {
        self.let_go_of_screen();
        self.release_mouse();
        if self.typing == typing::For::Desktop {
            self.close_keyboard(false);
        }
    }

    /// The dashboard opens, or it can't be shown any more.  The game gets
    /// everything back at once.
    pub(super) fn end_direct_use(&mut self) {
        if self.direct.who.stop() {
            self.leave_desktop();
        }
        if self.direct.told.is_some() {
            self.tell(AppRequest::TakeInputs { taken: Vec::new() });
        }
        self.direct = DirectUse::default();
    }
}
