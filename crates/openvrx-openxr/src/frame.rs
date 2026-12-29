//! The frame loop.
//!
//! ```text
//! xrWaitFrame ─► xrBeginFrame ─► draw ─► xrEndFrame
//!                     └► xrWaitFrame (the next one, maybe on another thread)
//! ```
//!
//! The compositor says with a ticket when a program should start on which
//! frame; `xrWaitFrame` waits for it.  Without a ticket, for example while
//! the headset is unplugged, a program goes on slowly and draws nothing.
//!
//! While a program loads and nobody sees its frames, it gets its tickets faster
//! than the display refreshes ([`openvrx_client::Session::is_hurried`]), and
//! doesn't wait long for one that is late.  It is always told the display's own
//! period, because some programs take their speed from the first one they hear.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use openvrx_client::foveation::Report;
use openvrx_client::ClientError;
use openvrx_ipc::shared::FrameTicket;

use crate::border::{guard, input, optional_input, output, truth};
use crate::error::{advise, Failure, Outcome};
use crate::session::Session;
use crate::sys::*;
use crate::{layers, lock, time};

/// How often a wait looks whether it still makes sense.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// After this time without a ticket the program gets a frame to idle in.  It
/// is longer than the interval of any frame-rate limit.
const IDLE_INTERVAL: Duration = Duration::from_millis(250);

/// Time between two frames when there is no display to ask.
const IDLE_PERIOD_NS: i64 = 11_111_111;

/// Tickets that are skipped at most because their time has passed.
const MAX_SKIPPED: u32 = 3;

/// A frame on its way through the loop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Number of its ticket; 0 for one without.
    pub ticket: u64,
    /// When it will be seen.
    pub display_time: XrTime,
    /// Time until the frame after it, as the program is told.
    pub period: XrDuration,
    /// How much later than the frame before it is at least.
    pub step: XrDuration,
    /// Whether anybody will see it.
    pub should_render: bool,
}

#[derive(Default)]
struct Loop {
    /// A thread is getting the next frame.
    waiting: bool,
    /// `xrWaitFrame` has returned it.
    waited: Option<Frame>,
    /// `xrBeginFrame` was called for it.
    begun: Option<Frame>,
    /// Display time of the last frame.
    last: XrTime,
}

/// Where a session is in its frame loop.
#[derive(Default)]
pub struct Frames {
    state: Mutex<Loop>,
    changed: Condvar,
    /// The newest ticket was one of a program that loads.
    hurried: AtomicBool,
    /// What became of fixed foveated rendering.
    foveation: Mutex<Report>,
}

impl Frames {
    /// Forget frames that were not finished, because the session begins or
    /// has ended.  Whoever waits for a frame looks at it again.
    pub fn reset(&self, session: &Session) {
        let mut state = lock(&self.state);
        if let Some(frame) = state.waited.take() {
            // Else there would never be another ticket.
            begin_ticket(session, &frame);
        }
        state.begun = None;
        drop(state);
        self.changed.notify_all();
    }

    /// Wait until this thread is the one that gets the next frame, which is
    /// after the last one was begun.
    fn take_turn<'a>(&'a self, session: &Session) -> Outcome<Turn<'a>> {
        let mut state = lock(&self.state);
        let start = Instant::now();
        while state.waiting || state.waited.is_some() {
            state = self.wait(state);
            check(session).map(|_| ())?;
            if start.elapsed() > Duration::from_secs(5) {
                let text = "the program waits for a second frame and has not begun the one before; it may be stuck";
                // The program's messenger may call this runtime again.
                drop(state);
                advise("xrWaitFrame", "stuck", text);
                state = lock(&self.state);
            }
        }
        state.waiting = true;
        Ok(Turn(self))
    }

    fn wait<'a>(&self, state: MutexGuard<'a, Loop>) -> MutexGuard<'a, Loop> {
        self.changed.wait_timeout(state, LOOK_INTERVAL).unwrap_or_else(|poisoned| poisoned.into_inner()).0
    }

    /// Take the frame between `xrBeginFrame` and `xrEndFrame`, so that
    /// nobody else can end it too.
    fn take_begun(&self) -> Outcome<Frame> {
        let frame = lock(&self.state).begun.take();
        frame.ok_or_else(|| Failure::new(XrResult::ERROR_CALL_ORDER_INVALID, "no frame was begun with xrBeginFrame"))
    }

    /// Put a frame back that could not be ended, for another try.
    fn put_back(&self, frame: Frame) {
        lock(&self.state).begun.get_or_insert(frame);
    }
}

/// The right to get the next frame, as long as it lives.
struct Turn<'a>(&'a Frames);

impl Turn<'_> {
    /// The program has the frame.
    fn finish(self, frame: &mut Frame) {
        let mut state = lock(&self.0.state);
        frame.display_time = later(state.last, frame);
        state.last = frame.display_time;
        state.waited = Some(*frame);
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).waiting = false;
        self.0.changed.notify_all();
    }
}

/// Display times must go up.  Predictions don't always do: when they get
/// better, two frames may be expected at nearly the same moment.
fn later(last: XrTime, frame: &Frame) -> XrTime {
    frame.display_time.max(last.saturating_add(frame.step))
}

fn begin_ticket(session: &Session, frame: &Frame) {
    if frame.ticket != 0 {
        session.client.begin_frame(frame.ticket);
    }
}

/// Refuse to go on when the session has ended meanwhile.
fn check(session: &Session) -> Outcome {
    if session.is_closed() {
        return Err(Failure::new(XrResult::ERROR_HANDLE_INVALID, "the session was destroyed"));
    }
    session.life().check_running()?;
    session.code()
}

/// Whether a ticket is for a time that has passed, so that nobody could ever
/// see what is drawn for it.  That happens after a program was busy with
/// something else for a while.
fn is_stale(ticket: &FrameTicket, now: u64) -> bool {
    ticket.display_time_ns <= now
}

/// Time between two refreshes of the display, or what stands in for it.
fn refresh(session: &Session) -> XrDuration {
    let refresh = session.link().block().display.load().refresh_ns as XrDuration;
    if refresh > 0 { refresh } else { IDLE_PERIOD_NS }
}

/// The next frame the compositor wants.
fn next_frame(session: &Session) -> Outcome<(XrResult, Frame)> {
    let start = Instant::now();
    let one_refresh = Duration::from_nanos(refresh(session) as u64);
    let mut skipped = 0;
    loop {
        // A program that loads goes on without a ticket after a refresh.  One
        // that has had none yet waits for it: what it draws without is lost.
        let longest = if session.frames.hurried.load(Ordering::Acquire) { one_refresh } else { IDLE_INTERVAL };
        session.follow();
        let code = check(session)?;
        match session.client.wait_frame(LOOK_INTERVAL.min(longest.saturating_sub(start.elapsed()))) {
            Ok(ticket) if is_stale(&ticket, time::now() as u64) && skipped < MAX_SKIPPED => {
                tracing::debug!(ticket = ticket.index, "the program is too late for a frame");
                session.frames.hurried.store(session.client.is_hurried(&ticket), Ordering::Release);
                session.client.begin_frame(ticket.index);
                skipped += 1;
            }
            Ok(ticket) => {
                session.follow();
                let hurried = session.client.is_hurried(&ticket);
                session.frames.hurried.store(hurried, Ordering::Release);
                let period = ticket.period_ns as XrDuration;
                let frame = Frame {
                    ticket: ticket.index,
                    display_time: ticket.display_time_ns as XrTime,
                    period: if hurried { refresh(session) } else { period },
                    step: period / 2,
                    should_render: ticket.should_render != 0 && session.life().is_visible(),
                };
                return Ok((code, frame));
            }
            Err(ClientError::Timeout) if start.elapsed() < longest => {}
            // Also when the runtime has ended: the program has to hear about
            // that from the event first, and must not run wild until then.
            Err(ClientError::Timeout | ClientError::Disconnected(_)) => {
                std::thread::sleep(one_refresh.saturating_sub(start.elapsed()));
                session.follow();
                let period = refresh(session);
                return Ok((check(session)?, Frame { ticket: 0, display_time: time::now() + period, period, step: period / 4, should_render: false }));
            }
            Err(error) => return Err(Failure::runtime("cannot wait for a frame", &error)),
        }
    }
}

/// `xrWaitFrame`
pub unsafe extern "system" fn wait(session: XrSession, info: *const XrFrameWaitInfo, state: *mut XrFrameState) -> XrResult {
    guard("xrWaitFrame", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let state = unsafe {
            optional_input(info, "frameWaitInfo")?;
            output(state, "xrWaitFrame", "frameState")?
        };
        session.follow();
        check(&session).map(|_| ())?;
        let (code, mut frame) = if session.is_headless() {
            idle(&session)?
        } else {
            let turn = session.frames.take_turn(&session)?;
            let (code, mut frame) = next_frame(&session)?;
            turn.finish(&mut frame);
            (code, frame)
        };
        frame.period = frame.period.max(1);
        state.predicted_display_time = frame.display_time;
        state.predicted_display_period = frame.period;
        state.should_render = truth(frame.should_render);
        Ok(code)
    })
}

/// A frame for a program that draws nothing.  It needs none, so this only
/// keeps it from spinning.
fn idle(session: &Session) -> Outcome<(XrResult, Frame)> {
    let turn = session.frames.take_turn(session)?;
    let period = refresh(session);
    std::thread::sleep(Duration::from_nanos(period as u64));
    let mut frame = Frame { ticket: 0, display_time: time::now() + period, period, step: period / 2, should_render: false };
    let code = check(session)?;
    turn.finish(&mut frame);
    Ok((code, frame))
}

/// `xrBeginFrame`
pub unsafe extern "system" fn begin(session: XrSession, info: *const XrFrameBeginInfo) -> XrResult {
    guard("xrBeginFrame", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { optional_input(info, "frameBeginInfo") }?;
        let code = check(&session)?;
        let discarded = {
            let mut state = lock(&session.frames.state);
            let frame =
                state.waited.take().ok_or_else(|| Failure::new(XrResult::ERROR_CALL_ORDER_INVALID, "xrWaitFrame has to come before xrBeginFrame"))?;
            begin_ticket(&session, &frame);
            state.begun.replace(frame).is_some()
        };
        session.frames.changed.notify_all();
        Ok(if discarded && code == XrResult::SUCCESS { XrResult::FRAME_DISCARDED } else { code })
    })
}

/// `xrEndFrame`
pub unsafe extern "system" fn end(session: XrSession, info: *const XrFrameEndInfo) -> XrResult {
    guard("xrEndFrame", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let info = unsafe { input(info, "frameEndInfo") }?;
        let code = check(&session)?;
        let frame = session.frames.take_begun()?;
        // SAFETY: as above.
        if let Err(failure) = unsafe { submit(&session, info, &frame, code) } {
            session.frames.put_back(frame);
            return Err(failure);
        }
        session.frame_ended();
        Ok(code)
    })
}

/// Give a frame to the compositor.  Everything is looked at before anything
/// happens: a frame that is refused can be ended again with better layers.
///
/// # Safety
/// The pointers in `info` must be as the specification says.
unsafe fn submit(session: &Session, info: &XrFrameEndInfo, frame: &Frame, code: XrResult) -> Outcome<()> {
    let display_time = time::check(info.display_time)?;
    match info.environment_blend_mode {
        XR_ENVIRONMENT_BLEND_MODE_OPAQUE => {}
        mode @ (XR_ENVIRONMENT_BLEND_MODE_ADDITIVE | XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND) => {
            let text = format!("a headset nobody can see through has no blend mode {mode}");
            return Err(Failure::new(XrResult::ERROR_ENVIRONMENT_BLEND_MODE_UNSUPPORTED, text));
        }
        mode => return Err(Failure::invalid(format!("there is no blend mode {mode}"))),
    }
    // SAFETY: passed on to the caller.
    let mut submission = unsafe { layers::submission(session, info) }?;
    // Without a ticket the compositor doesn't expect a frame, and without a
    // runtime there is no compositor.
    if frame.ticket == 0 || code != XrResult::SUCCESS {
        return Ok(());
    }
    submission.frame = frame.ticket;
    submission.display_time_ns = display_time;
    if let Some(graphics) = session.graphics.as_ref().filter(|_| submission.layer_count > 0) {
        // The program draws its next pictures into the same images.
        let strength = session.client.limits().fixed_foveated;
        // SAFETY: passed on to the caller; `submission` has checked them.
        for eye in unsafe { layers::eye_areas(info) } {
            let outcome = graphics.device.foveate(strength, eye);
            lock(&session.frames.foveation).note(outcome);
        }
        let signalled = session.client.signal(graphics.device.as_ref());
        submission.fence_value = signalled.map_err(|error| Failure::runtime("cannot tell the compositor when the frame is drawn", &error))?;
    }
    session.client.submit(submission);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_times_only_go_up() {
        let frame = |display_time| Frame { ticket: 1, display_time, period: 100, step: 50, should_render: true };
        assert_eq!(later(0, &frame(1000)), 1000);
        assert_eq!(later(1000, &frame(1100)), 1100);
        assert_eq!(later(1000, &frame(1010)), 1050, "two frames at once would make a program divide by zero");
        assert_eq!(later(1000, &frame(900)), 1050);
        assert_eq!(later(XrTime::MAX, &frame(900)), XrTime::MAX);
    }

    #[test]
    fn a_ticket_for_the_past_is_stale() {
        let ticket = FrameTicket { index: 3, display_time_ns: 5000, ..Default::default() };
        assert!(is_stale(&ticket, 5001));
        assert!(!is_stale(&ticket, 4999));
    }
}
