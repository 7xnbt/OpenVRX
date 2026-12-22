//! What a program is told by `xrPollEvent`.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::border::truth;
use crate::lock;
use crate::sys::*;

/// More than any program leaves unread.
const MAX_WAITING: usize = 512;

/// Something a program should know.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// A session is in another state since `time`.
    SessionState { session: XrSession, state: XrSessionState, time: XrTime },
    /// A reference space lies somewhere else from `time` on.  `pose` is
    /// where the new origin is in the old space, when that is known.
    ReferenceSpaceChange { session: XrSession, kind: XrReferenceSpaceType, time: XrTime, pose: Option<XrPosef> },
    /// The controllers in use are others.
    InteractionProfileChanged { session: XrSession },
    /// The invisible part of an eye's picture is another one.
    VisibilityMaskChanged { session: XrSession, view: u32 },
    /// The display runs at another rate.
    RefreshRateChanged { session: XrSession, from: f32, to: f32 },
    /// The headset was put on or taken off.
    UserPresenceChanged { session: XrSession, present: bool },
    /// A tracker is there.
    ViveTrackerConnected { persistent_path: XrPath, role_path: XrPath },
}

impl Event {
    /// The session it is about.
    fn session(&self) -> Option<XrSession> {
        match *self {
            Self::SessionState { session, .. }
            | Self::ReferenceSpaceChange { session, .. }
            | Self::InteractionProfileChanged { session }
            | Self::VisibilityMaskChanged { session, .. }
            | Self::RefreshRateChanged { session, .. }
            | Self::UserPresenceChanged { session, .. } => Some(session),
            Self::ViveTrackerConnected { .. } => None,
        }
    }
}

#[derive(Default)]
struct Waiting {
    events: VecDeque<Event>,
    /// Events there was no room for.
    lost: u32,
}

/// What a program hasn't heard yet.
#[derive(Default)]
pub struct Queue(Mutex<Waiting>);

impl Queue {
    /// Tell the program something.
    pub fn push(&self, event: Event) {
        tracing::debug!(?event, "event");
        let mut waiting = lock(&self.0);
        if waiting.events.len() >= MAX_WAITING {
            // A change of state is what a program can't do without.
            let victim = waiting.events.iter().position(|e| !matches!(e, Event::SessionState { .. })).unwrap_or(0);
            waiting.events.remove(victim);
            waiting.lost += 1;
        }
        waiting.events.push_back(event);
    }

    /// Forget what it wasn't told yet about a session that is gone.
    pub fn forget(&self, session: XrSession) {
        lock(&self.0).events.retain(|event| event.session() != Some(session));
    }

    /// Write the next event to `buffer`.  Returns whether there was one.
    pub fn next(&self, buffer: &mut XrEventDataBuffer) -> bool {
        let mut waiting = lock(&self.0);
        if waiting.lost > 0 {
            let lost_event_count = std::mem::take(&mut waiting.lost);
            put(buffer, XrEventDataEventsLost { lost_event_count, ..Default::default() });
            return true;
        }
        let Some(event) = waiting.events.pop_front() else { return false };
        drop(waiting);
        write(event, buffer);
        true
    }
}

/// Put a structure into the buffer, which is larger than any of them.
fn put<T: Structure>(buffer: &mut XrEventDataBuffer, event: T) {
    const { assert!(size_of::<T>() <= size_of::<XrEventDataBuffer>() && align_of::<T>() <= align_of::<XrEventDataBuffer>()) };
    let next = buffer.next;
    // SAFETY: the buffer has room for the structure, and both start with
    // the type and `next`.  The program's own `next` stays as it is.
    unsafe {
        let buffer: *mut XrEventDataBuffer = buffer;
        buffer.cast::<T>().write(event);
        (*buffer.cast::<XrBaseStructure>()).next = next;
    }
}

fn write(event: Event, buffer: &mut XrEventDataBuffer) {
    match event {
        Event::SessionState { session, state, time } => {
            put(buffer, XrEventDataSessionStateChanged { session, state, time, ..Default::default() });
        }
        Event::ReferenceSpaceChange { session, kind, time, pose } => put(
            buffer,
            XrEventDataReferenceSpaceChangePending {
                session,
                reference_space_type: kind,
                change_time: time,
                pose_valid: truth(pose.is_some()),
                pose_in_previous_space: pose.unwrap_or(XrPosef::IDENTITY),
                ..Default::default()
            },
        ),
        Event::InteractionProfileChanged { session } => {
            put(buffer, XrEventDataInteractionProfileChanged { session, ..Default::default() });
        }
        Event::VisibilityMaskChanged { session, view } => put(
            buffer,
            XrEventDataVisibilityMaskChangedKHR {
                session,
                view_configuration_type: XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO,
                view_index: view,
                ..Default::default()
            },
        ),
        Event::RefreshRateChanged { from, to, .. } => {
            put(buffer, XrEventDataDisplayRefreshRateChangedFB { from_display_refresh_rate: from, to_display_refresh_rate: to, ..Default::default() })
        }
        Event::UserPresenceChanged { session, present } => {
            put(buffer, XrEventDataUserPresenceChangedEXT { session, is_user_present: truth(present), ..Default::default() });
        }
        Event::ViveTrackerConnected { persistent_path, role_path } => {
            // The event only has a pointer, so the paths follow it in the
            // same buffer.
            const PATHS: usize = size_of::<XrEventDataViveTrackerConnectedHTCX>();
            const { assert!(PATHS % align_of::<XrViveTrackerPathsHTCX>() == 0) };
            const { assert!(PATHS + size_of::<XrViveTrackerPathsHTCX>() <= size_of::<XrEventDataBuffer>()) };
            // SAFETY: checked above: the place is inside the buffer, aligned,
            // and behind the event itself.
            let paths = unsafe {
                let paths = std::ptr::from_mut(buffer).cast::<u8>().add(PATHS).cast::<XrViveTrackerPathsHTCX>();
                paths.write(XrViveTrackerPathsHTCX { persistent_path, role_path, ..Default::default() });
                paths
            };
            put(buffer, XrEventDataViveTrackerConnectedHTCX { paths, ..Default::default() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: XrSession = XrSession(7);

    /// Read the buffer as one of the events.
    fn read<T: Structure>(buffer: &XrEventDataBuffer) -> T {
        assert_eq!(buffer.ty, T::TYPE);
        // SAFETY: the type says what it is.
        unsafe { *std::ptr::from_ref(buffer).cast::<T>() }
    }

    #[test]
    fn events_come_out_in_order_and_complete() {
        let queue = Queue::default();
        let mut buffer = XrEventDataBuffer { next: 0x1000 as *mut _, ..Default::default() };
        assert!(!queue.next(&mut buffer));
        queue.push(Event::SessionState { session: SESSION, state: XrSessionState::READY, time: 5 });
        queue.push(Event::UserPresenceChanged { session: SESSION, present: true });
        queue.push(Event::ViveTrackerConnected { persistent_path: 11, role_path: 12 });
        assert!(queue.next(&mut buffer));
        let state: XrEventDataSessionStateChanged = read(&buffer);
        assert_eq!((state.session, state.state, state.time), (SESSION, XrSessionState::READY, 5));
        assert_eq!(buffer.next, 0x1000 as *mut _, "that is the program's");
        assert!(queue.next(&mut buffer));
        assert_eq!(read::<XrEventDataUserPresenceChangedEXT>(&buffer).is_user_present, XR_TRUE);
        assert!(queue.next(&mut buffer));
        let tracker: XrEventDataViveTrackerConnectedHTCX = read(&buffer);
        // SAFETY: the paths are in the buffer, which is still there.
        let paths = unsafe { *tracker.paths };
        assert_eq!((paths.ty, paths.persistent_path, paths.role_path), (XrStructureType::VIVE_TRACKER_PATHS_HTCX, 11, 12));
        assert!(!queue.next(&mut buffer));
    }

    #[test]
    fn a_program_that_never_listens_loses_the_least_important_events() {
        let queue = Queue::default();
        queue.push(Event::SessionState { session: SESSION, state: XrSessionState::IDLE, time: 1 });
        for _ in 0..MAX_WAITING + 9 {
            queue.push(Event::InteractionProfileChanged { session: SESSION });
        }
        let mut buffer = XrEventDataBuffer::default();
        assert!(queue.next(&mut buffer));
        assert_eq!(read::<XrEventDataEventsLost>(&buffer).lost_event_count, 10);
        assert!(queue.next(&mut buffer));
        assert_eq!(read::<XrEventDataSessionStateChanged>(&buffer).state, XrSessionState::IDLE);
        queue.forget(SESSION);
        assert!(!queue.next(&mut buffer));
    }
}
