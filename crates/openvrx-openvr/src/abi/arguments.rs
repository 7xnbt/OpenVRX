//! What methods get and return, in the program's memory and in Rust.

use std::ffi::{c_char, c_void, CStr};

/// Longest text taken from a program.  OpenVR's own limits are far below.
const LONGEST_TEXT: usize = 1 << 20;

/// A type a method can have as an argument.
///
/// # Safety
/// `Raw` must be passed exactly like the argument in OpenVR's headers: the
/// same size, and a `float` as an `f32`.
pub unsafe trait Argument {
    /// The argument as it arrives.
    type Raw;

    /// Make something safer of it.
    ///
    /// # Safety
    /// `raw` is what a program passed for an argument of this type.
    unsafe fn from_raw(raw: Self::Raw) -> Self;
}

macro_rules! passed_as_they_are {
    ($($type:ty),* $(,)?) => {$(
        // SAFETY: it is the type of the header itself.
        unsafe impl Argument for $type {
            type Raw = Self;
            unsafe fn from_raw(raw: Self) -> Self {
                raw
            }
        }
    )*};
}

passed_as_they_are!(i32, u32, u64, f32, u16);

// SAFETY: a pointer is a pointer.
unsafe impl<T> Argument for *const T {
    type Raw = Self;
    unsafe fn from_raw(raw: Self) -> Self {
        raw
    }
}

// SAFETY: a pointer is a pointer.
unsafe impl<T> Argument for *mut T {
    type Raw = Self;
    unsafe fn from_raw(raw: Self) -> Self {
        raw
    }
}

// SAFETY: C++ passes a `bool` as one byte; the rest of the register can hold
// anything.
unsafe impl Argument for bool {
    type Raw = u8;
    unsafe fn from_raw(raw: u8) -> Self {
        raw != 0
    }
}

/// Text a program passed: a `const char *`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Text(Option<String>);

// SAFETY: a pointer is a pointer.
unsafe impl Argument for Text {
    type Raw = *const c_char;
    unsafe fn from_raw(raw: *const c_char) -> Self {
        if raw.is_null() {
            return Self(None);
        }
        // SAFETY: programs pass text that ends with a zero.
        let bytes = unsafe { CStr::from_ptr(raw) }.to_bytes();
        Self(Some(String::from_utf8_lossy(&bytes[..bytes.len().min(LONGEST_TEXT)]).into_owned()))
    }
}

impl Text {
    /// The text; `None` when the program passed no address.
    pub fn get(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// The text, empty without one.
    pub fn or_empty(&self) -> &str {
        self.get().unwrap_or_default()
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self(Some(text.to_owned()))
    }
}

/// Where a program wants a value written.  It may not want it.
///
/// Values are written whole, so `T` must be as large as the program's
/// version of the type; where programs pass a size, use
/// [`Out::write_bytes`].
#[derive(Debug)]
#[repr(transparent)]
pub struct Out<T>(*mut T);

impl<T> Clone for Out<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Out<T> {}

// SAFETY: a pointer is a pointer.
unsafe impl<T> Argument for Out<T> {
    type Raw = *mut T;
    unsafe fn from_raw(raw: *mut T) -> Self {
        Self(raw)
    }
}

impl<T> Out<T> {
    /// For tests and for functions that share their work.
    ///
    /// # Safety
    /// The address must be null, or good for writing a `T` (or as much as the
    /// functions below are told) for as long as this is used.
    pub unsafe fn new(address: *mut T) -> Self {
        Self(address)
    }

    /// For nobody.
    pub fn nowhere() -> Self {
        Self(std::ptr::null_mut())
    }

    /// Whether the program wants it.
    pub fn is_wanted(&self) -> bool {
        !self.0.is_null()
    }

    /// Write it, if it is wanted.
    pub fn write(&self, value: T) {
        if self.is_wanted() {
            // SAFETY: the program passed the address of such a value.  It may
            // not be aligned as Rust wants it.
            unsafe { self.0.write_unaligned(value) };
        }
    }

    /// What is there.
    pub fn read(&self) -> Option<T>
    where
        T: Copy,
    {
        // SAFETY: as above; every caller asks this only of values that the
        // program filled in.
        self.is_wanted().then(|| unsafe { self.0.read_unaligned() })
    }

    /// Write the beginning of a structure: `size` bytes, as many as the
    /// program says it has room for.  What it has room for beyond the
    /// structure is left alone.
    pub fn write_bytes(&self, value: &T, size: usize)
    where
        T: Copy,
    {
        if self.is_wanted() {
            let size = size.min(size_of::<T>());
            // SAFETY: the program has room for `size` bytes, and `value` has
            // as many.
            unsafe { std::ptr::copy_nonoverlapping((value as *const T).cast::<u8>(), self.0.cast::<u8>(), size) };
        }
    }

    /// Write an array: as many values as there are, at most `room`.
    pub fn write_all(&self, values: impl IntoIterator<Item = T>, room: usize) -> usize {
        if !self.is_wanted() {
            return 0;
        }
        let mut written = 0;
        for value in values.into_iter().take(room) {
            // SAFETY: the program has room for this many values.
            unsafe { self.0.add(written).write_unaligned(value) };
            written += 1;
        }
        written
    }

    /// The address.
    pub fn address(&self) -> *mut T {
        self.0
    }
}

impl Out<c_char> {
    /// Write text with a zero at the end into a buffer of `room` bytes, the
    /// way OpenVR does: returns how many bytes it takes, and writes nothing
    /// (but an empty text) when that is more than there is room for.
    pub fn write_text(&self, text: &str, room: u32) -> u32 {
        // C can't have more.
        let text = text.split('\0').next().unwrap_or_default();
        let needed = text.len() + 1;
        if self.is_wanted() && room > 0 {
            // SAFETY: the buffer has `room` bytes.
            unsafe {
                if needed <= room as usize {
                    std::ptr::copy_nonoverlapping(text.as_ptr(), self.0.cast::<u8>(), text.len());
                    self.0.add(text.len()).write(0);
                } else {
                    self.0.write(0);
                }
            }
        }
        u32::try_from(needed).unwrap_or(u32::MAX)
    }
}

impl Out<c_char> {
    /// Write text with a zero at the end into a buffer of `room` bytes, for
    /// the methods that cut it off when there is more.  Returns how many
    /// bytes all of it takes.
    pub fn write_text_cut(&self, text: &str, room: u32) -> u32 {
        let text = text.split('\0').next().unwrap_or_default();
        let mut end = text.len().min((room as usize).saturating_sub(1));
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.write_text(&text[..end], room);
        u32::try_from(text.len() + 1).unwrap_or(u32::MAX)
    }
}

/// A structure or an array a program passes.  It may have passed nothing.
#[derive(Debug, Clone, Copy)]
#[repr(transparent)]
pub struct In<T>(*const T);

// SAFETY: a pointer is a pointer.
unsafe impl<T> Argument for In<T> {
    type Raw = *const T;
    unsafe fn from_raw(raw: *const T) -> Self {
        Self(raw)
    }
}

impl<T: Copy> In<T> {
    /// For functions that share their work.
    ///
    /// # Safety
    /// The address must be null, or that of a `T` for as long as this is
    /// used.
    pub unsafe fn new(address: *const T) -> Self {
        Self(address)
    }

    /// The structure.
    pub fn read(&self) -> Option<T> {
        // SAFETY: the program passed the address of such a structure.
        (!self.0.is_null()).then(|| unsafe { self.0.read_unaligned() })
    }

    /// The array, of `count` elements.
    pub fn read_all(&self, count: usize) -> Vec<T> {
        if self.0.is_null() {
            return Vec::new();
        }
        // SAFETY: the program says that there are as many.
        (0..count).map(|i| unsafe { self.0.add(i).read_unaligned() }).collect()
    }

    /// The address.
    pub fn address(&self) -> *const T {
        self.0
    }
}

/// A type a method can return in a register.
///
/// # Safety
/// `Raw` must be returned exactly like the type in OpenVR's headers.
pub unsafe trait Answer {
    /// What the program gets.
    type Raw;

    /// Turn it into that.
    fn into_raw(self) -> Self::Raw;

    /// The answer when the call can't be served at all.
    fn failed() -> Self;
}

macro_rules! returned_as_they_are {
    ($($type:ty = $failed:expr),* $(,)?) => {$(
        // SAFETY: it is the type of the header itself.
        unsafe impl Answer for $type {
            type Raw = Self;
            fn into_raw(self) -> Self {
                self
            }
            fn failed() -> Self {
                $failed
            }
        }
    )*};
}

returned_as_they_are!(() = (), bool = false, i32 = 0, u32 = 0, u64 = 0, f32 = 0.0, *mut c_void = std::ptr::null_mut());

/// A name that a method returns: text that stays where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name(pub &'static CStr);

// SAFETY: a `const char *`.
unsafe impl Answer for Name {
    type Raw = *const c_char;
    fn into_raw(self) -> *const c_char {
        self.0.as_ptr()
    }
    fn failed() -> Self {
        Self(c"")
    }
}

/// An error code of an interface: a C enumeration.
macro_rules! error_codes {
    ($(#[$doc:meta])* $vis:vis struct $name:ident, failed = $failed:ident { $($(#[$note:meta])* $code:ident = $number:expr),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(transparent)]
        $vis struct $name(pub i32);

        impl $name {
            $($(#[$note])* pub const $code: Self = Self($number);)*
        }

        // SAFETY: an enumeration is returned like an `int`.
        unsafe impl $crate::abi::Answer for $name {
            type Raw = i32;
            fn into_raw(self) -> i32 {
                self.0
            }
            fn failed() -> Self {
                Self::$failed
            }
        }
    };
}
pub(crate) use error_codes;

/// A structure a method can return.  It must be `repr(C)` with the fields of
/// the header: on Linux their types decide which registers it comes in.
pub trait StructAnswer: Copy {
    /// The answer when the call can't be served at all.
    fn failed() -> Self;
}

/// Put a structure where the caller wants it, and return the address as the
/// caller expects.
///
/// # Safety
/// `result` is null or good for writing a `T`.
#[cfg(windows)]
pub unsafe fn store<T>(result: *mut T, value: T) -> *mut T {
    if !result.is_null() {
        // SAFETY: see above.
        unsafe { result.write_unaligned(value) };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_written_whole_or_not_at_all() {
        let mut buffer = [1 as c_char; 8];
        // SAFETY: the buffer outlives it.
        let out = unsafe { Out::new(buffer.as_mut_ptr()) };
        assert_eq!(out.write_text("seven!!", 8), 8);
        // SAFETY: there is a zero at the end now.
        assert_eq!(unsafe { CStr::from_ptr(buffer.as_ptr()) }, c"seven!!");
        assert_eq!(out.write_text("eight!!!", 8), 9);
        assert_eq!(buffer[0], 0, "nothing that looks like an answer");
        assert_eq!(out.write_text("x", 0), 2);
        assert_eq!(Out::<c_char>::nowhere().write_text("grüße", 100), 8);
    }

    #[test]
    fn no_more_is_written_than_there_is_room_for() {
        let mut numbers = [0u32; 4];
        // SAFETY: the array outlives it.
        let out = unsafe { Out::new(numbers.as_mut_ptr()) };
        assert_eq!(out.write_all([1, 2, 3, 4, 5], 3), 3);
        assert_eq!(numbers, [1, 2, 3, 0]);
        // SAFETY: the array has room for one of these.
        let pair = unsafe { Out::new(numbers.as_mut_ptr().cast::<[u32; 2]>()) };
        pair.write_bytes(&[8, 9], 4);
        assert_eq!(numbers, [8, 2, 3, 0]);
        pair.write_bytes(&[8, 9], 400);
        assert_eq!(numbers, [8, 9, 3, 0]);
        assert_eq!(Out::<u32>::nowhere().write_all([1], 1), 0);
        assert_eq!(Out::<u32>::nowhere().read(), None);
    }
}
