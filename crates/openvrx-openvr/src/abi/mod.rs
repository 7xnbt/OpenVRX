//! Rust functions as the methods programs call.
//!
//! Programs get an interface in one of two forms.  C++ programs get an
//! object whose first field points to a table of functions, and every call
//! passes the object first.  Programs in C# or C get the table of functions
//! itself, and calls pass nothing in addition.
//!
//! Methods that return a structure are where the systems differ.  Visual C++
//! always wants the address for the result, after the object, and gets it
//! back.  On Linux the address comes before the object, and a structure of up
//! to 16 bytes needs none because it is returned in registers; that is what
//! Rust's own `extern "C"` does with a `repr(C)` structure.
//!
//! An interface here is a list of [`Method`]s, made of ordinary Rust
//! functions:
//!
//! ```ignore
//! fn get_event_type_name(_: &Program, kind: u32) -> Name { ... }
//!
//! pub const METHODS: &[Method] = &[
//!     method("GetEventTypeNameFromEnum", get_event_type_name),
//!     method_returning_struct("GetProjectionMatrix", get_projection_matrix),
//!     // The first that fits counts, so those for some versions come first.
//!     method("SetOverlayFlag", set_overlay_flag_by_index).until(20),
//!     method("SetOverlayFlag", set_overlay_flag),
//! ];
//! ```
//!
//! The compiler derives from a function's arguments both forms in which it
//! can be called.  Each call is guarded: a panic doesn't reach the program,
//! and while there is no [`Program`] (before `Init`, after `Cleanup`) the
//! answer is the failure that fits the type of the answer.
//!
//! [`tables`] puts the methods in the order each version has them.

mod arguments;
mod guard;
pub mod slots;
pub mod tables;

use std::ffi::c_void;

pub(crate) use arguments::error_codes;
pub use arguments::{Answer, Argument, In, Name, Out, StructAnswer, Text};
pub use guard::{calls_in_progress, guarded};

use crate::program::Program;

/// A method of an interface.
#[derive(Clone, Copy)]
pub struct Method {
    /// Its name in OpenVR's headers.
    pub name: &'static str,
    /// Versions of the interface this is the right one for.
    versions: (u32, u32),
    /// Entry of a C++ object's table.
    object: *const c_void,
    /// Entry of a C table.
    table: *const c_void,
}

// SAFETY: the pointers are addresses of functions.
unsafe impl Sync for Method {}
// SAFETY: as above.
unsafe impl Send for Method {}

impl Method {
    /// Only up to this version of the interface.
    pub const fn until(mut self, version: u32) -> Self {
        self.versions.1 = version;
        self
    }

    /// Only from this version of the interface on.
    pub const fn since(mut self, version: u32) -> Self {
        self.versions.0 = version;
        self
    }

    /// Whether it is the method `name` of this version.
    pub fn is(&self, name: &str, version: u32) -> bool {
        self.name == name && (self.versions.0..=self.versions.1).contains(&version)
    }
}

/// A method whose answer fits into a register.
pub const fn method<A, F: Handler<A>>(name: &'static str, _: F) -> Method {
    Method { name, versions: (0, u32::MAX), object: F::OBJECT, table: F::TABLE }
}

/// A method that returns a structure.
pub const fn method_returning_struct<A, F: StructHandler<A>>(name: &'static str, _: F) -> Method {
    Method { name, versions: (0, u32::MAX), object: F::OBJECT, table: F::TABLE }
}

/// A function that can be a method.  `A` stands for its arguments and its
/// answer; the compiler finds it by itself.
pub trait Handler<A>: Copy {
    /// To be called with the object.
    const OBJECT: *const c_void;
    /// To be called without.
    const TABLE: *const c_void;
}

/// A function that can be a method returning a structure.
pub trait StructHandler<A>: Copy {
    /// To be called with the object.
    const OBJECT: *const c_void;
    /// To be called without.
    const TABLE: *const c_void;
}

/// The function of this type.
///
/// Every function has a type of its own without any data, so knowing the
/// type is enough.
fn function<F: Copy>() -> F {
    const { assert!(size_of::<F>() == 0, "a method must be a plain function") };
    // SAFETY: a value without data is valid wherever it is read from, and
    // the types of functions have one.
    unsafe { std::ptr::NonNull::<F>::dangling().as_ptr().read() }
}

macro_rules! handlers {
    ($($argument:ident $value:ident),*) => {
        impl<F, R, $($argument),*> Handler<(R, $($argument,)*)> for F
        where
            F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
            R: Answer,
            $($argument: Argument,)*
        {
            const OBJECT: *const c_void = {
                unsafe extern "system" fn call<F, R, $($argument),*>(_object: *mut c_void, $($value: $argument::Raw),*) -> R::Raw
                where
                    F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
                    R: Answer,
                    $($argument: Argument,)*
                {
                    // SAFETY: the program passes what the method's
                    // declaration says.
                    guard::serve::<F, R>(|program| function::<F>()(program, $(unsafe { $argument::from_raw($value) }),*)).into_raw()
                }
                call::<F, R, $($argument),*> as *const c_void
            };
            const TABLE: *const c_void = {
                unsafe extern "system" fn call<F, R, $($argument),*>($($value: $argument::Raw),*) -> R::Raw
                where
                    F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
                    R: Answer,
                    $($argument: Argument,)*
                {
                    // SAFETY: as above.
                    guard::serve::<F, R>(|program| function::<F>()(program, $(unsafe { $argument::from_raw($value) }),*)).into_raw()
                }
                call::<F, R, $($argument),*> as *const c_void
            };
        }

        impl<F, R, $($argument),*> StructHandler<(R, $($argument,)*)> for F
        where
            F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
            R: StructAnswer,
            $($argument: Argument,)*
        {
            #[cfg(windows)]
            const OBJECT: *const c_void = {
                unsafe extern "system" fn call<F, R, $($argument),*>(_object: *mut c_void, result: *mut R, $($value: $argument::Raw),*) -> *mut R
                where
                    F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
                    R: StructAnswer,
                    $($argument: Argument,)*
                {
                    // SAFETY: as above.
                    let answer = guard::serve_struct::<F, R>(|program| function::<F>()(program, $(unsafe { $argument::from_raw($value) }),*));
                    // SAFETY: the caller made room for the structure.
                    unsafe { arguments::store(result, answer) }
                }
                call::<F, R, $($argument),*> as *const c_void
            };
            #[cfg(windows)]
            const TABLE: *const c_void = {
                unsafe extern "system" fn call<F, R, $($argument),*>(result: *mut R, $($value: $argument::Raw),*) -> *mut R
                where
                    F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
                    R: StructAnswer,
                    $($argument: Argument,)*
                {
                    // SAFETY: as above.
                    let answer = guard::serve_struct::<F, R>(|program| function::<F>()(program, $(unsafe { $argument::from_raw($value) }),*));
                    // SAFETY: the caller made room for the structure.
                    unsafe { arguments::store(result, answer) }
                }
                call::<F, R, $($argument),*> as *const c_void
            };
            #[cfg(not(windows))]
            const OBJECT: *const c_void = {
                unsafe extern "C" fn call<F, R, $($argument),*>(_object: *mut c_void, $($value: $argument::Raw),*) -> R
                where
                    F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
                    R: StructAnswer,
                    $($argument: Argument,)*
                {
                    // SAFETY: as above.
                    guard::serve_struct::<F, R>(|program| function::<F>()(program, $(unsafe { $argument::from_raw($value) }),*))
                }
                call::<F, R, $($argument),*> as *const c_void
            };
            #[cfg(not(windows))]
            const TABLE: *const c_void = {
                unsafe extern "C" fn call<F, R, $($argument),*>($($value: $argument::Raw),*) -> R
                where
                    F: Fn(&Program, $($argument),*) -> R + Copy + 'static,
                    R: StructAnswer,
                    $($argument: Argument,)*
                {
                    // SAFETY: as above.
                    guard::serve_struct::<F, R>(|program| function::<F>()(program, $(unsafe { $argument::from_raw($value) }),*))
                }
                call::<F, R, $($argument),*> as *const c_void
            };
        }
    };
}

handlers!();
handlers!(A a);
handlers!(A a, B b);
handlers!(A a, B b, C c);
handlers!(A a, B b, C c, D d);
handlers!(A a, B b, C c, D d, E e);
handlers!(A a, B b, C c, D d, E e, G g);
handlers!(A a, B b, C c, D d, E e, G g, H h);
handlers!(A a, B b, C c, D d, E e, G g, H h, I i);
handlers!(A a, B b, C c, D d, E e, G g, H h, I i, J j);
handlers!(A a, B b, C c, D d, E e, G g, H h, I i, J j, K k);
handlers!(A a, B b, C c, D d, E e, G g, H h, I i, J j, K k, L l);
