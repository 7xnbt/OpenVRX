//! The keyboard.  There is one for all programs; the dashboard shows it and
//! reports what is typed on it.

use openvrx_ipc::events;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppErrorCode, AppResponse, KeyboardRequest, OpenKeyboard};
use openvrx_ipc::shared::AppEvent;

use super::{are_numbers, has_dashboard, refuse, Answer, Inner, SessionManager};
use crate::lock;

/// Longest text and description in bytes.
const MAX_TEXT: usize = 16 * 1024;
/// Most bytes one key stands for.  They become events, of which there is
/// room for [`openvrx_ipc::shared::EVENT_SLOTS`].
const MAX_TYPED: usize = 128;

/// The keyboard that is open.
pub(super) struct Keyboard {
    /// Who asked for it.
    pub(super) session: u32,
    /// For what.  Its text is what was typed so far.
    pub(super) request: KeyboardRequest,
}

/// Cut text into pieces that fit into an event: up to seven bytes of whole
/// characters, and a zero.  There is at least one.
fn pieces(text: &str) -> Vec<[u8; 8]> {
    let mut pieces = vec![[0; 8]];
    let mut used = 0;
    for character in text.chars() {
        let size = character.len_utf8();
        if used + size > 7 {
            pieces.push([0; 8]);
            used = 0;
        }
        if let Some(piece) = pieces.last_mut() {
            character.encode_utf8(&mut piece[used..]);
        }
        used += size;
    }
    pieces
}

/// The first characters of a text; all of them when `most` is 0.
fn cut(text: &str, most: u32) -> String {
    match most {
        0 => text.to_owned(),
        most => text.chars().take(most as usize).collect(),
    }
}

fn event(kind: u32, keyboard: &Keyboard, for_session: u32, text: [u8; 8]) -> AppEvent {
    let overlay = keyboard.request.overlay.unwrap_or(0);
    let mut data = [0; 8];
    data[0] = u32::from_le_bytes([text[0], text[1], text[2], text[3]]);
    data[1] = u32::from_le_bytes([text[4], text[5], text[6], text[7]]);
    data[2] = keyboard.request.user_value as u32;
    data[3] = (keyboard.request.user_value >> 32) as u32;
    data[4] = overlay;
    AppEvent { kind, device: u32::MAX, session: for_session, overlay, data, ..Default::default() }
}

impl SessionManager {
    /// Tell the program whose keyboard it is.
    fn tell_owner(&self, kind: u32, keyboard: &Keyboard, text: [u8; 8]) {
        self.publisher.announce(event(kind, keyboard, keyboard.session, text));
    }

    /// Tell all programs.
    fn tell_everybody(&self, kind: u32, keyboard: &Keyboard) {
        self.publisher.announce(event(kind, keyboard, 0, [0; 8]));
    }

    pub(super) fn show_keyboard(&self, client: &ClientIdentity, mut request: KeyboardRequest) -> Answer {
        let session = self.session_of(client)?;
        if let Some(overlay) = request.overlay {
            self.own_overlay(client, overlay)?;
        }
        if request.text.len() > MAX_TEXT || request.description.len() > MAX_TEXT {
            return Err(refuse(AppErrorCode::Invalid, "that is too much text for the keyboard"));
        }
        if !are_numbers(request.transform.iter().flatten().flatten()) {
            return Err(refuse(AppErrorCode::Invalid, "the keyboard can't be there"));
        }
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        if !has_dashboard(inner) {
            return Err(refuse(AppErrorCode::NotFound, "the dashboard isn't running, so there is no keyboard"));
        }
        if inner.keyboard.as_ref().is_some_and(|k| k.session != session) {
            return Err(refuse(AppErrorCode::AlreadyExists, "another program uses the keyboard"));
        }
        let Some(record) = inner.sessions.get_mut(&session) else {
            return Err(refuse(AppErrorCode::NoSession, "the session is closed"));
        };
        request.text = cut(&request.text, request.max_chars);
        request.transform = request.transform.or(record.keyboard_place);
        record.keyboard_text.clone_from(&request.text);
        let keyboard = Keyboard { session, request };
        // A program that asks twice for the same gets one keyboard.
        if let Some(old) = inner.keyboard.take().filter(|old| old.request.overlay != keyboard.request.overlay) {
            self.tell_owner(events::KEYBOARD_CLOSED, &old, [0; 8]);
        }
        self.tell_everybody(events::KEYBOARD_OPENED_ANYWHERE, &keyboard);
        self.tell_dashboard(inner, events::KEYBOARD_REQUESTED, session);
        inner.keyboard = Some(keyboard);
        drop(guard);
        self.update_states();
        Ok(AppResponse::Done)
    }

    pub(super) fn place_keyboard(&self, client: &ClientIdentity, transform: [[f32; 4]; 3]) -> Answer {
        let session = self.session_of(client)?;
        if !are_numbers(transform.iter().flatten()) {
            return Err(refuse(AppErrorCode::Invalid, "the keyboard can't be there"));
        }
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        // Programs do this before they show it as well as after.
        if let Some(record) = inner.sessions.get_mut(&session) {
            record.keyboard_place = Some(transform);
        }
        if let Some(keyboard) = inner.keyboard.as_mut().filter(|k| k.session == session) {
            keyboard.request.transform = Some(transform);
            self.tell_dashboard(inner, events::KEYBOARD_REQUESTED, session);
        }
        Ok(AppResponse::Done)
    }

    /// Close the keyboard if it is the client's.
    pub(super) fn hide_keyboard(&self, client: &ClientIdentity) -> Answer {
        let session = self.session_of(client)?;
        {
            let mut inner = lock(&self.inner);
            if inner.keyboard.as_ref().is_some_and(|k| k.session == session) {
                self.end_keyboard(&mut inner, false);
            }
        }
        self.update_states();
        Ok(AppResponse::Done)
    }

    /// Close the keyboard, if there is one.
    pub(super) fn end_keyboard(&self, inner: &mut Inner, done: bool) {
        let Some(keyboard) = inner.keyboard.take() else { return };
        if done {
            self.tell_owner(events::KEYBOARD_DONE, &keyboard, [0; 8]);
        }
        self.tell_owner(events::KEYBOARD_CLOSED, &keyboard, [0; 8]);
        self.tell_everybody(events::KEYBOARD_CLOSED_ANYWHERE, &keyboard);
        self.tell_dashboard(inner, events::KEYBOARD_WITHDRAWN, keyboard.session);
    }

    pub(super) fn keyboard_text(&self, client: &ClientIdentity) -> Answer {
        let session = self.session_of(client)?;
        let text = lock(&self.inner).sessions.get(&session).map(|s| s.keyboard_text.clone()).unwrap_or_default();
        Ok(AppResponse::Text { text })
    }

    pub(super) fn open_keyboard(&self) -> Option<OpenKeyboard> {
        lock(&self.inner).keyboard.as_ref().map(|k| OpenKeyboard { session: k.session, request: k.request.clone() })
    }

    /// The user typed.
    pub(super) fn type_on_keyboard(&self, client: &ClientIdentity, typed: &str, text: &str) -> Answer {
        self.only_ours(client)?;
        if typed.len() > MAX_TYPED || text.len() > MAX_TEXT {
            return Err(refuse(AppErrorCode::Invalid, "that is too much text for the keyboard"));
        }
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        // It may have been withdrawn while the user was pressing the key.
        let Some(keyboard) = inner.keyboard.as_mut() else {
            return Err(refuse(AppErrorCode::NotFound, "no keyboard is open"));
        };
        if !keyboard.request.direct {
            keyboard.request.text = cut(text, keyboard.request.max_chars);
            if let Some(record) = inner.sessions.get_mut(&keyboard.session) {
                record.keyboard_text.clone_from(&keyboard.request.text);
            }
        }
        for piece in pieces(typed) {
            self.tell_owner(events::KEYBOARD_INPUT, keyboard, piece);
        }
        Ok(AppResponse::Done)
    }

    /// The user closed the keyboard.
    pub(super) fn close_keyboard(&self, client: &ClientIdentity, done: bool) -> Answer {
        self.only_ours(client)?;
        self.end_keyboard(&mut lock(&self.inner), done);
        self.update_states();
        Ok(AppResponse::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_are_never_cut() {
        assert_eq!(pieces(""), [[0; 8]]);
        assert_eq!(pieces("abc"), [*b"abc\0\0\0\0\0"]);
        assert_eq!(pieces("abcdefgh"), [*b"abcdefg\0", *b"h\0\0\0\0\0\0\0"]);
        // Two of four bytes each, of which only one fits.
        let smiles = pieces("😀😀");
        assert_eq!(smiles.len(), 2);
        assert_eq!(&smiles[1][..4], "😀".as_bytes());
        assert_eq!(cut("größer", 3), "grö");
        assert_eq!(cut("größer", 0), "größer");
    }
}
