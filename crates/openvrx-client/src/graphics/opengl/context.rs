//! The program's rendering context: getting into it, and leaving it as it was.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::{Mutex, MutexGuard};

use super::functions::{error_name, Functions, Library, Table};
use super::{refuse, Sharing};
use crate::connection::lock;
use crate::ClientError;

/// How many errors OpenGL is asked for at a time.  It keeps one of each
/// kind, but a context that was lost reports the same one forever.
const MOST_ERRORS: usize = 16;

/// A context and the window it draws to.
///
/// Windows counts contexts: the handle of one that is gone belongs to another
/// one only after 255 more were made (measured on Windows 11).  So a handle
/// is enough to recognize a context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    /// `HDC`.
    device_context: usize,
    /// `HGLRC`.
    context: usize,
}

impl Binding {
    /// What is current on this thread.
    fn current(library: &Library) -> Self {
        // SAFETY: plain calls without conditions.
        unsafe { Self { device_context: (library.current_device_context)() as usize, context: (library.current_context)() as usize } }
    }

    /// Make it current on this thread; zeros mean nothing.
    fn make_current(self, library: &Library) -> std::io::Result<()> {
        // SAFETY: Windows checks the handles.
        if unsafe { (library.make_current)(self.device_context as *mut c_void, self.context as *mut c_void) } != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

/// Deletes something the library made in the program's context.
type Deletion = Box<dyn FnOnce(&Gl<'_>) + Send>;

/// The program's context and its functions.
pub(super) struct Context {
    library: &'static Library,
    binding: Binding,
    functions: Functions,
    /// How its driver shares textures.
    pub sharing: Sharing,
    /// Each viewport has a scissor test of its own.
    has_viewport_arrays: bool,
    /// What nobody needs any more, until the context can be used again.
    doomed: Mutex<Vec<Deletion>>,
}

impl Context {
    /// For a device context (`HDC`) and a rendering context (`HGLRC`), and
    /// maybe for a certain way of sharing textures.
    pub(super) fn new(device_context: *mut c_void, context: *mut c_void, sharing: Option<Sharing>) -> Result<Self, ClientError> {
        if device_context.is_null() || context.is_null() {
            return Err(refuse("the program passed no context, or no device context"));
        }
        let library = Library::loaded()?;
        let binding = Binding { device_context: device_context as usize, context: context as usize };
        let _entered = Entered::new(library, binding)?;
        let driver = library.driver();
        let sharing = driver.sharing(sharing)?;
        tracing::debug!(?sharing, "a program that draws with OpenGL");
        let has_viewport_arrays = driver.has_viewport_arrays();
        Ok(Self { library, binding, functions: library.functions()?, sharing, has_viewport_arrays, doomed: Mutex::default() })
    }

    /// For the one that is current on this thread.
    pub(super) fn current() -> Result<Self, ClientError> {
        let binding = Binding::current(Library::loaded()?);
        if binding.context == 0 {
            return Err(refuse("no context is current on this thread"));
        }
        Self::new(binding.device_context as *mut c_void, binding.context as *mut c_void, None)
    }

    /// Whether it is current on this thread.
    pub(super) fn is_current(&self) -> bool {
        Binding::current(self.library).context == self.binding.context
    }

    /// Use the context on this thread.  It may be current here already, or
    /// nowhere; while it is current on another thread it can't be used.
    pub(super) fn enter(&self) -> Result<Gl<'_>, ClientError> {
        let gl = Gl { _entered: Entered::new(self.library, self.binding)?, context: self };
        // The program's errors would be taken for ours.
        if let Some(error) = gl.error() {
            tracing::trace!(error, "the program made an OpenGL error and has not asked for it");
        }
        let doomed = std::mem::take(&mut *lock(&self.doomed));
        if !doomed.is_empty() {
            doomed.into_iter().for_each(|delete| delete(&gl));
            gl.forget_errors();
        }
        Ok(gl)
    }

    /// Delete something, now or as soon as the context can be used.  If that
    /// never happens, the context takes it along.
    ///
    /// `delete` must not own anything that keeps this object alive.
    pub(super) fn discard(&self, delete: impl FnOnce(&Gl<'_>) + Send + 'static) {
        lock(&self.doomed).push(Box::new(delete));
        if let Err(error) = self.enter() {
            // Also when the program has destroyed its context.
            tracing::debug!(%error, "an OpenGL object can't be deleted now");
        }
    }
}

/// Taken while a context is current only because of this library.  Calls on
/// several threads would otherwise keep it from each other.
static TURN: Mutex<()> = Mutex::new(());

/// A context is current on this thread.  Dropping this brings back the one
/// that was current before.
struct Entered {
    library: &'static Library,
    /// What to bring back.  `None` when the context was current already.
    before: Option<(Binding, MutexGuard<'static, ()>)>,
    /// Belongs to this thread.
    _here: PhantomData<*const ()>,
}

impl Entered {
    fn new(library: &'static Library, wanted: Binding) -> Result<Self, ClientError> {
        let before = Binding::current(library);
        if before.context == wanted.context {
            return Ok(Self { library, before: None, _here: PhantomData });
        }
        let turn = lock(&TURN);
        // Also when this fails: Windows then leaves the thread without any.
        let entered = Self { library, before: Some((before, turn)), _here: PhantomData };
        match wanted.make_current(library) {
            Ok(()) => Ok(entered),
            Err(error) => Err(refuse(format_args!(
                "the program's context can't be used here ({error}); it has to be current on this thread, or on none"
            ))),
        }
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        let Some((before, _turn)) = self.before.take() else { return };
        if let Err(error) = before.make_current(self.library) {
            tracing::error!(%error, "the OpenGL context that was current before could not be brought back");
        }
    }
}

/// The functions of a context, for as long as it is current on this thread.
pub(super) struct Gl<'a> {
    context: &'a Context,
    _entered: Entered,
}

impl Deref for Gl<'_> {
    type Target = Functions;

    fn deref(&self) -> &Functions {
        &self.context.functions
    }
}

impl<'a> Gl<'a> {
    /// More functions of this context.
    pub(super) fn functions<T: Table>(&self) -> Result<T, ClientError> {
        self.context.library.functions()
    }

    /// The first error since the last call, if there was any.
    fn error(&self) -> Option<String> {
        // SAFETY: a plain call without conditions.
        let next = || Some(unsafe { (self.get_error)() }).filter(|error| *error != 0);
        let first = next()?;
        // The others follow from it.
        for _ in 1..MOST_ERRORS {
            if next().is_none() {
                break;
            }
        }
        Some(error_name(first))
    }

    /// Go on as if nothing had gone wrong since the last call.
    pub(super) fn forget_errors(&self) {
        if let Some(error) = self.error() {
            tracing::debug!(error, "an OpenGL error that doesn't matter");
        }
    }

    /// Make an error out of what went wrong since the last call.
    pub(super) fn check(&self, what: &str) -> Result<(), ClientError> {
        match self.error() {
            None => Ok(()),
            Some(error) => Err(refuse(format_args!("{what}: {error}"))),
        }
    }

    /// Turn a capability on or off until the result is dropped.
    pub(super) fn switch(&self, capability: Capability, on: bool) -> Switched<'_, 'a> {
        // SAFETY: every context from 3.0 on has these capabilities.  With
        // several viewports, this asks for the first one's scissor test, and
        // that is the one that counts for copies.
        let was = unsafe { (self.is_enabled)(capability as u32) } != 0;
        let switched = Switched { gl: self, capability, back: (was != on).then_some(was) };
        if was != on {
            switched.set(on);
        }
        switched
    }
}

/// What changes the result of a copy, and is the program's to decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Capability {
    /// `GL_SCISSOR_TEST`.
    Scissor = 0x0C11,
    /// `GL_FRAMEBUFFER_SRGB`.
    Srgb = 0x8DB9,
    /// `GL_RASTERIZER_DISCARD`.  NVIDIA's driver leaves out copies as well
    /// while it is on.
    Discard = 0x8C89,
}

/// A capability that is how the library needs it, until this is dropped.
pub(super) struct Switched<'g, 'a> {
    gl: &'g Gl<'a>,
    capability: Capability,
    /// How it was, if that was different.
    back: Option<bool>,
}

impl Switched<'_, '_> {
    fn set(&self, on: bool) {
        let gl = self.gl;
        // Without an index, the scissor tests of all viewports would change.
        let indexed = self.capability == Capability::Scissor && gl.context.has_viewport_arrays;
        // SAFETY: as in `Gl::switch`.
        unsafe {
            match (indexed, on) {
                (true, true) => (gl.enable_indexed)(self.capability as u32, 0),
                (true, false) => (gl.disable_indexed)(self.capability as u32, 0),
                (false, true) => (gl.enable)(self.capability as u32),
                (false, false) => (gl.disable)(self.capability as u32),
            }
        }
    }
}

impl Drop for Switched<'_, '_> {
    fn drop(&mut self) {
        if let Some(was) = self.back {
            self.set(was);
        }
    }
}
