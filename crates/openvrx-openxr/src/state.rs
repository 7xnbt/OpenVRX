//! The life of a session, as a program is told about it.
//!
//! ```text
//!   IDLE ─► READY ─► SYNCHRONIZED ─► VISIBLE ─► FOCUSED
//!    │  ▲    (begin)   │  ▲    ◄───────┘  ◄────────┘
//!    │  │              ▼  │
//!    │  └──(end)── STOPPING          any state ─► LOSS_PENDING
//!    ▼
//!  EXITING
//! ```
//!
//! The runtime knows fewer states and jumps between them; a program gets
//! every step.  This is only the arithmetic: [`crate::session`] asks the
//! runtime and tells the program.

use openvrx_ipc::shared::SessionState;

use crate::error::{Failure, Outcome};
use crate::sys::{XrResult, XrSessionState};

/// What the runtime says at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wishes {
    /// What the program may do.
    pub runtime: SessionState,
    /// The program should quit.
    pub quit: bool,
    /// The runtime is gone.
    pub lost: bool,
}

/// Where a session is in its life.
#[derive(Debug, Clone, Copy)]
pub struct Life {
    state: XrSessionState,
    /// Between `xrBeginSession` and `xrEndSession`.
    running: bool,
    /// The program has ended a frame since the session began.
    in_step: bool,
    /// The program wants to end the session.
    leaving: bool,
    /// The program doesn't draw, so it has no frames to be in step with and
    /// nothing anybody could see.
    headless: bool,
}

impl Life {
    /// A session that the program has just created.
    pub fn new(headless: bool) -> Self {
        Self { state: XrSessionState::UNKNOWN, running: false, in_step: false, leaving: false, headless }
    }

    /// Whether the session has begun and not ended.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Whether anybody would see what the program draws.
    pub fn is_visible(&self) -> bool {
        matches!(self.state, XrSessionState::VISIBLE | XrSessionState::FOCUSED)
    }

    /// Whether the program gets input.
    pub fn is_focused(&self) -> bool {
        self.state == XrSessionState::FOCUSED
    }

    /// Follow the runtime.  Returns the states the program has to be told,
    /// in order.
    pub fn follow(&mut self, wishes: Wishes) -> Vec<XrSessionState> {
        let mut steps = Vec::new();
        while let Some(next) = self.next(wishes) {
            self.state = next;
            steps.push(next);
        }
        steps
    }

    /// The next step, if there is one to take.
    fn next(&self, wishes: Wishes) -> Option<XrSessionState> {
        use XrSessionState as S;
        if wishes.lost && self.state != S::EXITING {
            return (self.state != S::LOSS_PENDING).then_some(S::LOSS_PENDING);
        }
        let leaving = self.leaving || wishes.quit || wishes.runtime == SessionState::Stopping;
        let runtime = if self.headless { SessionState::Focused } else { wishes.runtime };
        match self.state {
            S::UNKNOWN => Some(S::IDLE),
            S::IDLE if leaving => Some(S::EXITING),
            S::IDLE => (runtime != SessionState::Idle).then_some(S::READY),
            // A program that never got to its first frame is led through
            // all states nevertheless.
            S::READY => (self.running && (self.in_step || leaving)).then_some(S::SYNCHRONIZED),
            S::SYNCHRONIZED if leaving => Some(S::STOPPING),
            S::SYNCHRONIZED => matches!(runtime, SessionState::Visible | SessionState::Focused).then_some(S::VISIBLE),
            S::VISIBLE if leaving || !matches!(runtime, SessionState::Visible | SessionState::Focused) => Some(S::SYNCHRONIZED),
            S::VISIBLE => (runtime == SessionState::Focused).then_some(S::FOCUSED),
            S::FOCUSED => (leaving || runtime != SessionState::Focused).then_some(S::VISIBLE),
            _ => None,
        }
    }

    /// `xrBeginSession`
    pub fn begin(&mut self) -> Outcome<()> {
        if self.running {
            return Err(Failure::new(XrResult::ERROR_SESSION_RUNNING, "the session has begun already"));
        }
        if self.state != XrSessionState::READY {
            let text = format!("the session is {}; it can begin when it is READY", self.state);
            return Err(Failure::new(XrResult::ERROR_SESSION_NOT_READY, text));
        }
        self.running = true;
        self.in_step = self.headless;
        Ok(())
    }

    /// The program has ended a frame.
    pub fn frame_ended(&mut self) {
        self.in_step = self.running;
    }

    /// `xrEndSession`.  The session is idle then, which the program has to
    /// be told.
    pub fn end(&mut self) -> Outcome<XrSessionState> {
        self.check_running()?;
        if self.state != XrSessionState::STOPPING {
            let text = format!("the session is {}; it can end when it is STOPPING (see xrRequestExitSession)", self.state);
            return Err(Failure::new(XrResult::ERROR_SESSION_NOT_STOPPING, text));
        }
        self.running = false;
        self.in_step = false;
        self.state = XrSessionState::IDLE;
        Ok(self.state)
    }

    /// `xrRequestExitSession`
    pub fn request_exit(&mut self) -> Outcome<()> {
        self.check_running()?;
        self.leaving = true;
        Ok(())
    }

    /// Refuse what only a running session can do.
    pub fn check_running(&self) -> Outcome<()> {
        if self.running {
            return Ok(());
        }
        Err(Failure::new(XrResult::ERROR_SESSION_NOT_RUNNING, "the session hasn't begun, or has ended"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use XrSessionState as S;

    fn wishes(runtime: SessionState) -> Wishes {
        Wishes { runtime, quit: false, lost: false }
    }

    const QUIT: Wishes = Wishes { runtime: SessionState::Stopping, quit: true, lost: false };

    /// A session that has drawn its first frame.
    fn running() -> Life {
        let mut life = Life::new(false);
        assert_eq!(life.follow(wishes(SessionState::Ready)), [S::IDLE, S::READY]);
        life.begin().unwrap();
        assert_eq!(life.follow(wishes(SessionState::Ready)), [], "nothing happens before the first frame");
        life.frame_ended();
        assert_eq!(life.follow(wishes(SessionState::Ready)), [S::SYNCHRONIZED]);
        life
    }

    #[test]
    fn a_program_is_led_through_every_state() {
        let mut life = running();
        assert!(!life.is_visible());
        assert_eq!(life.follow(wishes(SessionState::Focused)), [S::VISIBLE, S::FOCUSED]);
        assert!(life.is_visible() && life.is_focused());
        assert_eq!(life.follow(wishes(SessionState::Focused)), []);
        // The dashboard opens and closes.
        assert_eq!(life.follow(wishes(SessionState::Visible)), [S::VISIBLE]);
        assert_eq!(life.follow(wishes(SessionState::Focused)), [S::FOCUSED]);
        // The headset is unplugged and comes back.
        assert_eq!(life.follow(wishes(SessionState::Idle)), [S::VISIBLE, S::SYNCHRONIZED]);
        assert!(life.is_running());
        assert_eq!(life.follow(wishes(SessionState::Ready)), []);
        assert_eq!(life.follow(wishes(SessionState::Focused)), [S::VISIBLE, S::FOCUSED]);
    }

    #[test]
    fn a_request_to_quit_ends_in_exiting() {
        let mut life = running();
        life.follow(wishes(SessionState::Focused));
        assert_eq!(life.end().unwrap_err().code, XrResult::ERROR_SESSION_NOT_STOPPING);
        assert_eq!(life.follow(QUIT), [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING]);
        assert!(life.is_running(), "until the program ends it");
        assert_eq!(life.end(), Ok(S::IDLE));
        assert_eq!(life.follow(QUIT), [S::EXITING]);
        assert_eq!(life.follow(wishes(SessionState::Focused)), [], "there is no way back");
        assert_eq!(life.begin().unwrap_err().code, XrResult::ERROR_SESSION_NOT_READY);
    }

    #[test]
    fn a_program_can_ask_to_leave_itself() {
        let mut life = running();
        life.follow(wishes(SessionState::Visible));
        life.request_exit().unwrap();
        assert_eq!(life.follow(wishes(SessionState::Visible)), [S::SYNCHRONIZED, S::STOPPING]);
        life.end().unwrap();
        assert_eq!(life.follow(wishes(SessionState::Ready)), [S::EXITING]);
        assert_eq!(life.request_exit().unwrap_err().code, XrResult::ERROR_SESSION_NOT_RUNNING);
    }

    #[test]
    fn leaving_works_at_any_time() {
        // Before the program was ever wanted.
        let mut life = Life::new(false);
        assert_eq!(life.follow(wishes(SessionState::Idle)), [S::IDLE]);
        assert_eq!(life.follow(QUIT), [S::EXITING]);
        // Before it has begun: it is only told to stop once it has.
        let mut life = Life::new(false);
        life.follow(wishes(SessionState::Ready));
        assert_eq!(life.follow(QUIT), []);
        life.begin().unwrap();
        // And that without a single frame.
        assert_eq!(life.follow(QUIT), [S::SYNCHRONIZED, S::STOPPING]);
        life.end().unwrap();
        assert_eq!(life.follow(QUIT), [S::EXITING]);
    }

    #[test]
    fn a_lost_runtime_is_announced_once_from_any_state() {
        let lost = Wishes { runtime: SessionState::Stopping, quit: true, lost: true };
        let mut life = running();
        life.follow(wishes(SessionState::Focused));
        assert_eq!(life.follow(lost), [S::LOSS_PENDING]);
        assert_eq!(life.follow(lost), []);
        assert!(!life.is_visible() && !life.is_focused());
        let mut life = Life::new(false);
        assert_eq!(life.follow(lost), [S::LOSS_PENDING]);
    }

    #[test]
    fn a_program_that_draws_nothing_needs_no_frames() {
        let mut life = Life::new(true);
        assert_eq!(life.follow(wishes(SessionState::Ready)), [S::IDLE, S::READY]);
        life.begin().unwrap();
        assert_eq!(life.follow(wishes(SessionState::Ready)), [S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
        assert_eq!(life.follow(QUIT), [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING]);
    }

    #[test]
    fn beginning_twice_or_too_early_is_refused() {
        let mut life = Life::new(false);
        assert_eq!(life.begin().unwrap_err().code, XrResult::ERROR_SESSION_NOT_READY);
        assert_eq!(life.end().unwrap_err().code, XrResult::ERROR_SESSION_NOT_RUNNING);
        life.follow(wishes(SessionState::Ready));
        life.begin().unwrap();
        assert_eq!(life.begin().unwrap_err().code, XrResult::ERROR_SESSION_RUNNING);
    }
}
