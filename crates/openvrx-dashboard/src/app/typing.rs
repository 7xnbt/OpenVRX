//! The keyboard: for the PC's desktop, for pages, and for programs that ask
//! the user for text.

use std::time::{Duration, Instant};

use openvrx_ipc::events;
use openvrx_ipc::session::{AppRequest, AppResponse, KeyboardRequest};

use super::App;
use crate::desktop::keymap::{Key, Layout, Purpose};
use crate::desktop::InputEvent;
use crate::state::{Page, Typing};

/// How often the layout of the window the user works with is looked at.
const LAYOUT: Duration = Duration::from_millis(500);

/// Whom the keyboard is for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum For {
    /// It is closed.
    Nobody,
    /// Windows.
    Desktop,
    /// The page of another program that has a button for it.
    Page(u32),
    /// The search in the library.
    Search,
    /// A program that asked for it.
    Program(Box<KeyboardRequest>),
}

/// Cut a text into pieces that fit into an event: at most seven bytes of
/// UTF-8 and a zero, and no character cut in two.
fn pieces(text: &str) -> Vec<[u8; 8]> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = (1..=rest.len().min(7)).rev().find(|end| rest.is_char_boundary(*end)).unwrap_or(rest.len());
        let mut piece = [0; 8];
        piece[..end].copy_from_slice(&rest.as_bytes()[..end]);
        pieces.push(piece);
        rest = &rest[end..];
    }
    pieces
}

impl App {
    /// Open the keyboard for the page that is shown, or close it.
    pub(super) fn switch_keyboard(&mut self, open: bool) {
        self.close_keyboard(false);
        if !open {
            return;
        }
        let (typing, whom) = match self.state.page {
            Page::Desktop => (Typing::desktop(), For::Desktop),
            Page::Other(overlay) => {
                let purpose = Purpose::Direct { arrows: true, done: false };
                (Typing { purpose, ..Typing::desktop() }, For::Page(overlay))
            }
            _ => return,
        };
        self.open_keyboard(typing, whom);
    }

    fn open_keyboard(&mut self, typing: Typing, whom: For) {
        (self.state.keyboard, self.typing) = (Some(typing), whom);
        self.state.popover = None;
        self.state.keys.reset();
        self.refresh_layout();
    }

    /// Open the keyboard for the desktop away from the dashboard, whatever
    /// that shows and also while it is closed, or put it away.
    pub(super) fn switch_desktop_keyboard(&mut self, open: bool) {
        self.close_keyboard(false);
        if open {
            self.open_keyboard(Typing::desktop(), For::Desktop);
        }
    }

    /// Open the keyboard to search the library, or close it.  What was typed
    /// stays.
    pub(super) fn switch_search(&mut self, open: bool) {
        // A program that waits for a text goes first.
        if matches!(self.typing, For::Program(_)) {
            return;
        }
        self.close_keyboard(false);
        if !open {
            return;
        }
        let purpose = Purpose::Text { multiline: false, done: true };
        let typing = Typing { purpose, description: "Search".into(), text: self.state.search.clone(), password: false, most: 60, search: true };
        self.open_keyboard(typing, For::Search);
    }

    /// Put the keyboard away.  `done` says that a text is finished.
    pub(super) fn close_keyboard(&mut self, done: bool) {
        match std::mem::replace(&mut self.typing, For::Nobody) {
            For::Nobody | For::Desktop | For::Search => {}
            For::Page(overlay) => {
                let data = [0, 0, 0, 0, overlay, 0, 0, 0];
                self.tell(AppRequest::SendOverlayEvent { overlay, kind: events::KEYBOARD_CLOSED, data });
            }
            For::Program(_) => self.tell(AppRequest::CloseKeyboard { done }),
        }
        self.state.keyboard = None;
        self.view.dirty = true;
    }

    /// See whether a program wants the keyboard.
    pub(super) fn read_keyboard(&mut self) {
        let Some(AppResponse::Keyboard { keyboard }) = self.ask(AppRequest::GetKeyboard) else { return };
        self.view.dirty = true;
        let Some(open) = keyboard else {
            if matches!(self.typing, For::Program(_)) {
                (self.typing, self.state.keyboard) = (For::Nobody, None);
            }
            return;
        };
        let request = open.request;
        let purpose = if request.direct {
            Purpose::Direct { arrows: request.arrow_keys, done: !request.no_done_key }
        } else {
            Purpose::Text { multiline: request.multiline, done: !request.no_done_key }
        };
        let typing = Typing {
            purpose,
            description: request.description.clone(),
            text: request.text.clone(),
            password: request.password,
            most: request.max_chars,
            search: false,
        };
        // It may only have been moved.
        let same = matches!(&self.typing, For::Program(old) if old.overlay == request.overlay && old.user_value == request.user_value);
        if !same {
            if matches!(self.typing, For::Desktop | For::Page(_) | For::Search) {
                self.close_keyboard(false);
            }
            self.state.keys.reset();
            self.refresh_layout();
            self.state.popover = None;
        }
        self.state.keyboard = Some(typing);
        self.typing = For::Program(Box::new(request));
    }

    /// Follow the language the user picked.
    pub(super) fn refresh_layout(&mut self) {
        if self.pc.layout.is_some_and(|(_, checked)| checked.elapsed() < LAYOUT) {
            return;
        }
        let active = Layout::active();
        if self.pc.layout.map(|(number, _)| number) != Some(active) {
            self.state.keys.layout = Layout::read(active);
            self.view.dirty = true;
        }
        self.pc.layout = Some((active, Instant::now()));
    }

    /// A key of the keyboard was pressed.
    pub(super) fn press(&mut self, key: Key) {
        self.view.dirty = true;
        match key {
            Key::Hide => return self.close_keyboard(false),
            Key::Done => return self.close_keyboard(true),
            _ => {}
        }
        match self.typing.clone() {
            For::Nobody => {}
            For::Desktop => {
                let strokes: Vec<InputEvent> = self.state.keys.strike(key).into_iter().map(InputEvent::Key).collect();
                self.send_input(&strokes);
            }
            For::Page(overlay) => {
                let Some(typed) = self.state.keys.write(key) else { return };
                for piece in pieces(&typed) {
                    let word = |at: usize| u32::from_le_bytes([piece[at], piece[at + 1], piece[at + 2], piece[at + 3]]);
                    let data = [word(0), word(4), 0, 0, overlay, 0, 0, 0];
                    self.tell(AppRequest::SendOverlayEvent { overlay, kind: events::KEYBOARD_INPUT, data });
                }
            }
            For::Search => {
                let Some(typed) = self.state.keys.write(key) else { return };
                if typed == "\n" {
                    return self.close_keyboard(true);
                }
                let Some(typing) = &mut self.state.keyboard else { return };
                // Only characters belong into it.
                if !typed.starts_with('\u{1b}') && typing.take(&typed) {
                    self.state.search.clone_from(&typing.text);
                }
            }
            For::Program(request) => self.type_for_program(&request, key),
        }
    }

    fn type_for_program(&mut self, request: &KeyboardRequest, key: Key) {
        let Some(typed) = self.state.keys.write(key) else { return };
        let Some(typing) = &mut self.state.keyboard else { return };
        if !request.direct {
            if typed == "\n" && !request.multiline {
                if !request.no_done_key {
                    self.close_keyboard(true);
                }
                return;
            }
            // Only characters belong into a text.
            if typed.starts_with('\u{1b}') || !typing.take(&typed) {
                return;
            }
        }
        let text = typing.text.clone();
        if let Err(error) = self.link.tell(AppRequest::TypeOnKeyboard { typed, text }) {
            tracing::debug!(%error, "nobody wants the keyboard any more");
            self.read_keyboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_between_characters() {
        assert!(pieces("").is_empty());
        assert_eq!(pieces("\u{1b}[A"), [*b"\x1b[A\0\0\0\0\0"]);
        assert_eq!(pieces("abcdefgh"), [*b"abcdefg\0", *b"h\0\0\0\0\0\0\0"]);
        assert_eq!(pieces("😀😀").len(), 2);
    }
}
