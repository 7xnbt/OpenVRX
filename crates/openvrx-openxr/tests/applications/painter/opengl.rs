//! Drawing with OpenGL, in the context of a window that is never shown.

use std::ffi::{c_char, c_void, CStr};
use std::sync::Mutex;

use openvrx_openxr::sys::*;
use windows::core::{s, w, PCSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetDC, HDC};
use windows::Win32::Graphics::OpenGL::{
    wglCreateContext, wglDeleteContext, wglGetCurrentContext, wglGetProcAddress, wglMakeCurrent, ChoosePixelFormat, SetPixelFormat, HGLRC,
    PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_OWNDC, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
};

use super::{Painter, Part};
use crate::call;
use crate::world::World;
use crate::xr::{list, ok, Functions};

// Numbers from Khronos' registry, without the `GL_` in front.
const MAJOR_VERSION: u32 = 0x821B;
const MINOR_VERSION: u32 = 0x821C;
const NUM_EXTENSIONS: u32 = 0x821D;
const EXTENSIONS: u32 = 0x1F03;
const DEVICE_LUID: u32 = 0x9599;
const TEXTURE_2D_ARRAY: u32 = 0x8C1A;
const TEXTURE_TARGET: u32 = 0x1006;
const FRAMEBUFFER: u32 = 0x8D40;
const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const COLOR_ATTACHMENT0: u32 = 0x8CE0;
const DEPTH_ATTACHMENT: u32 = 0x8D00;
const FRAMEBUFFER_SRGB: u32 = 0x8DB9;
const SCISSOR_TEST: u32 = 0x0C11;
const COLOR: u32 = 0x1800;
const DEPTH: u32 = 0x1801;
const DEBUG_OUTPUT: u32 = 0x92E0;
const DEBUG_OUTPUT_SYNCHRONOUS: u32 = 0x8242;
/// Where the driver puts a buffer, and the like.
const DEBUG_SEVERITY_NOTIFICATION: u32 = 0x826B;

/// Internal formats, and the `DXGI_FORMAT` whose pixels have the same bytes.
const FORMATS: [(i64, u32); 7] = [
    // SRGB8_ALPHA8, RGBA16F, RGB10_A2, R11F_G11F_B10F and RGBA8.
    (0x8C43, 29),
    (0x881A, 10),
    (0x8059, 24),
    (0x8C3A, 26),
    (0x8058, 28),
    // DEPTH_COMPONENT32F and DEPTH_COMPONENT16.
    (0x8CAC, 40),
    (0x81A5, 55),
];

type DebugMessage = unsafe extern "system" fn(u32, u32, u32, u32, i32, *const c_char, *const c_void);

/// Warnings and errors of the driver.
static MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "system" fn on_message(_: u32, _: u32, _: u32, severity: u32, _: i32, text: *const c_char, _: *const c_void) {
    if severity != DEBUG_SEVERITY_NOTIFICATION {
        MESSAGES.lock().unwrap().push(CStr::from_ptr(text).to_string_lossy().into_owned());
    }
}

/// The function of that name in the context that is current.
fn find(name: &CStr) -> Option<unsafe extern "system" fn() -> isize> {
    let name = PCSTR(name.as_ptr().cast());
    unsafe {
        let found = wglGetProcAddress(name).filter(|f| !(-1..=3).contains(&(*f as usize as isize)));
        found.or_else(|| GetProcAddress(GetModuleHandleW(w!("opengl32.dll")).ok()?, name))
    }
}

macro_rules! functions {
    ($($field:ident: fn($($kind:ty),*) $(-> $result:ty)? = $name:literal;)*) => {
        /// What the test program calls.
        struct Gl { $($field: unsafe extern "system" fn($($kind),*) $(-> $result)?,)* }

        impl Gl {
            /// For the context that is current.
            fn load() -> Self {
                Self { $($field: {
                    let found = find($name).unwrap_or_else(|| panic!("no function {:?}", $name));
                    type Unknown = unsafe extern "system" fn() -> isize;
                    unsafe { std::mem::transmute::<Unknown, unsafe extern "system" fn($($kind),*) $(-> $result)?>(found) }
                },)* }
            }
        }
    };
}

functions! {
    get_error: fn() -> u32 = c"glGetError";
    get_integers: fn(u32, *mut i32) = c"glGetIntegerv";
    get_string_indexed: fn(u32, u32) -> *const c_char = c"glGetStringi";
    enable: fn(u32) = c"glEnable";
    disable: fn(u32) = c"glDisable";
    scissor: fn(i32, i32, i32, i32) = c"glScissor";
    finish: fn() = c"glFinish";
    texture_parameter: fn(u32, u32, *mut i32) = c"glGetTextureParameteriv";
    generate_framebuffers: fn(i32, *mut u32) = c"glGenFramebuffers";
    delete_framebuffers: fn(i32, *const u32) = c"glDeleteFramebuffers";
    bind_framebuffer: fn(u32, u32) = c"glBindFramebuffer";
    framebuffer_texture: fn(u32, u32, u32, i32) = c"glFramebufferTexture";
    framebuffer_layer: fn(u32, u32, u32, i32, i32) = c"glFramebufferTextureLayer";
    framebuffer_status: fn(u32) -> u32 = c"glCheckFramebufferStatus";
    draw_buffer: fn(u32) = c"glDrawBuffer";
    read_buffer: fn(u32) = c"glReadBuffer";
    clear_buffer: fn(u32, i32, *const f32) = c"glClearBufferfv";
    debug_callback: fn(Option<DebugMessage>, *const c_void) = c"glDebugMessageCallback";
}

impl Gl {
    /// One number of the context's state.
    fn integer(&self, name: u32) -> i32 {
        let mut values = [0; 4];
        unsafe { (self.get_integers)(name, values.as_mut_ptr()) };
        values[0]
    }

    /// Whether the driver has an extension.
    fn has(&self, extension: &str) -> bool {
        let mut names = (0..self.integer(NUM_EXTENSIONS)).map(|i| unsafe { CStr::from_ptr((self.get_string_indexed)(EXTENSIONS, i as u32)) });
        names.any(|name| name.to_bytes() == extension.as_bytes())
    }

    /// The LUID of the graphics card that draws, if the driver can tell.
    fn luid(&self) -> Option<u64> {
        let get = find(c"glGetUnsignedBytevEXT").filter(|_| self.has("GL_EXT_memory_object_win32"))?;
        let mut luid = [0u8; 8];
        unsafe {
            let get = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(u32, *mut u8)>(get);
            get(DEVICE_LUID, luid.as_mut_ptr());
        }
        Some(u64::from_le_bytes(luid))
    }
}

/// An OpenGL context.  It is current on the program's only thread.
pub struct OpenGl {
    gl: Gl,
    context: HGLRC,
    window: HWND,
    binding: XrGraphicsBindingOpenGLWin32KHR,
}

/// A window that is never shown.
fn window() -> (HWND, HDC) {
    unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(window, message, w, l)
    }
    let wanted = PIXELFORMATDESCRIPTOR {
        nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
        iPixelType: PFD_TYPE_RGBA,
        cColorBits: 32,
        ..Default::default()
    };
    unsafe {
        let instance = GetModuleHandleW(None).expect("this program").into();
        let name = w!("openvrx-openxr-test");
        let class = WNDCLASSW { style: CS_OWNDC, lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: name, ..Default::default() };
        assert_ne!(RegisterClassW(&class), 0, "a class of windows");
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), name, name, WINDOW_STYLE(0), 0, 0, 32, 32, None, None, instance, None).expect("a window");
        let dc = GetDC(window);
        let pixels = ChoosePixelFormat(dc, &wanted);
        SetPixelFormat(dc, pixels, &wanted).unwrap_or_else(|error| World.skip(&format!("no window for OpenGL: {error}")));
        (window, dc)
    }
}

/// Make a context of a version that can be chosen.  It is current
/// afterwards.
fn context(dc: HDC, major: i32, minor: i32) -> Option<HGLRC> {
    type Create = unsafe extern "system" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void;
    unsafe {
        let old = wglCreateContext(dc).ok()?;
        wglMakeCurrent(dc, old).ok()?;
        // Where there is only the software renderer, this isn't there.
        let create = wglGetProcAddress(s!("wglCreateContextAttribsARB"))?;
        let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create);
        // WGL_CONTEXT_MAJOR_VERSION_ARB, _MINOR_VERSION_, _PROFILE_MASK_
        // (core) and _FLAGS_ (debug).
        let attributes = [0x2091, major, 0x2092, minor, 0x9126, 1, 0x2094, 1, 0];
        let context = HGLRC(create(dc.0, std::ptr::null_mut(), attributes.as_ptr()));
        if context.is_invalid() {
            return None;
        }
        wglMakeCurrent(dc, context).expect("the context becomes current");
        wglDeleteContext(old).expect("the older one goes");
        Some(context)
    }
}

impl OpenGl {
    /// A context on the graphics card that the runtime uses.  OpenGL leaves
    /// a program no choice, so there may be none.
    pub fn new(xr: &Functions, instance: XrInstance, system: XrSystemId) -> Self {
        let mut requirements = XrGraphicsRequirementsOpenGLKHR::default();
        ok(call!(xr.xrGetOpenGLGraphicsRequirementsKHR(instance, system, &mut requirements)));
        let (window, dc) = window();
        let context = context(dc, 4, 5).unwrap_or_else(|| World.skip("there is no OpenGL 4.5 here"));
        let gl = Gl::load();
        let version = make_version(gl.integer(MAJOR_VERSION) as u16, gl.integer(MINOR_VERSION) as u16, 0);
        assert!((requirements.min_api_version_supported..=requirements.max_api_version_supported).contains(&version));
        match gl.luid() {
            None => World.skip("the driver for OpenGL doesn't tell which graphics card it uses"),
            Some(luid) if luid != World.adapter() => World.skip("OpenGL is on another graphics card than the compositor"),
            Some(_) => {}
        }
        unsafe {
            (gl.enable)(DEBUG_OUTPUT);
            // So that a message comes while the wrong call runs.
            (gl.enable)(DEBUG_OUTPUT_SYNCHRONOUS);
            (gl.debug_callback)(Some(on_message), std::ptr::null());
        }
        let binding = XrGraphicsBindingOpenGLWin32KHR { h_dc: dc.0, h_glrc: context.0, ..Default::default() };
        Self { gl, context, window, binding }
    }

    /// Fill a rectangle of a picture.
    fn clear(&self, part: &Part, attachment: u32, buffer: u32, value: &[f32]) {
        let (gl, name, mip) = (&self.gl, part.image as u32, part.mip as i32);
        let [x, y, width, height] = part.rect.map(|n| n as i32);
        unsafe {
            let (mut framebuffer, mut target) = (0, 0);
            (gl.generate_framebuffers)(1, &mut framebuffer);
            (gl.bind_framebuffer)(FRAMEBUFFER, framebuffer);
            (gl.texture_parameter)(name, TEXTURE_TARGET, &mut target);
            if target as u32 == TEXTURE_2D_ARRAY {
                (gl.framebuffer_layer)(FRAMEBUFFER, attachment, name, mip, part.slice as i32);
            } else {
                assert_eq!(part.slice, 0, "a picture without slices");
                (gl.framebuffer_texture)(FRAMEBUFFER, attachment, name, mip);
            }
            if attachment == DEPTH_ATTACHMENT {
                (gl.draw_buffer)(0);
                (gl.read_buffer)(0);
            }
            assert_eq!((gl.framebuffer_status)(FRAMEBUFFER), FRAMEBUFFER_COMPLETE, "{part:?}");
            (gl.enable)(SCISSOR_TEST);
            (gl.scissor)(x, y, width, height);
            // Colours are given as light.
            (gl.enable)(FRAMEBUFFER_SRGB);
            (gl.clear_buffer)(buffer, 0, value.as_ptr());
            (gl.disable)(FRAMEBUFFER_SRGB);
            (gl.disable)(SCISSOR_TEST);
            (gl.bind_framebuffer)(FRAMEBUFFER, 0);
            (gl.delete_framebuffers)(1, &framebuffer);
            assert_eq!((gl.get_error)(), 0, "{part:?}");
        }
    }
}

impl Painter for OpenGl {
    fn binding(&self) -> *const c_void {
        (&raw const self.binding).cast()
    }

    fn images(&self, xr: &Functions, swapchain: XrSwapchain) -> Vec<u64> {
        let images = list(XrSwapchainImageOpenGLKHR::default(), |capacity, count, room| {
            call!(xr.xrEnumerateSwapchainImages(swapchain, capacity, count, room.cast()))
        });
        images.iter().map(|image| u64::from(image.image)).collect()
    }

    fn fill(&self, part: &Part, colour: [f32; 4]) {
        self.clear(part, COLOR_ATTACHMENT0, COLOR, &colour);
    }

    fn fill_depth(&self, part: &Part, depth: f32) {
        self.clear(part, DEPTH_ATTACHMENT, DEPTH, &[depth]);
    }

    fn colour_format(&self) -> i64 {
        FORMATS[0].0
    }

    fn depth_format(&self) -> i64 {
        FORMATS[5].0
    }

    fn dxgi(&self, format: i64) -> u32 {
        FORMATS.iter().find(|(internal, _)| *internal == format).unwrap_or_else(|| panic!("nobody knows the format {format:#x}")).1
    }

    fn is_bottom_up(&self) -> bool {
        true
    }

    fn finish(&self) {
        unsafe { (self.gl.finish)() };
    }

    fn complaints(&self) -> Vec<String> {
        // A program goes on with its context after the session is gone.
        assert_eq!(unsafe { wglGetCurrentContext() }, self.context, "the context that is current is still the program's");
        std::mem::take(&mut MESSAGES.lock().unwrap())
    }
}

impl Drop for OpenGl {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The session may still use the context.
            return;
        }
        unsafe {
            wglMakeCurrent(None, None).expect("no context is current");
            wglDeleteContext(self.context).expect("the context goes");
            DestroyWindow(self.window).expect("the window goes");
        }
    }
}
