//! OpenGL's functions, looked up where the program has them from.
//!
//! Nothing in here links to `opengl32.dll`: a program that draws with
//! something else shouldn't have it loaded because of this library.
//!
//! Names, types and numbers are from Khronos' registry (`gl.xml`).

use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

use windows::core::{s, w, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GetProcAddress};

use super::{refuse, Sharing};
use crate::ClientError;

/// A function whose type isn't known yet.
type Function = unsafe extern "system" fn() -> isize;

/// `GL_VERSION`.
const VERSION: u32 = 0x1F02;
/// `GL_RENDERER`.
const RENDERER: u32 = 0x1F01;
/// `GL_EXTENSIONS`.
const EXTENSIONS: u32 = 0x1F03;
/// `GL_NUM_EXTENSIONS`.
const NUM_EXTENSIONS: u32 = 0x821D;

/// Functions that belong together.
pub(super) trait Table: Sized {
    /// Look everything up.
    ///
    /// # Safety
    /// What `find` returns must be the function of that name.
    unsafe fn load(find: impl Fn(&CStr) -> Option<Function>) -> Result<Self, ClientError>;
}

/// Make a table of functions.
macro_rules! table {
    ($(#[$attribute:meta])* $table:ident { $($field:ident: fn($($kind:ty),*) $(-> $result:ty)? = $name:literal;)* }) => {
        $(#[$attribute])*
        #[derive(Clone, Copy)]
        pub(super) struct $table { $(pub $field: unsafe extern "system" fn($($kind),*) $(-> $result)?,)* }

        impl Table for $table {
            unsafe fn load(find: impl Fn(&CStr) -> Option<Function>) -> Result<Self, ClientError> {
                Ok(Self { $($field: {
                    let found = find($name).ok_or_else(|| refuse(format_args!("the driver has no function {}", $name.to_string_lossy())))?;
                    // SAFETY: the caller vouches for the function, and its
                    // type is the one in Khronos' registry.
                    unsafe { std::mem::transmute::<Function, unsafe extern "system" fn($($kind),*) $(-> $result)?>(found) }
                },)* })
            }
        }
    };
}

table! {
    /// What Windows' OpenGL library has for every driver.
    Library {
        find: fn(PCSTR) -> Option<Function> = c"wglGetProcAddress";
        current_device_context: fn() -> *mut c_void = c"wglGetCurrentDC";
        current_context: fn() -> *mut c_void = c"wglGetCurrentContext";
        make_current: fn(*mut c_void, *mut c_void) -> i32 = c"wglMakeCurrent";
        get_string: fn(u32) -> *const c_char = c"glGetString";
        get_integer: fn(u32, *mut i32) = c"glGetIntegerv";
    }
}

table! {
    /// What everything needs.  Textures and framebuffers go by their names
    /// instead of by a binding, so that the program's bindings stay what they
    /// are.
    Functions {
        get_error: fn() -> u32 = c"glGetError";
        flush: fn() = c"glFlush";
        is_enabled: fn(u32) -> u8 = c"glIsEnabled";
        enable: fn(u32) = c"glEnable";
        disable: fn(u32) = c"glDisable";
        enable_indexed: fn(u32, u32) = c"glEnablei";
        disable_indexed: fn(u32, u32) = c"glDisablei";

        delete_textures: fn(i32, *const u32) = c"glDeleteTextures";
        texture_parameter: fn(u32, u32, *mut i32) = c"glGetTextureParameteriv";
        level_parameter: fn(u32, i32, u32, *mut i32) = c"glGetTextureLevelParameteriv";
        render_buffer_parameter: fn(u32, u32, *mut i32) = c"glGetNamedRenderbufferParameteriv";

        create_framebuffers: fn(i32, *mut u32) = c"glCreateFramebuffers";
        delete_framebuffers: fn(i32, *const u32) = c"glDeleteFramebuffers";
        framebuffer_texture: fn(u32, u32, u32, i32) = c"glNamedFramebufferTexture";
        framebuffer_layer: fn(u32, u32, u32, i32, i32) = c"glNamedFramebufferTextureLayer";
        framebuffer_render_buffer: fn(u32, u32, u32, u32) = c"glNamedFramebufferRenderbuffer";
        framebuffer_draw_buffer: fn(u32, u32) = c"glNamedFramebufferDrawBuffer";
        framebuffer_read_buffer: fn(u32, u32) = c"glNamedFramebufferReadBuffer";
        blit: fn(u32, u32, i32, i32, i32, i32, i32, i32, i32, i32, u32, u32) = c"glBlitNamedFramebuffer";
    }
}

table! {
    /// `GL_EXT_memory_object_win32`, `GL_EXT_semaphore_win32`, and what goes
    /// with them.
    MemoryObjectFunctions {
        get_bytes: fn(u32, *mut u8) = c"glGetUnsignedBytevEXT";
        create_textures: fn(u32, i32, *mut u32) = c"glCreateTextures";

        create_memory_objects: fn(i32, *mut u32) = c"glCreateMemoryObjectsEXT";
        delete_memory_objects: fn(i32, *const u32) = c"glDeleteMemoryObjectsEXT";
        memory_object_parameter: fn(u32, u32, *const i32) = c"glMemoryObjectParameterivEXT";
        import_memory: fn(u32, u64, u32, *mut c_void) = c"glImportMemoryWin32HandleEXT";
        storage_2d: fn(u32, i32, u32, i32, i32, u32, u64) = c"glTextureStorageMem2DEXT";
        storage_3d: fn(u32, i32, u32, i32, i32, i32, u32, u64) = c"glTextureStorageMem3DEXT";

        create_semaphores: fn(i32, *mut u32) = c"glGenSemaphoresEXT";
        delete_semaphores: fn(i32, *const u32) = c"glDeleteSemaphoresEXT";
        import_semaphore: fn(u32, u32, *mut c_void) = c"glImportSemaphoreWin32HandleEXT";
        semaphore_parameter: fn(u32, u32, *const u64) = c"glSemaphoreParameterui64vEXT";
        signal_semaphore: fn(u32, u32, *const u32, u32, *const u32, *const u32) = c"glSignalSemaphoreEXT";
    }
}

table! {
    /// `WGL_NV_DX_interop`, and what goes with it.
    InteropFunctions {
        generate_textures: fn(i32, *mut u32) = c"glGenTextures";
        open_device: fn(*mut c_void) -> *mut c_void = c"wglDXOpenDeviceNV";
        close_device: fn(*mut c_void) -> i32 = c"wglDXCloseDeviceNV";
        register: fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void = c"wglDXRegisterObjectNV";
        unregister: fn(*mut c_void, *mut c_void) -> i32 = c"wglDXUnregisterObjectNV";
        lock: fn(*mut c_void, i32, *const *mut c_void) -> i32 = c"wglDXLockObjectsNV";
        unlock: fn(*mut c_void, i32, *const *mut c_void) -> i32 = c"wglDXUnlockObjectsNV";
    }
}

impl Library {
    /// The one the program has loaded.
    pub(super) fn loaded() -> Result<&'static Self, ClientError> {
        static LIBRARY: OnceLock<Library> = OnceLock::new();
        if let Some(library) = LIBRARY.get() {
            return Ok(library);
        }
        let module = module()?;
        // SAFETY: the module stays loaded, and Windows' functions have the
        // types in Microsoft's documentation and Khronos' registry.
        let library = unsafe { Self::load(|name| GetProcAddress(module, PCSTR(name.as_ptr().cast()))) }?;
        Ok(LIBRARY.get_or_init(|| library))
    }

    /// Functions of the context that is current on this thread.
    pub(super) fn functions<T: Table>(&self) -> Result<T, ClientError> {
        let module = module()?;
        let find = |name: &CStr| {
            let name = PCSTR(name.as_ptr().cast());
            // SAFETY: the name ends with a zero.  What was there before
            // extensions came up, only the library itself has.
            let found = unsafe { (self.find)(name) };
            // Some drivers answer with a small number instead of null.
            found.filter(|f| !(-1..=3).contains(&(*f as usize as isize))).or_else(|| unsafe { GetProcAddress(module, name) })
        };
        // SAFETY: drivers return the function of the name they were asked
        // for.
        unsafe { T::load(find) }
    }

    fn text(&self, name: u32) -> String {
        // SAFETY: the function returns null or a text that ends with a zero.
        unsafe {
            let text = (self.get_string)(name);
            if text.is_null() {
                return String::new();
            }
            CStr::from_ptr(text).to_string_lossy().into_owned()
        }
    }

    /// What the driver of the context that is current on this thread says
    /// about itself.
    pub(super) fn driver(&self) -> Driver {
        let (renderer, version) = (self.text(RENDERER), self.text(VERSION));
        let number = parse_version(&version);
        let mut extensions: Vec<String> = Vec::new();
        // SAFETY: the name ends with a zero.
        let by_number = unsafe { (self.find)(s!("glGetStringi")) };
        if let Some(by_number) = by_number.filter(|_| number >= Some((3, 0))) {
            // SAFETY: the driver returned the function of that name, its type
            // is the one in Khronos' registry, and it knows that many names.
            unsafe {
                let get = std::mem::transmute::<Function, unsafe extern "system" fn(u32, u32) -> *const c_char>(by_number);
                let mut count = 0;
                (self.get_integer)(NUM_EXTENSIONS, &mut count);
                let names = (0..u32::try_from(count).unwrap_or(0)).map(|i| get(EXTENSIONS, i)).filter(|name| !name.is_null());
                extensions.extend(names.map(|name| CStr::from_ptr(name).to_string_lossy().into_owned()));
            }
        } else {
            extensions.extend(self.text(EXTENSIONS).split_whitespace().map(str::to_owned));
        }
        // SAFETY: as above, and the context that is current has a device
        // context.
        unsafe {
            if let Some(of_windows) = (self.find)(s!("wglGetExtensionsStringARB")) {
                let get = std::mem::transmute::<Function, unsafe extern "system" fn(*mut c_void) -> *const c_char>(of_windows);
                let text = get((self.current_device_context)());
                if !text.is_null() {
                    extensions.extend(CStr::from_ptr(text).to_string_lossy().split_whitespace().map(str::to_owned));
                }
            }
        }
        Driver { renderer, version, number, extensions }
    }
}

/// The program's `opengl32.dll`, which stays loaded from now on.
fn module() -> Result<HMODULE, ClientError> {
    static MODULE: OnceLock<usize> = OnceLock::new();
    if let Some(module) = MODULE.get() {
        return Ok(HMODULE(*module as *mut c_void));
    }
    let mut module = HMODULE::default();
    // SAFETY: a plain call with valid arguments.  It takes a reference that
    // is never given back.
    unsafe { GetModuleHandleExW(0, w!("opengl32.dll"), &mut module) }
        .map_err(|_| refuse("this program hasn't loaded opengl32.dll, so its context can't come from there"))?;
    Ok(HMODULE(*MODULE.get_or_init(|| module.0 as usize) as *mut c_void))
}

/// Major and minor number out of `GL_VERSION`.  `None` for OpenGL ES, whose
/// text begins with its name.
fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split_whitespace().next()?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// What copies and framebuffers need, and the version that includes it.
const DIRECT_STATE_ACCESS: (&str, (u32, u32)) = ("GL_ARB_direct_state_access", (4, 5));

/// The ways to share textures, the better one first, and what each takes.
const WAYS: [(Sharing, &[&str]); 2] = [
    (
        Sharing::MemoryObjects,
        &["GL_EXT_memory_object", "GL_EXT_memory_object_win32", "GL_EXT_semaphore", "GL_EXT_semaphore_win32"],
    ),
    (Sharing::Interop, &["WGL_NV_DX_interop2"]),
];
/// The version of extensions that are in no version of OpenGL.
const NEVER: (u32, u32) = (u32::MAX, 0);

/// An OpenGL driver, as it describes itself.
pub(super) struct Driver {
    renderer: String,
    version: String,
    /// `None` when that isn't OpenGL.
    number: Option<(u32, u32)>,
    extensions: Vec<String>,
}

impl Driver {
    /// Its version includes `version`, or it has the extension.
    fn has(&self, extension: &str, version: (u32, u32)) -> bool {
        self.number >= Some(version) || self.extensions.iter().any(|e| e == extension)
    }

    /// Find out how textures can be shared with it: the way that is `wanted`,
    /// or else the best one.
    pub(super) fn sharing(&self, wanted: Option<Sharing>) -> Result<Sharing, ClientError> {
        let Self { renderer, version, number, .. } = self;
        if number.is_none_or(|number| number < (3, 0)) {
            return Err(refuse(format_args!("a context of OpenGL 3.0 or newer is needed, and the program's is {version:?} of {renderer:?}")));
        }
        let lacking = |missing: String| refuse(format_args!("the driver of {renderer:?} ({version}) lacks {missing}; a newer one may have it"));
        if !self.has(DIRECT_STATE_ACCESS.0, DIRECT_STATE_ACCESS.1) {
            return Err(lacking(DIRECT_STATE_ACCESS.0.into()));
        }
        let mut missing = Vec::new();
        for (way, needed) in WAYS.iter().filter(|(way, _)| wanted.is_none_or(|wanted| wanted == *way)) {
            let lacks: Vec<_> = needed.iter().copied().filter(|extension| !self.has(extension, NEVER)).collect();
            if lacks.is_empty() {
                return Ok(*way);
            }
            missing.push(lacks.join(", "));
        }
        Err(lacking(missing.join(", and also ")))
    }

    /// Whether each viewport has a scissor test of its own.
    pub(super) fn has_viewport_arrays(&self) -> bool {
        self.has("GL_ARB_viewport_array", (4, 1))
    }
}

/// The name of something `glGetError` returns.
pub(super) fn error_name(error: u32) -> String {
    match error {
        0x0500 => "GL_INVALID_ENUM".into(),
        0x0501 => "GL_INVALID_VALUE".into(),
        0x0502 => "GL_INVALID_OPERATION".into(),
        0x0503 => "GL_STACK_OVERFLOW".into(),
        0x0504 => "GL_STACK_UNDERFLOW".into(),
        0x0505 => "GL_OUT_OF_MEMORY".into(),
        0x0506 => "GL_INVALID_FRAMEBUFFER_OPERATION".into(),
        0x0507 => "GL_CONTEXT_LOST".into(),
        other => format!("error {other:#x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(version: &str, extensions: &[&str]) -> Driver {
        let extensions = extensions.iter().map(|e| e.to_string()).collect();
        Driver { renderer: "Some Card".into(), version: version.into(), number: parse_version(version), extensions }
    }

    #[test]
    fn versions_are_read_the_way_drivers_write_them() {
        assert_eq!(parse_version("4.6.0 NVIDIA 610.88"), Some((4, 6)));
        assert_eq!(parse_version("3.2.14800 Core Profile Context 21.10.2"), Some((3, 2)));
        assert_eq!(parse_version("1.1.0"), Some((1, 1)));
        assert_eq!(parse_version("OpenGL ES 3.2 NVIDIA 610.88"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn the_best_way_there_is_gets_used() {
        let [(memory, all), (interop, other)] = WAYS;
        let both = [all, other].concat();
        assert_eq!(driver("4.5.0", &both).sharing(None), Ok(memory));
        assert_eq!(driver("4.5.0", &both).sharing(Some(interop)), Ok(interop));
        assert_eq!(driver("4.5.0", other).sharing(None), Ok(interop));
        assert_eq!(driver("4.5.0", &[&all[1..], other].concat()).sharing(None), Ok(interop), "half an extension is none");
        let old = ["GL_ARB_direct_state_access", "WGL_NV_DX_interop2"];
        assert_eq!(driver("3.2.0", &old).sharing(None), Ok(interop));
    }

    #[test]
    fn the_error_says_what_the_driver_lacks() {
        let [(memory, all), (interop, _)] = WAYS;
        let refusal = |version, extensions: &[&str], wanted| driver(version, extensions).sharing(wanted).unwrap_err().to_string();
        let error = refusal("3.2.0", all, None);
        assert!(error.contains("lacks GL_ARB_direct_state_access;") && error.contains("Some Card"), "{error}");
        let error = refusal("4.6.0", &all[..3], None);
        assert!(error.contains("lacks GL_EXT_semaphore_win32, and also WGL_NV_DX_interop2;"), "{error}");
        assert!(refusal("4.6.0", &all[..3], Some(memory)).contains("lacks GL_EXT_semaphore_win32;"));
        assert!(refusal("4.6.0", all, Some(interop)).contains("lacks WGL_NV_DX_interop2;"));
        for old in ["2.1.2", "OpenGL ES 3.2", ""] {
            let error = refusal(old, all, None);
            assert!(error.contains("OpenGL 3.0 or newer"), "{error}");
        }
    }

    #[test]
    fn a_missing_function_is_named() {
        unsafe extern "system" fn something() -> isize {
            0
        }
        // SAFETY: nothing calls what is found.
        let load = |lost: &'static CStr| unsafe { Functions::load(|name| (name != lost).then_some(something as Function)) };
        assert!(load(c"none").is_ok());
        let error = load(c"glBlitNamedFramebuffer").err().expect("it can't go without").to_string();
        assert!(error.contains("glBlitNamedFramebuffer"), "{error}");
    }
}
