//! Linux' keyboard layouts, through libxkbcommon, which every desktop has.
//!
//! No desktop tells other programs which layout is active in the window the user
//! works with.  The one the PC was set up with is what counts here: that of the
//! environment (`XKB_DEFAULT_LAYOUT`), or what `localectl` or Debian's setup have
//! written down.

use std::ffi::CString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ptr;

use icu_normalizer::ComposingNormalizerBorrowed;
use xkbcommon_dl::{xkb_context, xkb_context_flags, xkb_keymap, xkb_keymap_compile_flags, xkb_rule_names, xkbcommon_option, XkbCommon};

use super::Glyph;

pub(super) const NAME: &str = "libxkbcommon";

/// Files with the layout, in the words of X11's configuration and of Debian's.
const FILES: [&str; 2] = ["/etc/X11/xorg.conf.d/00-keyboard.conf", "/etc/default/keyboard"];
/// A key's number is its scan code and this.
const FIRST_KEY: u32 = 8;

/// A layout and its variant, as X11 calls them: `de` and `nodeadkeys`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Names {
    layout: String,
    variant: String,
}

impl Names {
    /// The first of several layouts with its variant.
    fn first(layouts: &str, variants: &str) -> Option<Self> {
        let first = |list: &str| list.split(',').next().unwrap_or_default().trim().to_owned();
        Some(Self { layout: first(layouts), variant: first(variants) }).filter(|names| !names.layout.is_empty())
    }

    /// What a file says: `Option "XkbLayout" "de"` or `XKBLAYOUT="de"`.
    fn in_file(text: &str) -> Option<Self> {
        let value = |key: &str| {
            text.lines().map(str::trim).filter(|line| !line.starts_with('#')).find_map(|line| {
                let (before, after) = line.to_ascii_lowercase().find(key).map(|at| (line[..at].trim(), &line[at + key.len()..]))?;
                let whole = after.starts_with(['"', '=', ' ']) && (before.is_empty() || before.starts_with("Option"));
                whole.then(|| after.trim_matches(['"', '=', ' ', '\t']).to_owned())
            })
        };
        Self::first(&value("xkblayout")?, &value("xkbvariant").unwrap_or_default())
    }

    /// Those of this PC.  Without any the American layout is meant.
    fn of_user() -> Self {
        let variable = |name| std::env::var(name).unwrap_or_default();
        Self::first(&variable("XKB_DEFAULT_LAYOUT"), &variable("XKB_DEFAULT_VARIANT"))
            .or_else(|| FILES.iter().find_map(|file| Self::in_file(&std::fs::read_to_string(file).ok()?)))
            .unwrap_or_else(|| Self { layout: "us".into(), variant: String::new() })
    }
}

/// A number for the layout of this PC.
pub(super) fn active() -> isize {
    let mut hasher = DefaultHasher::new();
    Names::of_user().hash(&mut hasher);
    hasher.finish() as isize
}

/// What the keys of a layout do.
struct Keymap {
    calls: &'static XkbCommon,
    context: *mut xkb_context,
    raw: *mut xkb_keymap,
}

impl Keymap {
    fn new(names: &Names) -> Option<Self> {
        let Some(calls) = xkbcommon_option() else {
            tracing::warn!("libxkbcommon isn't installed; the American layout is shown");
            return None;
        };
        let text = |text: &str| CString::new(text).unwrap_or_default();
        let (layout, variant) = (text(&names.layout), text(&names.variant));
        let wanted = xkb_rule_names {
            rules: ptr::null(),
            model: ptr::null(),
            layout: layout.as_ptr(),
            variant: variant.as_ptr(),
            options: ptr::null(),
        };
        // SAFETY: the names outlive the call, and what isn't there is checked.
        let keymap = unsafe {
            let context = (calls.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            let mut keymap = Self { calls, context, raw: ptr::null_mut() };
            if !context.is_null() {
                keymap.raw = (calls.xkb_keymap_new_from_names)(context, &wanted, xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS);
            }
            keymap
        };
        if keymap.raw.is_null() {
            tracing::warn!(?names, "libxkbcommon doesn't know this keyboard layout; the American one is shown");
            return None;
        }
        Some(keymap)
    }

    /// What a key writes: alone, with Shift, with AltGr, with both.
    fn glyph(&self, code: u16, level: usize) -> Glyph {
        let mut found = ptr::null();
        // SAFETY: the keymap is live, and so is its list of what a key means.
        let meaning = unsafe {
            let count = (self.calls.xkb_keymap_key_get_syms_by_level)(self.raw, FIRST_KEY + u32::from(code), 0, level as u32, &mut found);
            if count < 1 || found.is_null() {
                return Glyph::default();
            }
            *found
        };
        if let Some(accent) = accent(meaning) {
            return Glyph { text: accent.into(), dead: true };
        }
        // SAFETY: a plain call.
        let letter = char::from_u32(unsafe { (self.calls.xkb_keysym_to_utf32)(meaning) });
        Glyph { text: letter.filter(|c| !c.is_control()).map(String::from).unwrap_or_default(), dead: false }
    }
}

impl Drop for Keymap {
    fn drop(&mut self) {
        // SAFETY: both were made in `new` and nobody else has them.  Nothing
        // happens to those that aren't there.
        unsafe {
            (self.calls.xkb_keymap_unref)(self.raw);
            (self.calls.xkb_context_unref)(self.context);
        }
    }
}

/// The accent of a key that waits for the next letter, from `dead_grave` on.
fn accent(meaning: u32) -> Option<char> {
    const FIRST: u32 = 0xFE50;
    const ACCENTS: [char; 13] = ['`', '´', '^', '~', '¯', '˘', '˙', '¨', '°', '˝', 'ˇ', '¸', '˛'];
    meaning.checked_sub(FIRST).and_then(|n| ACCENTS.get(n as usize)).copied()
}

/// Tells what a key (by its scan code) writes alone, with Shift, with AltGr and
/// with both.
pub(super) fn reader(_number: isize) -> Option<impl FnMut(u16, usize) -> Glyph> {
    let keymap = Keymap::new(&Names::of_user())?;
    Some(move |code, level| keymap.glyph(code, level))
}

/// A letter and the mark after it as one character, if there is such a one.
pub(super) fn composed(text: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc().normalize(text).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(layout: &str, variant: &str) -> Names {
        Names { layout: layout.into(), variant: variant.into() }
    }

    #[test]
    fn the_layout_is_found_in_the_systems_files() {
        let of_localectl = "# written by systemd\nSection \"InputClass\"\n        Identifier \"system-keyboard\"\n        MatchIsKeyboard \"on\"\n        \
                            Option \"XkbLayout\" \"de,us\"\n        Option \"XkbVariant\" \"nodeadkeys,\"\nEndSection\n";
        assert_eq!(Names::in_file(of_localectl), Some(names("de", "nodeadkeys")));
        let of_debian = "# XKBLAYOUT=\"no\"\nXKBMODEL=\"pc105\"\nXKBLAYOUT=\"fr\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\n";
        assert_eq!(Names::in_file(of_debian), Some(names("fr", "")));
        assert_eq!(Names::in_file("XKBLAYOUT=\"\"\n"), None);
        assert_eq!(Names::in_file("Section \"InputClass\"\nEndSection\n"), None);
    }

    #[test]
    fn layouts_write_what_is_on_their_keys() {
        let Some(german) = Keymap::new(&names("de", "")) else { return eprintln!("skipped: libxkbcommon or its layouts aren't installed") };
        let glyph = |code, level| german.glyph(code, level);
        let letter = |text: &str| Glyph { text: text.into(), dead: false };
        assert_eq!([0, 1, 2].map(|level| glyph(0x10, level)), ["q", "Q", "@"].map(letter));
        assert_eq!((glyph(0x15, 0), glyph(0x2C, 0), glyph(0x27, 1)), (letter("z"), letter("y"), letter("Ö")));
        assert_eq!(glyph(0x56, 0), letter("<"), "the key that only European keyboards have");
        assert_eq!(glyph(0x0D, 0), Glyph { text: "´".into(), dead: true });
        assert!(Keymap::new(&names("no such layout", "")).is_none());
    }
}
