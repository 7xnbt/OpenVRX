//! The border between the program and this library.
//!
//! Everything a program passes is looked at here before the rest of the
//! library believes it: null pointers, missing types, strings without an
//! end.  Nothing that goes wrong on this side leaves as a panic.

use std::ffi::{c_char, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::error::{advise, report, Failure, Outcome};
use crate::sys::*;

/// No honest program links more structures together.
const MAX_CHAIN: usize = 64;

/// Run the body of an entry function: failures become codes and are told,
/// panics stay here.
pub fn guard(function: &'static str, body: impl FnOnce() -> Outcome) -> XrResult {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(code)) => {
            tracing::trace!("{function}: {code}");
            code
        }
        Ok(Err(failure)) => {
            report(function, &failure);
            failure.code
        }
        Err(panic) => {
            let text = panic
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no details".into());
            let failure = Failure::new(XrResult::ERROR_RUNTIME_FAILURE, format!("a mistake in OpenVRX: {text}"));
            report(function, &failure);
            failure.code
        }
    }
}

fn null(name: &str) -> Failure {
    Failure::invalid(format!("{name} is null"))
}

/// A structure the program fills in.
///
/// # Safety
/// `pointer` must be null or point to at least a [`XrBaseStructure`], and to
/// a whole `T` if its type says so.
pub unsafe fn input<'a, T: Structure>(pointer: *const T, name: &str) -> Outcome<&'a T> {
    // SAFETY: every structure starts with these two members.
    let base = unsafe { pointer.cast::<XrBaseStructure>().as_ref() }.ok_or_else(|| null(name))?;
    if base.ty != T::TYPE {
        return Err(Failure::invalid(format!("{name} has the type {} instead of {}", base.ty, T::TYPE)));
    }
    // SAFETY: not null, and the program says that it is a `T`.
    Ok(unsafe { &*pointer })
}

/// Like [`input`] for structures a program may leave out.
///
/// # Safety
/// As for [`input`].
pub unsafe fn optional_input<'a, T: Structure>(pointer: *const T, name: &str) -> Outcome<Option<&'a T>> {
    if pointer.is_null() {
        return Ok(None);
    }
    // SAFETY: passed on to the caller.
    unsafe { input(pointer, name) }.map(Some)
}

/// A structure this library fills in.
///
/// Some programs forget to set the type.  Other runtimes let them, so they
/// get their answer here too, but without anything that hangs on `next`:
/// that is probably not set either.
///
/// # Safety
/// `pointer` must be null or point to a `T`.
pub unsafe fn output<'a, T: Structure>(pointer: *mut T, function: &'static str, name: &str) -> Outcome<&'a mut T> {
    // SAFETY: every structure starts with these two members.
    let base = unsafe { pointer.cast::<XrBaseStructure>().as_mut() }.ok_or_else(|| null(name))?;
    if base.ty != T::TYPE {
        let text = format!("{name} has the type {} instead of {}; what it points to with `next` is ignored", base.ty, T::TYPE);
        advise(function, T::NAME, &text);
        base.ty = T::TYPE;
        base.next = std::ptr::null_mut();
    }
    // SAFETY: not null, the caller vouches for the rest, and `base` isn't
    // used any more.
    Ok(unsafe { &mut *pointer })
}

/// A value this library fills in.
pub struct Out<T>(*mut T);

impl<T> Out<T> {
    /// # Safety
    /// `pointer` must be null or point to room for a `T` as long as this
    /// object lives.
    pub unsafe fn new(pointer: *mut T, name: &str) -> Outcome<Self> {
        if pointer.is_null() {
            return Err(null(name));
        }
        Ok(Self(pointer))
    }

    /// Give it a value.
    pub fn set(&self, value: T) {
        // SAFETY: promised in `new`.
        unsafe { self.0.write(value) };
    }
}

/// An array the program passes.
///
/// # Safety
/// `pointer` must be null or point to `count` elements.
pub unsafe fn list<'a, T>(pointer: *const T, count: u32, name: &str) -> Outcome<&'a [T]> {
    if count == 0 {
        return Ok(&[]);
    }
    if pointer.is_null() {
        return Err(null(name));
    }
    // SAFETY: the caller vouches for it.
    Ok(unsafe { std::slice::from_raw_parts(pointer, count as usize) })
}

/// The first structure of type `T` among those that hang on `next`.
///
/// # Safety
/// `next` must be null or start a chain of structures as the specification
/// describes it.
pub unsafe fn find<'a, T: Structure>(next: *const c_void) -> Option<&'a T> {
    // SAFETY: passed on to the caller; nothing is written.
    unsafe { find_raw::<T>(next.cast_mut()) }.map(|found| unsafe { &*found })
}

/// Like [`find`], for a structure this library fills in.
///
/// # Safety
/// As for [`find`], and the structures must not be in use elsewhere.
pub unsafe fn find_mut<'a, T: Structure>(next: *mut c_void) -> Option<&'a mut T> {
    // SAFETY: passed on to the caller.
    unsafe { find_raw::<T>(next) }.map(|found| unsafe { &mut *found })
}

unsafe fn find_raw<T: Structure>(next: *mut c_void) -> Option<*mut T> {
    let mut next = next.cast::<XrBaseStructure>();
    for _ in 0..MAX_CHAIN {
        // SAFETY: the chain consists of structures that start like this.
        let base = unsafe { next.as_ref() }?;
        if base.ty == T::TYPE {
            return Some(next.cast());
        }
        next = base.next.cast();
    }
    None
}

/// Answer a question for a list: how long it is, and its elements if there
/// is room for them.
///
/// # Safety
/// `count` must be null or point to a number, and `room` must be null or
/// have room for `capacity` elements.
pub unsafe fn enumerate<T: Copy>(values: &[T], capacity: u32, count: *mut u32, room: *mut T) -> Outcome {
    // SAFETY: passed on to the caller.
    if unsafe { room_for(values.len(), capacity, count, room) }? {
        // SAFETY: `room_for` found enough room.
        unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), room, values.len()) };
    }
    Ok(XrResult::SUCCESS)
}

/// The same for structures, of which `fill` sets all but type and `next`.
///
/// # Safety
/// As for [`enumerate`].
pub unsafe fn enumerate_structures<T: Structure, V>(
    values: &[V],
    (capacity, count, room): (u32, *mut u32, *mut T),
    function: &'static str,
    fill: impl Fn(&V, &mut T),
) -> Outcome {
    // SAFETY: passed on to the caller.
    if unsafe { room_for(values.len(), capacity, count, room) }? {
        for (i, value) in values.iter().enumerate() {
            // SAFETY: `room_for` found enough room.
            let structure = unsafe { output(room.add(i), function, "an element of the list") }?;
            fill(value, structure);
        }
    }
    Ok(XrResult::SUCCESS)
}

/// Whether the elements are wanted, after the number has been told.
unsafe fn room_for<T>(needed: usize, capacity: u32, count: *mut u32, room: *mut T) -> Outcome<bool> {
    let needed = needed as u32;
    // SAFETY: passed on to the caller.
    unsafe { Out::new(count, "the pointer to the count") }?.set(needed);
    if capacity == 0 {
        return Ok(false);
    }
    if capacity < needed {
        let text = format!("there is room for {capacity}, {needed} are needed");
        return Err(Failure::new(XrResult::ERROR_SIZE_INSUFFICIENT, text));
    }
    if room.is_null() && needed > 0 {
        return Err(null("the buffer"));
    }
    Ok(needed > 0)
}

/// Answer a question for a text.  The count includes the terminator.
///
/// # Safety
/// As for [`enumerate`].
pub unsafe fn enumerate_text(text: &str, capacity: u32, count: *mut u32, room: *mut c_char) -> Outcome {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    // SAFETY: passed on to the caller.
    unsafe { enumerate(&bytes, capacity, count, room.cast()) }
}

/// Write a text with its terminator into an array of `N` bytes, shortened
/// at the end of a character if need be.
pub fn write_text<const N: usize>(room: &mut [u8; N], text: &str) {
    let mut end = text.len().min(N - 1);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    *room = [0; N];
    room[..end].copy_from_slice(&text.as_bytes()[..end]);
}

/// A text of at most `limit` bytes including the terminator.
///
/// # Safety
/// `pointer` must be null or point to a text with a terminator, or to at
/// least `limit` bytes.
pub unsafe fn text<'a>(pointer: *const c_char, limit: usize, name: &str) -> Outcome<&'a str> {
    if pointer.is_null() {
        return Err(null(name));
    }
    let start = pointer.cast::<u8>();
    for length in 0..limit {
        // SAFETY: no byte after the terminator or the limit is read.
        if unsafe { *start.add(length) } == 0 {
            // SAFETY: these bytes were just read.
            let bytes = unsafe { std::slice::from_raw_parts(start, length) };
            return std::str::from_utf8(bytes).map_err(|_| Failure::invalid(format!("{name} is not UTF-8")));
        }
    }
    Err(Failure::invalid(format!("{name} is longer than {} characters", limit - 1)))
}

/// A text in an array inside a structure.
pub fn fixed_text<'a, const N: usize>(bytes: &'a [u8; N], name: &str) -> Outcome<&'a str> {
    let end = bytes.iter().position(|b| *b == 0).ok_or_else(|| Failure::invalid(format!("{name} has no end")))?;
    std::str::from_utf8(&bytes[..end]).map_err(|_| Failure::invalid(format!("{name} is not UTF-8")))
}

/// Yes or no as the interface writes it.
pub fn truth(value: bool) -> XrBool32 {
    if value {
        XR_TRUE
    } else {
        XR_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_stays_inside() {
        let code = guard("xrTest", || panic!("{} is broken", "this"));
        assert_eq!(code, XrResult::ERROR_RUNTIME_FAILURE);
        assert_eq!(guard("xrTest", || Ok(XrResult::FRAME_DISCARDED)), XrResult::FRAME_DISCARDED);
        assert_eq!(guard("xrTest", || Err(Failure::invalid("no"))), XrResult::ERROR_VALIDATION_FAILURE);
    }

    #[test]
    fn structures_are_found_behind_unknown_ones() {
        let mut bias = XrCompositionLayerColorScaleBiasKHR::default();
        bias.color_scale.r = 0.5;
        let mut unknown = XrBaseStructure { ty: XrStructureType(4711), next: (&raw mut bias).cast() };
        let first = XrViewState { next: (&raw mut unknown).cast(), ..Default::default() };
        // SAFETY: the chain above is well-formed.
        unsafe {
            assert_eq!(find::<XrCompositionLayerColorScaleBiasKHR>(first.next).unwrap().color_scale.r, 0.5);
            assert!(find::<XrCompositionLayerDepthInfoKHR>(first.next).is_none());
            assert!(find::<XrCompositionLayerDepthInfoKHR>(std::ptr::null()).is_none());
        }
    }

    #[test]
    fn a_chain_that_bites_its_tail_ends_anyway() {
        let mut ring = XrBaseStructure { ty: XrStructureType(4711), next: std::ptr::null_mut() };
        ring.next = (&raw mut ring).cast();
        // SAFETY: the chain never leaves the one structure.
        assert!(unsafe { find::<XrViewState>(ring.next) }.is_none());
    }

    #[test]
    fn lists_are_asked_for_in_two_calls() {
        let values = [7u32, 8, 9];
        let (mut count, mut room) = (99, [0u32; 4]);
        // SAFETY: all pointers have the room that is claimed.
        unsafe {
            assert_eq!(enumerate(&values, 0, &mut count, std::ptr::null_mut()), Ok(XrResult::SUCCESS));
            assert_eq!(count, 3);
            let short = enumerate(&values, 2, &mut count, room.as_mut_ptr()).unwrap_err();
            assert_eq!((short.code, count, room), (XrResult::ERROR_SIZE_INSUFFICIENT, 3, [0; 4]));
            assert_eq!(enumerate(&values, 4, &mut count, room.as_mut_ptr()), Ok(XrResult::SUCCESS));
            assert_eq!((count, room), (3, [7, 8, 9, 0]));
            assert!(enumerate(&values, 4, &mut count, std::ptr::null_mut()).is_err());
            assert!(enumerate(&values, 4, std::ptr::null_mut(), room.as_mut_ptr()).is_err());
        }
    }

    #[test]
    fn a_forgotten_type_is_forgiven_where_we_write() {
        let mut view = XrView { ty: XrStructureType::UNKNOWN, next: 0xdead_0000 as *mut c_void, ..Default::default() };
        // SAFETY: the pointers are valid; `next` isn't followed.
        unsafe {
            let view = output(&mut view, "xrTest", "view").unwrap();
            assert_eq!(view.ty, XrStructureType::VIEW);
            assert!(view.next.is_null());
            assert!(input(&XrSystemGetInfo { ty: XrStructureType::VIEW, ..Default::default() }, "getInfo").is_err());
            assert!(input::<XrSystemGetInfo>(std::ptr::null(), "getInfo").is_err());
            assert!(optional_input::<XrFrameWaitInfo>(std::ptr::null(), "frameWaitInfo").unwrap().is_none());
        }
    }

    #[test]
    fn texts_are_read_up_to_their_end_and_no_further() {
        let mut room = [1u8; 8];
        write_text(&mut room, "grün und lang");
        assert_eq!(fixed_text(&room, "x").unwrap(), "grün u", "seven bytes and the end");
        write_text(&mut room, "123456ü");
        assert_eq!(fixed_text(&room, "x").unwrap(), "123456", "no half characters");
        assert!(fixed_text(&[b'a'; 4], "x").is_err());
        assert!(fixed_text(&[0xff, 0], "x").is_err());
        // SAFETY: both texts have a terminator.
        unsafe {
            assert_eq!(text(c"/user/hand/left".as_ptr(), 256, "path").unwrap(), "/user/hand/left");
            assert!(text(c"too long".as_ptr(), 4, "path").is_err());
            assert!(text(std::ptr::null(), 4, "path").is_err());
        }
    }
}
