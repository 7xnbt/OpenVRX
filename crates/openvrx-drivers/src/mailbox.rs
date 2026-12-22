//! Mailboxes: named queues of JSON messages between drivers and the rest of
//! the runtime, as SteamVR's `IVRMailbox_002`.
//!
//! SteamVR's windows talk to drivers this way.  Valve's `lighthouse` driver
//! opens one called `lighthouse_pairing` and pairs controllers and trackers
//! with its wireless receivers when it gets a message there
//! (`{"type":"start_pairing","serial":…}`), answering to the mailbox the
//! message names in `returnAddress`.  OpenVRX opens mailboxes of its own
//! through [`Mailboxes`] to send such messages and read the answers.
//!
//! A message is a text; what is in it is up to sender and receiver.  The
//! newest mailbox to take a name gets the messages sent to it: a driver that
//! is started again takes its name back from the one that was stopped.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use crate::sync::lock;

/// The number of a mailbox.  0 is none.
pub type MailboxHandle = u64;

/// Messages kept for a mailbox that nobody reads; older ones are dropped.
const MOST_WAITING: usize = 256;

/// Why a mailbox can't be used, with the numbers drivers are given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailboxError {
    /// No message is waiting.
    NoMessage = 1,
    /// The buffer is too small for the next message.
    BufferTooSmall = 2,
    /// The handle isn't that of an open mailbox.
    InvalidHandle = 3,
    /// No mailbox has the name the message is for.
    NoSuchMailbox = 4,
    /// The name is empty.
    InvalidName = 6,
}

impl std::fmt::Display for MailboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoMessage => "no message is waiting",
            Self::BufferTooSmall => "the message doesn't fit",
            Self::InvalidHandle => "the mailbox isn't open",
            Self::NoSuchMailbox => "no mailbox has that name",
            Self::InvalidName => "a mailbox needs a name",
        })
    }
}

struct Mailbox {
    name: String,
    waiting: VecDeque<String>,
}

#[derive(Default)]
struct Boxes {
    last: MailboxHandle,
    open: HashMap<MailboxHandle, Mailbox>,
}

impl Boxes {
    fn named(&self, name: &str) -> Option<MailboxHandle> {
        self.open.iter().find(|(_, mailbox)| mailbox.name == name).map(|(handle, _)| *handle)
    }
}

/// All mailboxes of one runtime.  Used from any thread.
#[derive(Default)]
pub struct Mailboxes {
    boxes: Mutex<Boxes>,
}

impl Mailboxes {
    /// Open a mailbox called `name`.  One that had the name before is closed.
    pub fn open(&self, name: &str) -> Result<MailboxHandle, MailboxError> {
        if name.is_empty() {
            return Err(MailboxError::InvalidName);
        }
        let mut boxes = lock(&self.boxes);
        if let Some(old) = boxes.named(name) {
            tracing::info!(name, "a mailbox is opened again; the earlier one is closed");
            boxes.open.remove(&old);
        }
        boxes.last += 1;
        let handle = boxes.last;
        boxes.open.insert(handle, Mailbox { name: name.to_owned(), waiting: VecDeque::new() });
        Ok(handle)
    }

    /// Close a mailbox.  Its messages are dropped.
    pub fn close(&self, handle: MailboxHandle) -> Result<(), MailboxError> {
        lock(&self.boxes).open.remove(&handle).map(drop).ok_or(MailboxError::InvalidHandle)
    }

    /// Whether a mailbox has this name.
    pub fn exists(&self, name: &str) -> bool {
        lock(&self.boxes).named(name).is_some()
    }

    /// The name of an open mailbox.
    pub fn name(&self, handle: MailboxHandle) -> Option<String> {
        lock(&self.boxes).open.get(&handle).map(|mailbox| mailbox.name.clone())
    }

    /// Put a message into the mailbox called `to`, from the mailbox `from`.
    pub fn send(&self, from: MailboxHandle, to: &str, message: &str) -> Result<(), MailboxError> {
        let mut boxes = lock(&self.boxes);
        if !boxes.open.contains_key(&from) {
            return Err(MailboxError::InvalidHandle);
        }
        let to = boxes.named(to).ok_or(MailboxError::NoSuchMailbox)?;
        let waiting = &mut boxes.open.get_mut(&to).ok_or(MailboxError::NoSuchMailbox)?.waiting;
        if waiting.len() >= MOST_WAITING {
            waiting.pop_front();
        }
        waiting.push_back(message.to_owned());
        Ok(())
    }

    /// Take the oldest message, if one is waiting.
    pub fn take(&self, handle: MailboxHandle) -> Result<Option<String>, MailboxError> {
        let mut boxes = lock(&self.boxes);
        let mailbox = boxes.open.get_mut(&handle).ok_or(MailboxError::InvalidHandle)?;
        Ok(mailbox.waiting.pop_front())
    }

    /// Take the oldest message if it fits into `room` bytes with a zero at
    /// its end; otherwise it stays.  Returns the message, or the room it
    /// needs.
    pub fn take_fitting(&self, handle: MailboxHandle, room: usize) -> Result<String, (MailboxError, usize)> {
        let mut boxes = lock(&self.boxes);
        let mailbox = boxes.open.get_mut(&handle).ok_or((MailboxError::InvalidHandle, 0))?;
        let needed = mailbox.waiting.front().ok_or((MailboxError::NoMessage, 0))?.len() + 1;
        if needed > room {
            return Err((MailboxError::BufferTooSmall, needed));
        }
        mailbox.waiting.pop_front().ok_or((MailboxError::NoMessage, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_go_to_the_mailbox_of_that_name_in_order() {
        let boxes = Mailboxes::default();
        let pairing = boxes.open("lighthouse_pairing").unwrap();
        let mine = boxes.open("openvrx_pairing").unwrap();
        assert_ne!(pairing, mine);
        assert!(boxes.exists("lighthouse_pairing"));
        boxes.send(mine, "lighthouse_pairing", r#"{"type":"discover_dongles"}"#).unwrap();
        boxes.send(mine, "lighthouse_pairing", "second").unwrap();
        assert_eq!(boxes.take(pairing).unwrap().as_deref(), Some(r#"{"type":"discover_dongles"}"#));
        assert_eq!(boxes.take(pairing).unwrap().as_deref(), Some("second"));
        assert_eq!(boxes.take(pairing).unwrap(), None);
        assert_eq!(boxes.take(mine).unwrap(), None);
        assert_eq!(boxes.send(mine, "nobody", "x"), Err(MailboxError::NoSuchMailbox));
        assert_eq!(boxes.send(999, "openvrx_pairing", "x"), Err(MailboxError::InvalidHandle));
        assert_eq!(boxes.open(""), Err(MailboxError::InvalidName));
    }

    #[test]
    fn a_message_that_does_not_fit_waits_and_says_how_much_room_it_needs() {
        let boxes = Mailboxes::default();
        let reader = boxes.open("reader").unwrap();
        let writer = boxes.open("writer").unwrap();
        boxes.send(writer, "reader", "12345").unwrap();
        assert_eq!(boxes.take_fitting(reader, 5), Err((MailboxError::BufferTooSmall, 6)));
        assert_eq!(boxes.take_fitting(reader, 6).as_deref(), Ok("12345"));
        assert_eq!(boxes.take_fitting(reader, 6), Err((MailboxError::NoMessage, 0)));
    }

    #[test]
    fn the_newest_mailbox_takes_a_name_and_a_closed_one_is_gone() {
        let boxes = Mailboxes::default();
        let old = boxes.open("lighthouse_pairing").unwrap();
        let new = boxes.open("lighthouse_pairing").unwrap();
        let sender = boxes.open("sender").unwrap();
        boxes.send(sender, "lighthouse_pairing", "hello").unwrap();
        assert_eq!(boxes.take(old), Err(MailboxError::InvalidHandle));
        assert_eq!(boxes.take(new).unwrap().as_deref(), Some("hello"));
        boxes.close(new).unwrap();
        assert!(!boxes.exists("lighthouse_pairing"));
        assert_eq!(boxes.close(new), Err(MailboxError::InvalidHandle));
        assert_eq!(boxes.name(sender).as_deref(), Some("sender"));
    }

    #[test]
    fn a_mailbox_nobody_reads_keeps_only_the_newest_messages() {
        let boxes = Mailboxes::default();
        let reader = boxes.open("reader").unwrap();
        let writer = boxes.open("writer").unwrap();
        for number in 0..MOST_WAITING + 10 {
            boxes.send(writer, "reader", &number.to_string()).unwrap();
        }
        assert_eq!(boxes.take(reader).unwrap().as_deref(), Some("10"));
    }
}
