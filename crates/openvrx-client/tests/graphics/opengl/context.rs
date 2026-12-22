//! OpenGL contexts of windows that are never shown, and the functions a game
//! draws with.

use std::ffi::{c_char, c_void, CStr};
use std::sync::{Arc, Mutex};

use windows::core::{s, w, PCSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetDC, HDC};
use windows::Win32::Graphics::OpenGL::{
    wglCreateContext, wglDeleteContext, wglGetCurrentContext, wglGetProcAddress, wglMakeCurrent, ChoosePixelFormat, DescribePixelFormat,
    SetPixelFormat, HGLRC, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_FLAGS, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_OWNDC, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
};

/// `GL_DEBUG_SEVERITY_NOTIFICATION`: where the driver puts a buffer and the
/// like.
const NOTIFICATION: u32 = 0x826B;
/// `GL_DEBUG_OUTPUT`.
pub const DEBUG_OUTPUT: u32 = 0x92E0;
/// `GL_DEBUG_OUTPUT_SYNCHRONOUS`.
pub const DEBUG_OUTPUT_SYNCHRONOUS: u32 = 0x8242;

type DebugMessage = unsafe extern "system" fn(u32, u32, u32, u32, i32, *const c_char, *const c_void);

/// Warnings and errors of the driver.
type Messages = Mutex<Vec<String>>;

unsafe extern "system" fn on_message(_: u32, _: u32, _: u32, severity: u32, _: i32, text: *const c_char, to: *const c_void) {
    if severity != NOTIFICATION {
        let messages = &*to.cast::<Messages>();
        messages.lock().unwrap().push(CStr::from_ptr(text).to_string_lossy().into_owned());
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
        /// What the test programs call.
        pub struct Gl { $(pub $field: unsafe extern "system" fn($($kind),*) $(-> $result)?,)* }

        impl Gl {
            /// For the context that is current.
            fn load() -> Self {
                type Found = unsafe extern "system" fn() -> isize;
                Self { $($field: {
                    let found = find($name).unwrap_or_else(|| panic!("no function {:?}", $name));
                    unsafe { std::mem::transmute::<Found, unsafe extern "system" fn($($kind),*) $(-> $result)?>(found) }
                },)* }
            }
        }
    };
}

functions! {
    get_error: fn() -> u32 = c"glGetError";
    get_string_indexed: fn(u32, u32) -> *const c_char = c"glGetStringi";
    get_windows_extensions: fn(*mut c_void) -> *const c_char = c"wglGetExtensionsStringARB";
    get_integers: fn(u32, *mut i32) = c"glGetIntegerv";
    is_enabled: fn(u32) -> u8 = c"glIsEnabled";
    is_enabled_indexed: fn(u32, u32) -> u8 = c"glIsEnabledi";
    enable: fn(u32) = c"glEnable";
    disable: fn(u32) = c"glDisable";
    disable_indexed: fn(u32, u32) = c"glDisablei";
    viewport: fn(i32, i32, i32, i32) = c"glViewport";
    scissor: fn(i32, i32, i32, i32) = c"glScissor";
    colour_mask: fn(u8, u8, u8, u8) = c"glColorMask";
    depth_mask: fn(u8) = c"glDepthMask";
    clear_colour: fn(f32, f32, f32, f32) = c"glClearColor";
    clear_buffer: fn(u32, i32, *const f32) = c"glClearBufferfv";
    active_texture: fn(u32) = c"glActiveTexture";
    generate_textures: fn(i32, *mut u32) = c"glGenTextures";
    delete_textures: fn(i32, *const u32) = c"glDeleteTextures";
    is_texture: fn(u32) -> u8 = c"glIsTexture";
    bind_texture: fn(u32, u32) = c"glBindTexture";
    image_2d: fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void) = c"glTexImage2D";
    image_3d: fn(u32, i32, i32, i32, i32, i32, i32, u32, u32, *const c_void) = c"glTexImage3D";
    get_image: fn(u32, i32, u32, u32, *mut c_void) = c"glGetTexImage";
    multisample_2d: fn(u32, i32, u32, i32, i32, u8) = c"glTexImage2DMultisample";
    multisample_3d: fn(u32, i32, u32, i32, i32, i32, u8) = c"glTexImage3DMultisample";
    level_parameter: fn(u32, i32, u32, *mut i32) = c"glGetTexLevelParameteriv";
    texture_parameter: fn(u32, u32, *mut i32) = c"glGetTextureParameteriv";
    generate_render_buffers: fn(i32, *mut u32) = c"glGenRenderbuffers";
    delete_render_buffers: fn(i32, *const u32) = c"glDeleteRenderbuffers";
    bind_render_buffer: fn(u32, u32) = c"glBindRenderbuffer";
    render_buffer_storage: fn(u32, i32, u32, i32, i32) = c"glRenderbufferStorageMultisample";
    render_buffer_parameter: fn(u32, u32, *mut i32) = c"glGetRenderbufferParameteriv";
    generate_framebuffers: fn(i32, *mut u32) = c"glGenFramebuffers";
    delete_framebuffers: fn(i32, *const u32) = c"glDeleteFramebuffers";
    bind_framebuffer: fn(u32, u32) = c"glBindFramebuffer";
    framebuffer_texture: fn(u32, u32, u32, i32) = c"glFramebufferTexture";
    framebuffer_layer: fn(u32, u32, u32, i32, i32) = c"glFramebufferTextureLayer";
    framebuffer_render_buffer: fn(u32, u32, u32, u32) = c"glFramebufferRenderbuffer";
    framebuffer_status: fn(u32) -> u32 = c"glCheckFramebufferStatus";
    draw_buffer: fn(u32) = c"glDrawBuffer";
    read_buffer: fn(u32) = c"glReadBuffer";
    generate_buffers: fn(i32, *mut u32) = c"glGenBuffers";
    bind_buffer: fn(u32, u32) = c"glBindBuffer";
    debug_callback: fn(Option<DebugMessage>, *const c_void) = c"glDebugMessageCallback";
}

impl Gl {
    /// One number of the context's state.
    pub fn integer(&self, name: u32) -> i32 {
        let mut values = [0; 4];
        unsafe { (self.get_integers)(name, values.as_mut_ptr()) };
        values[0]
    }
}

/// A window that is never shown.
pub struct Window {
    window: HWND,
    pub device_context: HDC,
}

impl Window {
    pub fn new() -> Self {
        unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            DefWindowProcW(window, message, w, l)
        }
        unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            let name = w!("openvrx-graphics-test");
            let class = WNDCLASSW { style: CS_OWNDC, lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: name, ..Default::default() };
            // Fails when an earlier window has registered it, which is fine.
            RegisterClassW(&class);
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), name, name, WINDOW_STYLE(0), 0, 0, 32, 32, None, None, instance, None)
                .expect("a window");
            Self { window, device_context: GetDC(window) }
        }
    }

    /// Give it the pixels a game asks for.
    fn choose_pixels(&self) -> bool {
        let wanted = PIXELFORMATDESCRIPTOR {
            nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            ..Default::default()
        };
        unsafe { SetPixelFormat(self.device_context, ChoosePixelFormat(self.device_context, &wanted), &wanted) }.is_ok()
    }

    /// Give it pixels of Microsoft's software renderer, if there are any.
    fn choose_software_pixels(&self) -> bool {
        const GENERIC: PFD_FLAGS = PFD_FLAGS(0x40);
        const GENERIC_BUT_FASTER: PFD_FLAGS = PFD_FLAGS(0x1000);
        let size = std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u32;
        let mut format = PIXELFORMATDESCRIPTOR::default();
        let count = unsafe { DescribePixelFormat(self.device_context, 1, size, None) };
        (1..=count).any(|i| unsafe {
            DescribePixelFormat(self.device_context, i, size, Some(&mut format));
            format.dwFlags.contains(GENERIC | PFD_SUPPORT_OPENGL | PFD_DRAW_TO_WINDOW)
                && !format.dwFlags.contains(GENERIC_BUT_FASTER)
                && format.iPixelType == PFD_TYPE_RGBA
                && SetPixelFormat(self.device_context, i, &format).is_ok()
        })
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // It goes with the process if that fails.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

/// How a program makes its context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The way it was before there were versions to choose from.
    Old,
    /// With this version and nothing that is out of date, and with the
    /// driver's debug layer.
    Core(i32, i32),
}

/// A window's context.  It is current on the thread that makes it.
pub struct GlContext {
    // Goes before the window.
    pub context: HGLRC,
    pub window: Window,
    pub gl: Arc<Gl>,
    /// The driver has its address.
    messages: Arc<Messages>,
}

impl GlContext {
    /// `None` when there is no OpenGL of that kind here.
    pub fn new(kind: Kind) -> Option<Self> {
        let window = Window::new();
        if !window.choose_pixels() {
            return None;
        }
        unsafe {
            let dc = window.device_context;
            let old = wglCreateContext(dc).ok()?;
            wglMakeCurrent(dc, old).ok()?;
            // Where there is only the software renderer, this isn't there.
            let create = wglGetProcAddress(s!("wglCreateContextAttribsARB"));
            let mut context = old;
            if let (Kind::Core(major, minor), Some(create)) = (kind, create) {
                let create = std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void,
                >(create);
                // WGL_CONTEXT_MAJOR_VERSION_ARB, _MINOR_VERSION_,
                // _PROFILE_MASK_ (core) and _FLAGS_ (debug).
                let attributes = [0x2091, major, 0x2092, minor, 0x9126, 1, 0x2094, 1, 0];
                context = HGLRC(create(dc.0, std::ptr::null_mut(), attributes.as_ptr()));
                let made = !context.is_invalid() && wglMakeCurrent(dc, context).is_ok();
                wglDeleteContext(old).unwrap();
                if !made {
                    return None;
                }
            }
            if create.is_none() {
                wglMakeCurrent(None, None).unwrap();
                wglDeleteContext(old).unwrap();
                return None;
            }
            let (gl, messages) = (Gl::load(), Arc::<Messages>::default());
            (gl.enable)(DEBUG_OUTPUT);
            // So that a message comes while the wrong call runs.
            (gl.enable)(DEBUG_OUTPUT_SYNCHRONOUS);
            (gl.debug_callback)(Some(on_message), Arc::as_ptr(&messages).cast());
            Some(Self { context, window, gl: Arc::new(gl), messages })
        }
    }

    /// A context of Microsoft's software renderer, as a program gets it when
    /// the graphics driver isn't installed.
    pub fn software() -> Option<SoftwareContext> {
        let window = Window::new();
        if !window.choose_software_pixels() {
            return None;
        }
        unsafe {
            let context = wglCreateContext(window.device_context).ok()?;
            wglMakeCurrent(window.device_context, context).ok()?;
            Some(SoftwareContext { context, window })
        }
    }

    /// Whether the driver has an extension, be it of OpenGL or of its part in
    /// Windows.
    pub fn has(&self, extension: &str) -> bool {
        const EXTENSIONS: u32 = 0x1F03;
        const NUM_EXTENSIONS: u32 = 0x821D;
        let gl = &self.gl;
        let mut names = (0..gl.integer(NUM_EXTENSIONS)).map(|i| unsafe { CStr::from_ptr((gl.get_string_indexed)(EXTENSIONS, i as u32)) });
        let of_windows = unsafe { CStr::from_ptr((gl.get_windows_extensions)(self.window.device_context.0)) };
        names.any(|name| name.to_bytes() == extension.as_bytes()) || of_windows.to_string_lossy().split_whitespace().any(|name| name == extension)
    }

    /// What the driver complained about since the last call.
    pub fn messages(&self) -> Vec<String> {
        std::mem::take(&mut self.messages.lock().unwrap())
    }

    /// Make it current on this thread.
    pub fn make_current(&self) {
        unsafe { wglMakeCurrent(self.window.device_context, self.context) }.expect("the context becomes current");
    }
}

/// Have no context on this thread.
pub fn make_none_current() {
    unsafe { wglMakeCurrent(None, None) }.expect("no context is current");
}

/// The context of this thread; 0 for none.
pub fn current() -> usize {
    unsafe { wglGetCurrentContext() }.0 as usize
}

impl Drop for GlContext {
    fn drop(&mut self) {
        delete(self.context);
    }
}

/// See [`GlContext::software`].
pub struct SoftwareContext {
    context: HGLRC,
    pub window: Window,
}

impl Drop for SoftwareContext {
    fn drop(&mut self) {
        delete(self.context);
    }
}

fn delete(context: HGLRC) {
    unsafe {
        if wglGetCurrentContext() == context {
            make_none_current();
        }
        // It goes with the process if that fails.
        let _ = wglDeleteContext(context);
    }
}
