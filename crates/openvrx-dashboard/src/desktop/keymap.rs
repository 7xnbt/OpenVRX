//! The keyboard: which keys it has, what they write with the layout Windows
//! uses, and what pressing one means.
//!
//! Keys that write characters are named by their scan codes, the numbers a
//! real keyboard sends.  Typing on the PC's desktop sends just those, so that
//! every program gets what it would from a real keyboard.  Programs that ask
//! for text get the characters instead.

use std::collections::BTreeMap;

use windows::Win32::Globalization::{NormalizationC, NormalizeString};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MapVirtualKeyExW, ToUnicodeEx, HKL, MAPVK_VSC_TO_VK_EX, VK_CONTROL, VK_LCONTROL, VK_LSHIFT, VK_MENU, VK_RMENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// The keys that write characters, by rows, as scan codes.  The last row
/// starts with the key that only European keyboards have, next to Shift.
const DIGITS: [u16; 13] = [0x29, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D];
const UPPER: [u16; 12] = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B];
const MIDDLE: [u16; 12] = [0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2B];
const LOWER: [u16; 11] = [0x56, 0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35];

/// A key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// One that writes a character, by its scan code.
    Character(u16),
    /// The space bar.
    Space,
    /// Enter: a new line, or the end of the text.
    Enter,
    /// Takes the last character away.
    Backspace,
    /// Tab.
    Tab,
    /// Escape.
    Escape,
    /// Takes the next character away.
    Delete,
    /// An arrow key.
    Left,
    /// An arrow key.
    Right,
    /// An arrow key.
    Up,
    /// An arrow key.
    Down,
    /// Shift, for the next key; twice for all that follow.
    Shift,
    /// Shift for all keys that follow.
    ShiftLock,
    /// Ctrl, like Shift.
    Control,
    /// Alt, like Shift.
    Alt,
    /// The right Alt key, which many layouts have a third character behind.
    AltGr,
    /// The Windows key, for the next key; twice for itself.
    Windows,
    /// Turns the digits into F1 to F12 and the arrows into Home, End and the
    /// page keys.
    Function,
    /// The text is finished.
    Done,
    /// Puts the keyboard away.
    Hide,
}

impl Key {
    /// Holding it down presses it again and again.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Key::Character(_) | Key::Space | Key::Backspace | Key::Delete | Key::Left | Key::Right | Key::Up | Key::Down | Key::Enter | Key::Tab
        )
    }
}

/// What the keyboard is for, which decides about its keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The PC's desktop: everything a real keyboard has.
    Desktop,
    /// A text, with a key to finish it or to put the keyboard away.
    Text {
        /// Enter starts a new line.
        multiline: bool,
        /// The text can be finished.
        done: bool,
    },
    /// Only keys for a program that shows the text itself.
    Direct {
        /// With arrow keys.
        arrows: bool,
        /// The text can be finished.
        done: bool,
    },
}

/// A key in its row.  Its place and its width are in units of a letter key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    /// The key.
    pub key: Key,
    /// Where it starts.
    pub x: f32,
    /// How wide it is.
    pub width: f32,
}

/// The keys from top to bottom, and how many units wide the rows are.  Enter
/// is in two rows: it is one key with two parts.
pub fn rows(purpose: Purpose) -> (f32, [Vec<Cell>; 5]) {
    let mut rows: [Vec<Cell>; 5] = Default::default();
    let mut ends = [0.0; 5];
    let mut put = |row: usize, key: Option<Key>, width: f32| {
        if let Some(key) = key {
            rows[row].push(Cell { key, x: ends[row], width });
        }
        ends[row] += width;
    };
    let desktop = purpose == Purpose::Desktop;
    let (arrows, done) = match purpose {
        Purpose::Desktop => (true, false),
        Purpose::Text { done, .. } => (false, done),
        Purpose::Direct { arrows, done } => (arrows, done),
    };
    let total = if desktop { 15.5 } else { 15.0 };

    if desktop {
        put(0, Some(Key::Escape), 1.0);
    }
    DIGITS.iter().for_each(|c| put(0, Some(Key::Character(*c)), 1.0));
    put(0, Some(Key::Backspace), if desktop { 1.5 } else { 2.0 });

    // A tab is of no use in a text of one line.
    let tab = (purpose != Purpose::Text { multiline: false, done }).then_some(Key::Tab);
    put(1, tab, 1.5);
    UPPER.iter().for_each(|c| put(1, Some(Key::Character(*c)), 1.0));
    put(1, Some(Key::Enter), total - 13.5);

    put(2, Some(Key::ShiftLock), 1.75);
    MIDDLE.iter().for_each(|c| put(2, Some(Key::Character(*c)), 1.0));
    put(2, Some(Key::Enter), total - 13.75);

    put(3, Some(Key::Shift), 1.25);
    LOWER.iter().for_each(|c| put(3, Some(Key::Character(*c)), 1.0));
    if desktop {
        put(3, Some(Key::Shift), 1.25);
        put(3, Some(Key::Up), 1.0);
        put(3, Some(Key::Delete), 1.0);
    } else if arrows {
        put(3, None, 0.75);
        put(3, Some(Key::Up), 1.0);
    } else {
        put(3, Some(Key::Shift), 2.75);
    }

    let finish = if done { Key::Done } else { Key::Hide };
    if desktop {
        let bottom = [(Key::Control, 1.25), (Key::Function, 1.0), (Key::Windows, 1.0), (Key::Alt, 1.25), (Key::Space, 5.5), (Key::AltGr, 1.5)];
        bottom.iter().for_each(|(key, width)| put(4, Some(*key), *width));
        put(4, Some(Key::Hide), 1.0);
    } else {
        put(4, Some(Key::AltGr), 1.75);
        put(4, Some(Key::Space), if arrows { 7.75 } else { 10.25 });
        put(4, Some(finish), if arrows { 2.5 } else { 3.0 });
    }
    if arrows {
        [Key::Left, Key::Down, Key::Right].iter().for_each(|key| put(4, Some(*key), 1.0));
    }
    (total, rows)
}

/// What a key writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glyph {
    /// The characters; empty for none.
    pub text: String,
    /// It is an accent that waits for the letter it belongs on.
    pub dead: bool,
}

/// What the character keys write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// By scan code: alone, with Shift, with AltGr, with both.
    keys: BTreeMap<u16, [Glyph; 4]>,
}

impl Default for Layout {
    /// The American one, which is also what is left when Windows doesn't
    /// tell.
    fn default() -> Self {
        let rows: [(&[u16], &str, &str); 4] = [
            (&DIGITS, "`1234567890-=", "~!@#$%^&*()_+"),
            (&UPPER, "qwertyuiop[]", "QWERTYUIOP{}"),
            (&MIDDLE, "asdfghjkl;'\\", "ASDFGHJKL:\"|"),
            (&LOWER, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
        ];
        let glyph = |c: char| Glyph { text: c.into(), dead: false };
        let keys = rows.iter().flat_map(|(codes, plain, shifted)| {
            codes
                .iter()
                .zip(plain.chars().zip(shifted.chars()))
                .map(|(code, (a, b))| (*code, [glyph(a), glyph(b), Glyph::default(), Glyph::default()]))
        });
        Self { keys: keys.collect() }
    }
}

impl Layout {
    /// The number of the layout that is active in the window the user works
    /// with; it changes when the user picks another language.
    pub fn active() -> isize {
        // SAFETY: plain calls; a window that just closed gives thread 0, for
        // which Windows tells the layout of this thread.
        unsafe {
            let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            GetKeyboardLayout(thread).0 as isize
        }
    }

    /// Ask Windows what the keys write in the layout with this number.
    pub fn read(number: isize) -> Self {
        let layout = HKL(number as *mut core::ffi::c_void);
        let glyph = |code: u16, level: usize| -> Glyph {
            let mut pressed = [0u8; 256];
            let down = |pressed: &mut [u8; 256], keys: &[u16]| keys.iter().for_each(|k| pressed[usize::from(*k)] = 0x80);
            if level & 1 != 0 {
                down(&mut pressed, &[VK_SHIFT.0, VK_LSHIFT.0]);
            }
            if level & 2 != 0 {
                down(&mut pressed, &[VK_CONTROL.0, VK_LCONTROL.0, VK_MENU.0, VK_RMENU.0]);
            }
            let mut text = [0u16; 8];
            // SAFETY: the arrays have the sizes the functions are told.  Flag
            // 4 keeps Windows from taking an accent for typed.
            let count = unsafe {
                let key = MapVirtualKeyExW(u32::from(code), MAPVK_VSC_TO_VK_EX, layout);
                ToUnicodeEx(key, u32::from(code), &pressed, &mut text, 4, layout)
            };
            let dead = count < 0;
            let length = if dead { 1 } else { (count as usize).min(text.len()) };
            let text: String = char::decode_utf16(text[..length].iter().copied()).filter_map(Result::ok).filter(|c| !c.is_control()).collect();
            Glyph { dead: dead && !text.is_empty(), text }
        };
        let codes = DIGITS.iter().chain(&UPPER).chain(&MIDDLE).chain(&LOWER);
        let keys: BTreeMap<u16, [Glyph; 4]> = codes.map(|code| (*code, [0, 1, 2, 3].map(|level| glyph(*code, level)))).collect();
        if keys.values().all(|glyphs| glyphs[0].text.is_empty()) {
            tracing::warn!(number, "Windows doesn't tell what the keys of this layout write; the American layout is shown");
            return Self::default();
        }
        Self { keys }
    }

    /// What a key writes with these keys held down.
    pub fn glyph(&self, code: u16, shift: bool, alt_gr: bool) -> &Glyph {
        const NOTHING: &Glyph = &Glyph { text: String::new(), dead: false };
        self.keys.get(&code).map_or(NOTHING, |glyphs| &glyphs[usize::from(shift) + 2 * usize::from(alt_gr)])
    }

    /// The key that writes this letter by itself.
    pub fn code_of(&self, letter: &str) -> Option<u16> {
        self.keys.iter().find(|(_, glyphs)| glyphs[0].text == letter && !glyphs[0].dead).map(|(code, _)| *code)
    }

    /// Whether there is anything behind the AltGr key.
    pub fn has_alt_gr(&self) -> bool {
        self.keys.values().any(|glyphs| !glyphs[2].text.is_empty() || !glyphs[3].text.is_empty())
    }
}

/// How long a key like Shift holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Latch {
    /// It isn't pressed.
    #[default]
    Off,
    /// For the next key.
    Once,
    /// Until it is pressed again.
    Locked,
}

impl Latch {
    fn press(&mut self) {
        *self = match self {
            Latch::Off => Latch::Once,
            Latch::Once => Latch::Locked,
            Latch::Locked => Latch::Off,
        };
    }

    fn settle(&mut self) {
        if *self == Latch::Once {
            *self = Latch::Off;
        }
    }

    /// It holds.
    pub fn is_on(self) -> bool {
        self != Latch::Off
    }
}

/// A key going down or up, as a real keyboard reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    /// Its scan code.
    pub code: u16,
    /// It is one of the keys that real keyboards announce with the byte E0.
    pub extended: bool,
    /// Down or up.
    pub down: bool,
}

/// The state of the keyboard.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keyboard {
    /// What its keys write.
    pub layout: Layout,
    /// The keys that change what others do.
    pub shift: Latch,
    /// Ctrl.
    pub control: Latch,
    /// Alt.
    pub alt: Latch,
    /// The right Alt key.
    pub alt_gr: Latch,
    /// The Windows key.
    pub windows: Latch,
    /// Digits are F1 to F12.
    pub function: bool,
    /// An accent that waits for its letter.
    pub accent: Option<char>,
}

impl Keyboard {
    /// Let go of everything, when the keyboard is opened or closed.
    pub fn reset(&mut self) {
        *self = Self { layout: std::mem::take(&mut self.layout), ..Self::default() };
    }

    /// Whether a key is held down or waits for another one.
    pub fn is_on(&self, key: Key) -> bool {
        match key {
            Key::Shift => self.shift.is_on(),
            Key::ShiftLock => self.shift == Latch::Locked,
            Key::Control => self.control.is_on(),
            Key::Alt => self.alt.is_on(),
            Key::AltGr => self.alt_gr.is_on(),
            Key::Windows => self.windows.is_on(),
            Key::Function => self.function,
            Key::Character(code) => {
                let glyph = self.layout.glyph(code, self.shift.is_on(), self.alt_gr.is_on());
                glyph.dead && self.accent.is_some_and(|a| glyph.text.starts_with(a))
            }
            _ => false,
        }
    }

    /// Press a key that only changes what others do.  False if it isn't one.
    fn modify(&mut self, key: Key) -> bool {
        match key {
            Key::Shift => self.shift.press(),
            Key::ShiftLock => self.shift = if self.shift == Latch::Locked { Latch::Off } else { Latch::Locked },
            Key::Control => self.control.press(),
            Key::Alt => self.alt.press(),
            Key::AltGr => self.alt_gr.press(),
            Key::Windows => self.windows.press(),
            Key::Function => self.function = !self.function,
            _ => return false,
        }
        true
    }

    fn settle(&mut self) {
        for latch in [&mut self.shift, &mut self.control, &mut self.alt, &mut self.alt_gr, &mut self.windows] {
            latch.settle();
        }
    }

    /// Press a key and get what it writes: characters, `\x08` for Backspace,
    /// `\n` for Enter, and the arrows as terminals have them.
    pub fn write(&mut self, key: Key) -> Option<String> {
        if self.modify(key) {
            return None;
        }
        let text = match key {
            Key::Character(code) => {
                let glyph = self.layout.glyph(code, self.shift.is_on(), self.alt_gr.is_on()).clone();
                if glyph.text.is_empty() {
                    return None;
                }
                self.settle();
                let waiting = self.accent.take();
                match (waiting, glyph.dead) {
                    (None, true) => {
                        self.accent = glyph.text.chars().next();
                        return None;
                    }
                    // The same accent twice writes it once.
                    (Some(accent), true) if glyph.text.starts_with(accent) => glyph.text,
                    (Some(accent), _) => with_accent(accent, &glyph.text),
                    (None, false) => glyph.text,
                }
            }
            Key::Space => self.accent.take().unwrap_or(' ').into(),
            // An accent that was pressed by mistake.
            Key::Backspace if self.accent.take().is_some() => return None,
            Key::Backspace => "\u{8}".into(),
            Key::Enter => "\n".into(),
            Key::Tab => "\t".into(),
            Key::Up => "\u{1b}[A".into(),
            Key::Down => "\u{1b}[B".into(),
            Key::Right => "\u{1b}[C".into(),
            Key::Left => "\u{1b}[D".into(),
            _ => return None,
        };
        self.settle();
        Some(text)
    }

    /// Press a key as on a real keyboard: what it would send, with the keys
    /// that are held down around it.
    pub fn strike(&mut self, key: Key) -> Vec<Stroke> {
        // A key that nothing follows: pressing it twice means itself, which
        // opens the start menu.
        let alone = key == Key::Windows && self.windows.is_on();
        if !alone && self.modify(key) {
            return Vec::new();
        }
        let Some((code, extended)) = self.code(key) else { return Vec::new() };
        // Left Shift, left Ctrl, left Alt, right Alt and left Windows key.
        let held =
            [(self.control, 0x1D, false), (self.windows, 0x5B, true), (self.alt, 0x38, false), (self.alt_gr, 0x38, true), (self.shift, 0x2A, false)];
        let held: Vec<(u16, bool)> =
            held.iter().filter(|(latch, ..)| latch.is_on() && !alone).map(|(_, code, extended)| (*code, *extended)).collect();
        let stroke = |(code, extended): (u16, bool), down| Stroke { code, extended, down };
        let mut strokes: Vec<Stroke> = held.iter().map(|k| stroke(*k, true)).collect();
        strokes.extend([stroke((code, extended), true), stroke((code, extended), false)]);
        strokes.extend(held.iter().rev().map(|k| stroke(*k, false)));
        self.settle();
        if alone {
            self.windows = Latch::Off;
        }
        strokes
    }

    /// The scan code of a key, and whether it is an extended one.
    fn code(&self, key: Key) -> Option<(u16, bool)> {
        let f = self.function;
        Some(match key {
            // F1 to F10 follow each other, F11 and F12 came later.
            Key::Character(code @ 0x02..=0x0B) if f => (code - 0x02 + 0x3B, false),
            Key::Character(code @ 0x0C..=0x0D) if f => (code - 0x0C + 0x57, false),
            Key::Character(code) => (code, false),
            Key::Space => (0x39, false),
            Key::Enter => (0x1C, false),
            Key::Backspace => (0x0E, false),
            Key::Tab => (0x0F, false),
            Key::Escape => (0x01, false),
            Key::Delete => (0x53, true),
            Key::Left => (if f { 0x47 } else { 0x4B }, true),
            Key::Right => (if f { 0x4F } else { 0x4D }, true),
            Key::Up => (if f { 0x49 } else { 0x48 }, true),
            Key::Down => (if f { 0x51 } else { 0x50 }, true),
            Key::Windows => (0x5B, true),
            _ => return None,
        })
    }
}

/// Put an accent on a letter: `´` and `e` make `é`.  Letters that don't take
/// it stay behind it.
fn with_accent(accent: char, text: &str) -> String {
    // From the accents keyboards have to the characters Unicode puts on
    // letters.
    const COMBINING: [(char, char); 13] = [
        ('`', '\u{300}'),
        ('´', '\u{301}'),
        ('^', '\u{302}'),
        ('~', '\u{303}'),
        ('¯', '\u{304}'),
        ('˘', '\u{306}'),
        ('˙', '\u{307}'),
        ('¨', '\u{308}'),
        ('°', '\u{30A}'),
        ('˝', '\u{30B}'),
        ('ˇ', '\u{30C}'),
        ('¸', '\u{327}'),
        ('˛', '\u{328}'),
    ];
    let apart = format!("{accent}{text}");
    // American keyboards with accents have ' and " for ´ and ¨.
    let accent = match accent {
        '\'' => '´',
        '"' => '¨',
        other => other,
    };
    let Some((_, mark)) = COMBINING.iter().find(|(a, _)| *a == accent) else { return apart };
    let source: Vec<u16> = format!("{text}{mark}").encode_utf16().collect();
    let mut composed = [0u16; 16];
    // SAFETY: both slices carry their lengths.
    let length = unsafe { NormalizeString(NormalizationC, &source, Some(&mut composed)) };
    let composed = usize::try_from(length).ok().and_then(|l| composed.get(..l)).map(String::from_utf16_lossy).unwrap_or_default();
    // Where there is no such letter the mark stays a character of its own.
    if composed.is_empty() || composed.contains(*mark) {
        apart
    } else {
        composed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Key = Key::Character(0x1E);

    #[test]
    fn every_keyboard_has_full_rows() {
        let purposes = [
            Purpose::Desktop,
            Purpose::Text { multiline: false, done: true },
            Purpose::Text { multiline: true, done: false },
            Purpose::Direct { arrows: true, done: false },
            Purpose::Direct { arrows: false, done: true },
        ];
        for purpose in purposes {
            let (total, rows) = rows(purpose);
            for (i, row) in rows.iter().enumerate() {
                let mut end = 0.0;
                for cell in row {
                    assert!(cell.x >= end - 1e-4, "{purpose:?}, row {i}: {cell:?} overlaps");
                    end = cell.x + cell.width;
                }
                assert!(end <= total + 1e-4, "{purpose:?}, row {i} is too long: {end}");
                // Next to the Up key there is nothing.
                let cluster = i == 3 && purpose == Purpose::Direct { arrows: true, done: false };
                assert!(cluster || (end - total).abs() < 1e-4, "{purpose:?}, row {i} ends at {end}");
            }
            let keys: Vec<Key> = rows.iter().flatten().map(|c| c.key).collect();
            assert_eq!(keys.iter().filter(|k| matches!(k, Key::Character(_))).count(), 48);
            assert_eq!(keys.contains(&Key::Up), matches!(purpose, Purpose::Desktop | Purpose::Direct { arrows: true, .. }));
            assert!(keys.contains(&Key::Done) != keys.contains(&Key::Hide), "{purpose:?} can be closed in one way");
            // The Up key is above the Down key.
            if let Some(up) = rows[3].iter().find(|c| c.key == Key::Up) {
                assert_eq!(rows[4].iter().find(|c| c.key == Key::Down).map(|c| c.x), Some(up.x));
            }
        }
    }

    #[test]
    fn shift_holds_for_one_key_or_until_it_is_let_go() {
        let mut keyboard = Keyboard::default();
        assert_eq!(keyboard.write(A).as_deref(), Some("a"));
        assert_eq!(keyboard.write(Key::Shift), None);
        assert_eq!(keyboard.write(A).as_deref(), Some("A"));
        assert_eq!(keyboard.write(A).as_deref(), Some("a"));
        keyboard.write(Key::Shift);
        keyboard.write(Key::Shift);
        assert_eq!((keyboard.write(A).as_deref(), keyboard.write(A).as_deref()), (Some("A"), Some("A")));
        keyboard.write(Key::ShiftLock);
        assert_eq!(keyboard.write(A).as_deref(), Some("a"));
    }

    #[test]
    fn what_is_no_character_is_written_as_programs_expect_it() {
        let mut keyboard = Keyboard::default();
        let mut write = |key| keyboard.write(key).unwrap_or_default();
        assert_eq!((write(Key::Backspace).as_str(), write(Key::Enter).as_str(), write(Key::Space).as_str()), ("\u{8}", "\n", " "));
        assert_eq!([Key::Up, Key::Down, Key::Right, Key::Left].map(&mut write), ["\u{1b}[A", "\u{1b}[B", "\u{1b}[C", "\u{1b}[D"]);
        assert_eq!(write(Key::Escape) + &write(Key::Hide), "");
    }

    #[test]
    fn accents_wait_for_their_letters() {
        let mut keyboard = Keyboard::default();
        let dead = Glyph { text: "´".into(), dead: true };
        keyboard.layout.keys.insert(0x0D, [dead, Glyph::default(), Glyph::default(), Glyph::default()]);
        let accent = Key::Character(0x0D);
        assert_eq!(keyboard.write(accent), None);
        assert!(keyboard.is_on(accent), "the user sees that it waits");
        assert_eq!(keyboard.write(Key::Character(0x12)).as_deref(), Some("é"));
        assert!(!keyboard.is_on(accent));
        keyboard.write(accent);
        assert_eq!(keyboard.write(Key::Character(0x2F)).as_deref(), Some("´v"), "there is no v with one");
        keyboard.write(accent);
        assert_eq!(keyboard.write(Key::Space).as_deref(), Some("´"));
        keyboard.write(accent);
        assert_eq!(keyboard.write(accent).as_deref(), Some("´"));
        keyboard.write(accent);
        assert_eq!(keyboard.write(Key::Backspace), None, "only the accent is gone");
        assert_eq!(with_accent('"', "u"), "ü");
        assert_eq!(with_accent('~', "N"), "Ñ");
    }

    #[test]
    fn the_pc_gets_what_a_real_keyboard_would_send() {
        let mut keyboard = Keyboard::default();
        let plain = |code, down| Stroke { code, extended: false, down };
        assert_eq!(keyboard.strike(A), [plain(0x1E, true), plain(0x1E, false)]);
        assert!(keyboard.strike(Key::Control).is_empty() && keyboard.strike(Key::Shift).is_empty());
        let held = keyboard.strike(Key::Escape);
        assert_eq!(held, [plain(0x1D, true), plain(0x2A, true), plain(0x01, true), plain(0x01, false), plain(0x2A, false), plain(0x1D, false)]);
        assert_eq!(keyboard.strike(A).len(), 2, "they are let go");

        keyboard.strike(Key::Function);
        assert_eq!(keyboard.strike(Key::Character(0x02))[0].code, 0x3B, "F1");
        assert_eq!(keyboard.strike(Key::Character(0x0D))[0].code, 0x58, "F12");
        assert_eq!(keyboard.strike(Key::Left)[0], Stroke { code: 0x47, extended: true, down: true }, "Home");
    }

    #[test]
    fn the_windows_key_works_alone_and_with_others() {
        let mut keyboard = Keyboard::default();
        let windows = |down| Stroke { code: 0x5B, extended: true, down };
        assert!(keyboard.strike(Key::Windows).is_empty());
        assert_eq!(keyboard.strike(Key::Windows), [windows(true), windows(false)]);
        assert!(!keyboard.is_on(Key::Windows));
        keyboard.strike(Key::Windows);
        let strokes = keyboard.strike(A);
        assert_eq!((strokes.len(), strokes[0], strokes[3]), (4, windows(true), windows(false)));
        // Whatever goes down comes up again.
        for key in [Key::Control, Key::Alt, Key::AltGr, Key::Windows, Key::Shift] {
            keyboard.strike(key);
        }
        let strokes = keyboard.strike(Key::Delete);
        for stroke in strokes.iter().filter(|s| s.down) {
            assert!(strokes.contains(&Stroke { down: false, ..*stroke }), "{stroke:?}");
        }
        assert_eq!(strokes.len(), 12);
    }

    #[test]
    fn windows_tells_what_the_active_layout_writes() {
        let layout = Layout::read(Layout::active());
        // Every layout has digits, with or without Shift.
        let digit = |code| [false, true].iter().any(|shift| layout.glyph(code, *shift, false).text.chars().any(|c| c.is_numeric()));
        assert!(digit(0x02) && digit(0x0B), "{layout:?}");
        assert!(!layout.glyph(0x1E, false, false).text.is_empty());
        // Reading doesn't leave an accent behind.
        assert_eq!(layout, Layout::read(Layout::active()));
    }
}
