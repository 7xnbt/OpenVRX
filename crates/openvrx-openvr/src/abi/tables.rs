//! The tables programs call through, put together when they are asked for.

use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{slots, Method};

/// An interface this library has.
#[derive(Clone, Copy)]
pub struct Interface {
    /// Its name without a number, such as `IVRSystem`.
    pub name: &'static str,
    /// Its methods, in any order.
    pub methods: &'static [Method],
}

/// The form a program wants an interface in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Form {
    /// A C++ object.
    Object,
    /// A table of functions: the program put [`TABLE_PREFIX`] before the
    /// name.
    Table,
}

/// What C and C# programs put before an interface's name.
pub const TABLE_PREFIX: &str = "FnTable:";

/// Slots every table has at least.  A program may know more methods than the
/// version it asks for had when OpenVRX learned about it: some versions grew
/// without getting another number, and C# copies as many entries as its
/// program knows.
const SLOTS: usize = 128;

/// A C++ object.  Programs only know of the first field.
#[repr(C)]
struct Object {
    methods: *const *const c_void,
    name: CString,
}

/// Addresses handed out so far, by name and form.  They are never taken
/// back: programs keep them, some beyond `VR_Shutdown`.
static BUILT: Mutex<Option<HashMap<(String, Form), usize>>> = Mutex::new(None);

fn built() -> MutexGuard<'static, Option<HashMap<(String, Form), usize>>> {
    BUILT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Split what a program asks for into the interface's name and the form.
pub fn requested(name: &str) -> (&str, Form) {
    match name.strip_prefix(TABLE_PREFIX) {
        Some(name) => (name, Form::Table),
        None => (name, Form::Object),
    }
}

/// Whether there is an interface of this name and version, in whatever form.
pub fn exists(interfaces: &[Interface], name: &str) -> bool {
    let (name, _) = requested(name);
    slots::split(name).is_some_and(|(interface, _)| interfaces.iter().any(|i| i.name == interface)) && slots::methods(name).is_some()
}

/// The interface a program asks for, such as `FnTable:IVRSystem_022`.  The
/// same name always gives the same address.
pub fn get(interfaces: &[Interface], name: &str) -> Option<*const c_void> {
    let (name, form) = requested(name);
    let mut built = built();
    let built = built.get_or_insert_with(HashMap::new);
    if let Some(address) = built.get(&(name.to_owned(), form)) {
        return Some(*address as *const c_void);
    }
    let (interface, version) = slots::split(name)?;
    let interface = interfaces.iter().find(|i| i.name == interface)?;
    let methods = entries(interface, version, &slots::methods(name)?, form);
    let table = Box::leak(methods.into_boxed_slice()).as_ptr();
    let address = match form {
        Form::Table => table.cast::<c_void>(),
        Form::Object => {
            let object = Object { methods: table, name: CString::new(name).unwrap_or_default() };
            (Box::leak(Box::new(object)) as *const Object).cast::<c_void>()
        }
    };
    built.insert((name.to_owned(), form), address as usize);
    Some(address)
}

fn entries(interface: &Interface, version: u32, names: &[&str], form: Form) -> Vec<*const c_void> {
    let mut entries = MISSING.to_vec();
    entries.resize(SLOTS.max(names.len()), MISSING[SLOTS - 1]);
    for (slot, name) in names.iter().enumerate() {
        match interface.methods.iter().find(|m| m.is(name, version)) {
            Some(method) if form == Form::Object => entries[slot] = method.object,
            Some(method) => entries[slot] = method.table,
            None => tracing::debug!(interface = interface.name, version, name, "there is no such method yet"),
        }
    }
    entries
}

/// Methods of a version that the library doesn't have.
pub fn missing(interface: &Interface, version: u32) -> Vec<&'static str> {
    let names = slots::methods(&format!("{}_{version:03}", interface.name)).unwrap_or_default();
    names.into_iter().filter(|name| !interface.methods.iter().any(|m| m.is(name, version))).collect()
}

/// What a program calls that calls a method which isn't there.  The answer
/// is 0, whatever the type, and nothing is written anywhere.
extern "system" fn no_such_method<const SLOT: usize>(first: *const c_void) -> usize {
    static LOGGED: [AtomicU64; SLOTS.div_ceil(64)] = [const { AtomicU64::new(0) }; SLOTS.div_ceil(64)];
    let bit = 1 << (SLOT % 64);
    if LOGGED[SLOT / 64].fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        let object = built().iter().flatten().any(|((_, form), address)| *form == Form::Object && *address == first as usize);
        // SAFETY: it is one of the objects made above, which stay forever.
        let name = if object { unsafe { (*first.cast::<Object>()).name.to_string_lossy().into_owned() } } else { "some interface".into() };
        tracing::warn!("the program called method {SLOT} of {name}, which OpenVRX doesn't have");
    }
    0
}

macro_rules! missing_methods {
    ($($sixteen:literal)*) => {
        [$(
            no_such_method::<{ $sixteen * 16 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 1 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 2 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 3 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 4 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 5 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 6 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 7 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 8 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 9 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 10 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 11 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 12 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 13 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 14 }> as *const c_void,
            no_such_method::<{ $sixteen * 16 + 15 }> as *const c_void,
        )*]
    };
}

const MISSING: [*const c_void; SLOTS] = missing_methods!(0 1 2 3 4 5 6 7);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{method, method_returning_struct, In, Out, StructAnswer};
    use crate::program::Program;

    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    #[repr(C)]
    struct Four([f32; 4]);

    impl StructAnswer for Four {
        fn failed() -> Self {
            Self([-1.0; 4])
        }
    }

    fn mixed(_: &Program, whole: u32, part: f32, flag: bool, out: Out<f32>) -> bool {
        out.write(whole as f32 + part);
        flag
    }

    fn structure(_: &Program, whole: u32, part: f32, list: In<u32>) -> Four {
        Four([whole as f32, part, list.read_all(2).iter().sum::<u32>() as f32, 0.0])
    }

    fn panics(_: &Program) -> i32 {
        panic!("on purpose")
    }

    const METHODS: &[Method] = &[
        method("GetLastPoses", mixed),
        method_returning_struct("WaitGetPoses", structure),
        method("SetTrackingSpace", panics).until(19),
        method("GetTrackingSpace", panics).since(21),
    ];
    const INTERFACES: &[Interface] = &[Interface { name: "IVRCompositor", methods: METHODS }];

    #[test]
    fn the_same_name_gives_the_same_address() {
        let get = |name| get(INTERFACES, name);
        let object = get("IVRCompositor_022").unwrap();
        assert_eq!(get("IVRCompositor_022"), Some(object));
        let table = get("FnTable:IVRCompositor_022").unwrap();
        assert_ne!(table, object);
        assert_ne!(get("IVRCompositor_026").unwrap(), object, "versions have tables of their own");
        for unknown in ["IVRCompositor_999", "IVRCompositor", "IVRSystem_022", "FnTable:", "", "fntable:IVRCompositor_022"] {
            assert_eq!(get(unknown), None, "{unknown}");
            assert!(!exists(INTERFACES, unknown), "{unknown}");
        }
        assert!(exists(INTERFACES, "IVRCompositor_022") && exists(INTERFACES, "FnTable:IVRCompositor_022"));
    }

    #[test]
    fn versions_choose_their_methods() {
        let find = |name: &str, version| METHODS.iter().any(|m| m.is(name, version));
        assert!(find("SetTrackingSpace", 19) && !find("SetTrackingSpace", 20));
        assert!(!find("GetTrackingSpace", 20) && find("GetTrackingSpace", 21));
        assert!(missing(&INTERFACES[0], 22).contains(&"Submit") && !missing(&INTERFACES[0], 22).contains(&"WaitGetPoses"));
    }

    /// Calls the way programs do, while there is no VR program: every
    /// answer has to be the one for failure, and nothing may crash.
    #[test]
    fn calls_without_a_program_fail_properly() {
        type ObjectMethods = *const [*const c_void; SLOTS];
        let object = get(INTERFACES, "IVRCompositor_019").unwrap() as *mut c_void;
        // SAFETY: an object begins with the address of its table, whose
        // entries have the signatures used here.
        unsafe {
            let methods = *object.cast::<ObjectMethods>();
            let mut out = 7.0f32;
            let last: extern "system" fn(*mut c_void, u32, f32, u8, *mut f32) -> bool = std::mem::transmute((*methods)[3]);
            assert!(!last(object, 1, 0.5, 1, &mut out));
            assert_eq!(out, 7.0);
            #[cfg(windows)]
            {
                let mut four = Four::default();
                let wait: extern "system" fn(*mut c_void, *mut Four, u32, f32, *const u32) -> *mut Four = std::mem::transmute((*methods)[2]);
                assert_eq!(wait(object, &mut four, 1, 0.5, std::ptr::null()), &mut four as *mut Four);
                assert_eq!(four, Four::failed());
            }
            #[cfg(not(windows))]
            {
                let wait: extern "C" fn(*mut c_void, u32, f32, *const u32) -> Four = std::mem::transmute((*methods)[2]);
                assert_eq!(wait(object, 1, 0.5, std::ptr::null()), Four::failed());
            }
            let none: extern "system" fn(*mut c_void) -> usize = std::mem::transmute((*methods)[5]);
            assert_eq!(none(object), 0, "a method that isn't there");

            let table = get(INTERFACES, "FnTable:IVRCompositor_019").unwrap().cast::<[*const c_void; SLOTS]>();
            #[cfg(windows)]
            {
                let wait: extern "system" fn(*mut Four, u32, f32, *const u32) -> *mut Four = std::mem::transmute((*table)[2]);
                let mut four = Four::default();
                wait(&mut four, 1, 0.5, std::ptr::null());
                assert_eq!(four, Four::failed());
            }
            #[cfg(not(windows))]
            {
                let wait: extern "C" fn(u32, f32, *const u32) -> Four = std::mem::transmute((*table)[2]);
                assert_eq!(wait(1, 0.5, std::ptr::null()), Four::failed());
            }
        }
    }
}
