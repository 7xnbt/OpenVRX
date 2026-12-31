//! Keys that are pressed together, for buttons.

use super::keymap::{Layout, Stroke};

/// What people press most without wanting a whole keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hotkey {
    /// Esc.
    Escape,
    /// The Windows key: the start menu.
    Start,
    /// Alt and Tab: the window before this one.
    LastWindow,
    /// The Windows key and Tab: all windows, to pick one.
    AllWindows,
    /// Ctrl and C.
    Copy,
    /// Ctrl and V.
    Paste,
    /// Ctrl and Z.
    Undo,
}

/// Left Ctrl, left Alt, the left Windows key, Tab and Esc: their scan codes,
/// and whether they are extended ones.
const CONTROL: (u16, bool) = (0x1D, false);
const ALT: (u16, bool) = (0x38, false);
const WINDOWS: (u16, bool) = (0x5B, true);
const TAB: (u16, bool) = (0x0F, false);
const ESCAPE: (u16, bool) = (0x01, false);

impl Hotkey {
    /// All of them, in the order of their buttons.
    pub const ALL: [Hotkey; 7] =
        [Hotkey::Escape, Hotkey::Start, Hotkey::LastWindow, Hotkey::AllWindows, Hotkey::Copy, Hotkey::Paste, Hotkey::Undo];

    /// What a real keyboard would send.  Letters are where the user's
    /// `layout` has them: Z is next to T on a German keyboard.
    pub fn strokes(self, layout: &Layout) -> Vec<Stroke> {
        let letter = |letter: &str, american: u16| (layout.code_of(letter).unwrap_or(american), false);
        let keys = match self {
            Hotkey::Escape => vec![ESCAPE],
            Hotkey::Start => vec![WINDOWS],
            Hotkey::LastWindow => vec![ALT, TAB],
            Hotkey::AllWindows => vec![WINDOWS, TAB],
            Hotkey::Copy => vec![CONTROL, letter("c", 0x2E)],
            Hotkey::Paste => vec![CONTROL, letter("v", 0x2F)],
            Hotkey::Undo => vec![CONTROL, letter("z", 0x2C)],
        };
        let stroke = |(code, extended): (u16, bool), down| Stroke { code, extended, down };
        keys.iter().map(|key| stroke(*key, true)).chain(keys.iter().rev().map(|key| stroke(*key, false))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_down_and_come_up_again_in_the_other_order() {
        for hotkey in Hotkey::ALL {
            let strokes = hotkey.strokes(&Layout::default());
            let (down, up) = strokes.split_at(strokes.len() / 2);
            assert!(down.iter().all(|s| s.down) && up.iter().all(|s| !s.down), "{hotkey:?}");
            assert!(down.iter().zip(up.iter().rev()).all(|(d, u)| (d.code, d.extended) == (u.code, u.extended)), "{hotkey:?}");
        }
        let undo: Vec<u16> = Hotkey::Undo.strokes(&Layout::default()).iter().map(|s| s.code).collect();
        assert_eq!(undo, [0x1D, 0x2C, 0x2C, 0x1D]);
    }

    #[test]
    fn letters_are_where_the_layout_has_them() {
        // The number of the German layout; Windows brings all of them.
        let german = Layout::read(0x0407_0407);
        if german.code_of("ö").is_some() {
            assert_eq!(Hotkey::Undo.strokes(&german)[1].code, 0x15, "Z is where Americans have Y");
        }
        assert_eq!(Layout::default().code_of("v"), Some(0x2F));
        assert_eq!(Layout::default().code_of("ж"), None);
    }
}
