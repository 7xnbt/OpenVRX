//! The library as programs see it: a DLL with one function, and everything
//! else through addresses that it hands out.
//!
//! [`Library::load`] and [`Library::start`] do what Valve's `openvr_api.dll`
//! does.  Methods are called with [`call!`](crate::call), in either of the
//! two forms that programs use.  Start a
//! [`TestRuntime`](openvrx_sessions::testing::TestRuntime) first; it also
//! makes sure that only one test at a time uses the library.

#![allow(dead_code)]

/// Call a method: `call!(system, GetTrackedDeviceClass(0u32) -> i32)`.
///
/// The arguments must have the types of OpenVR's header, so numbers need
/// their suffix.  A method that returns a structure needs `-> struct Name`.
#[macro_export]
macro_rules! call {
    ($interface:expr, $method:ident($($argument:expr),* $(,)?) -> struct $result:ty) => {{
        let interface: &$crate::common::Interface = &$interface;
        let method = interface.method(stringify!($method));
        $crate::call_for_struct!(interface, method, ($($argument),*) -> $result)
    }};
    ($interface:expr, $method:ident($($argument:expr),* $(,)?) $(-> $result:ty)?) => {{
        let interface: &$crate::common::Interface = &$interface;
        let method = interface.method(stringify!($method));
        // SAFETY: the test passes what the header says.
        // (The arguments have to be in the block: it is the call.)
        #[allow(clippy::missing_transmute_annotations, clippy::macro_metavars_in_unsafe)]
        unsafe {
            match interface.form {
                $crate::common::Form::Object => ::std::mem::transmute::<
                    _,
                    unsafe extern "system" fn(*const ::std::ffi::c_void $(, $crate::any_type!($argument))*) $(-> $result)?,
                >(method)(interface.address $(, $argument)*),
                $crate::common::Form::Table => ::std::mem::transmute::<
                    _,
                    unsafe extern "system" fn($($crate::any_type!($argument)),*) $(-> $result)?,
                >(method)($($argument),*),
            }
        }
    }};
}

/// The call of a method that returns a structure, once its address is known.
/// Structures are returned through an address that comes before the arguments.
#[cfg(windows)]
#[macro_export]
macro_rules! call_for_struct {
    ($interface:expr, $method:expr, ($($argument:expr),*) -> $result:ty) => {{
        let (interface, method) = ($interface, $method);
        let mut result = ::std::mem::MaybeUninit::<$result>::uninit();
        // SAFETY: the test passes what the header says.  Structures are
        // returned through an address that comes before the arguments.
        // (The arguments have to be in the block: it is the call.)
        #[allow(clippy::missing_transmute_annotations, clippy::macro_metavars_in_unsafe)]
        unsafe {
            let returned = match interface.form {
                $crate::common::Form::Object => ::std::mem::transmute::<
                    _,
                    unsafe extern "system" fn(*const ::std::ffi::c_void, *mut $result $(, $crate::any_type!($argument))*) -> *mut $result,
                >(method)(interface.address, result.as_mut_ptr() $(, $argument)*),
                $crate::common::Form::Table => ::std::mem::transmute::<
                    _,
                    unsafe extern "system" fn(*mut $result $(, $crate::any_type!($argument))*) -> *mut $result,
                >(method)(result.as_mut_ptr() $(, $argument)*),
            };
            assert_eq!(returned, result.as_mut_ptr(), "callers may use the returned address");
            result.assume_init()
        }
    }};
}

/// The same on Linux, where it depends on the structure how it is returned.
#[cfg(not(windows))]
#[macro_export]
macro_rules! call_for_struct {
    ($interface:expr, $method:expr, ($($argument:expr),*) -> $result:ty) => {{
        let (interface, method) = ($interface, $method);
        // SAFETY: as in `call`.
        #[allow(clippy::missing_transmute_annotations, clippy::macro_metavars_in_unsafe)]
        unsafe {
            match interface.form {
                $crate::common::Form::Object => ::std::mem::transmute::<
                    _,
                    unsafe extern "C" fn(*const ::std::ffi::c_void $(, $crate::any_type!($argument))*) -> $result,
                >(method)(interface.address $(, $argument)*),
                $crate::common::Form::Table => ::std::mem::transmute::<
                    _,
                    unsafe extern "C" fn($($crate::any_type!($argument)),*) -> $result,
                >(method)($($argument),*),
            }
        }
    }};
}

/// The type is that of the argument.
#[macro_export]
macro_rules! any_type {
    ($argument:expr) => {
        _
    };
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub mod vulkan;

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::ffi::{c_char, c_void, CStr, CString};

use openvrx_openvr::abi::slots;

type Factory = unsafe extern "system" fn(*const c_char, *mut i32) -> *const c_void;

/// `EVRApplicationType`.
pub const SCENE: i32 = 1;
pub const OVERLAY: i32 = 2;
pub const BACKGROUND: i32 = 3;
pub const UTILITY: i32 = 4;

/// The library, loaded from the file that programs load.
pub struct Library {
    core: Interface,
    _file: libloading::Library,
}

impl Library {
    pub fn load() -> Self {
        stay_out_of_the_users_folder();
        let here = std::env::current_exe().expect("the test is a file");
        let folders = here.ancestors().skip(1).take(2);
        let file = folders.map(|folder| folder.join(format!("{DLL_PREFIX}openvrx_openvr{DLL_SUFFIX}"))).find(|file| file.is_file());
        Self::of(&file.expect("cargo builds the library next to the test"))
    }

    /// The library in this file.
    pub fn of(file: &std::path::Path) -> Self {
        // SAFETY: it is the library under test.  The function has this type.
        unsafe {
            let library = libloading::Library::new(file).expect("a library that can be loaded");
            let factory: Factory = *library.get(b"VRClientCoreFactory\0").expect("the function that programs look for");
            let mut code = -1;
            let core = factory(c"IVRClientCore_003".as_ptr(), &mut code);
            assert_eq!(code, 0);
            let methods = ["Init", "Cleanup", "IsInterfaceVersionValid", "GetGenericInterface", "BIsHmdPresent"];
            let core = Interface { name: "IVRClientCore_003".into(), address: core, form: Form::Object, methods: methods.to_vec() };
            Self { core, _file: library }
        }
    }

    /// `VR_IsHmdPresent`.
    pub fn is_headset_present(&self) -> bool {
        call!(self.core, BIsHmdPresent() -> bool)
    }

    /// `VR_Init`.  The program leaves VR when the result is dropped.
    pub fn start(&self, application_type: i32) -> Result<Game<'_>, i32> {
        self.start_with(application_type, "")
    }

    /// `VR_Init` with something to tell.
    pub fn start_with(&self, application_type: i32, startup: &str) -> Result<Game<'_>, i32> {
        let startup = CString::new(startup).expect("no zero in it");
        match call!(self.core, Init(application_type, startup.as_ptr()) -> i32) {
            0 => Ok(Game { library: self }),
            code => Err(code),
        }
    }
}

/// The library writes a log for every program, and these tests are many
/// programs: their logs go to a folder of their own.  Programs that a test
/// starts inherit it.
fn stay_out_of_the_users_folder() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("OPENVRX_HOME").is_none() {
            std::env::set_var("OPENVRX_HOME", std::env::temp_dir().join("openvrx-openvr-tests"));
        }
        // Cargo gives the programs new names all the time.
        if openvrx_core::logging::runtime_dir().starts_with(std::env::temp_dir()) {
            openvrx_core::logging::tidy_app_logs(&openvrx_core::logging::app_log_dir(), std::time::SystemTime::now());
        }
    });
}

/// A program that uses VR.
pub struct Game<'a> {
    library: &'a Library,
}

impl Game<'_> {
    /// `VR_GetGenericInterface`.
    pub fn get(&self, name: &str) -> Result<*const c_void, i32> {
        let name = CString::new(name).expect("no zero in it");
        let mut code = -1;
        let address = call!(self.library.core, GetGenericInterface(name.as_ptr(), &mut code) -> *const c_void);
        assert_eq!(address.is_null(), code != 0, "an address or an error");
        if code == 0 { Ok(address) } else { Err(code) }
    }

    /// An interface for C++, such as `IVRSystem_022`.
    pub fn object(&self, name: &str) -> Interface {
        self.interface(name, Form::Object)
    }

    /// The same for C and everything that is built on that.
    pub fn table(&self, name: &str) -> Interface {
        self.interface(name, Form::Table)
    }

    pub fn interface(&self, name: &str, form: Form) -> Interface {
        let asked = if form == Form::Table { format!("FnTable:{name}") } else { name.to_owned() };
        let address = self.get(&asked).unwrap_or_else(|code| panic!("{asked}: error {code}"));
        let methods = slots::methods(name).unwrap_or_else(|| panic!("{name} isn't in interfaces.txt"));
        Interface { name: name.to_owned(), address, form, methods }
    }
}

impl Drop for Game<'_> {
    fn drop(&mut self) {
        call!(self.library.core, Cleanup());
    }
}

/// How a program calls methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// An object of C++, which every method gets as its first argument.
    Object,
    /// A structure of functions.
    Table,
}

impl Form {
    pub const BOTH: [Self; 2] = [Self::Object, Self::Table];
}

/// What `GetGenericInterface` returned.
pub struct Interface {
    pub name: String,
    pub address: *const c_void,
    pub form: Form,
    methods: Vec<&'static str>,
}

impl Interface {
    /// One that the test knows the methods of.
    pub fn of(address: *const c_void, form: Form, methods: &[&'static str]) -> Self {
        assert!(!address.is_null());
        Self { name: "an interface".into(), address, form, methods: methods.to_vec() }
    }

    /// Whether this version has the method.
    pub fn has(&self, method: &str) -> bool {
        self.methods.iter().any(|name| name.trim_start_matches('?') == method)
    }

    /// Address of a method, read from where a compiled program reads it.
    pub fn method(&self, method: &str) -> *const c_void {
        let slot = self.methods.iter().position(|name| *name == method);
        let slot = slot.unwrap_or_else(|| panic!("{} has no {method}", self.name));
        // SAFETY: the library keeps a table there with a slot per method.
        unsafe {
            let table = match self.form {
                Form::Object => *self.address.cast::<*const *const c_void>(),
                Form::Table => self.address.cast::<*const c_void>(),
            };
            *table.add(slot)
        }
    }
}

/// Text a method returned.
pub fn text(address: *const c_char) -> String {
    assert!(!address.is_null());
    // SAFETY: methods return text that stays.
    unsafe { CStr::from_ptr(address) }.to_string_lossy().into_owned()
}

/// Text a method wrote.
pub fn written(buffer: &[u8]) -> String {
    CStr::from_bytes_until_nul(buffer).expect("text ends with a zero").to_string_lossy().into_owned()
}
