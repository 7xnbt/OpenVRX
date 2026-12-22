//! An instance: one program's use of the runtime.

use std::ffi::c_char;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use openvrx_client::{AppIdentity, ClientError, ConnectOptions, RuntimeLink};
use openvrx_ipc::session::DisplayDetail;
use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN};

use crate::border::{fixed_text, guard, input, list, output, text, write_text, Out};
use crate::debug::{linked_messenger, Messenger, Names, Temporary};
use crate::error::{Failure, Outcome};
use crate::events::Queue;
use crate::extensions::{Enabled, Extension, VERSION_1_1};
use crate::handles::{ACTIONS, ACTION_SETS, INSTANCES, MESSENGERS, SESSIONS};
use crate::input::{paths::Paths, trackers, Suggestions};
use crate::loader::enabled_extensions;
use crate::session::Session;
use crate::sys::*;
use crate::{lock, RUNTIME_NAME};

/// How long a lost connection may take to come back.  The program waits.
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// An instance.
pub struct Instance {
    /// Its own handle.
    pub handle: XrInstance,
    /// What the program calls itself.
    pub name: String,
    /// The version of OpenXR the program was written for.
    pub api_version: XrVersion,
    /// The extensions it uses.
    pub enabled: Enabled,
    /// What it hasn't been told yet.
    pub events: Queue,
    /// Names and labels for messages.
    pub names: Names,
    /// Its paths.
    pub paths: Paths,
    /// What it wants to do with which controller.
    pub suggestions: Suggestions,
    /// The trackers it was told about.
    pub trackers: trackers::Known,
    /// Graphics APIs it asked the requirements of, one bit each.
    pub requirements: AtomicU32,
    /// The Vulkan instance the program draws with, as far as it has told.
    pub vulkan_instance: AtomicUsize,
    link: Mutex<Arc<RuntimeLink>>,
    /// The headset's display as it was last seen: a program may go on asking
    /// about a headset that was unplugged.
    display: Mutex<Option<Arc<DisplayDetail>>>,
    /// The messenger for the end of the instance.
    messenger: Option<Messenger>,
}

impl Instance {
    /// Refuse a function of an extension that isn't enabled.
    pub fn need(&self, extension: Extension) -> Outcome<()> {
        if self.enabled.has(extension) {
            Ok(())
        } else {
            let text = format!("the program didn't enable {}", extension.name());
            Err(Failure::new(XrResult::ERROR_FUNCTION_UNSUPPORTED, text))
        }
    }

    /// The program was written for OpenXR 1.1.
    pub fn is_1_1(&self) -> bool {
        self.api_version >= VERSION_1_1
    }

    /// The connection to the runtime, which may have ended.
    pub fn link(&self) -> Arc<RuntimeLink> {
        Arc::clone(&lock(&self.link))
    }

    /// The connection to the runtime.  If that ended and another one is
    /// running, it is used from now on.  None is started: the user may have
    /// closed OpenVRX, and the program may ask ten times a second.
    pub fn living_link(&self) -> Result<Arc<RuntimeLink>, ClientError> {
        let link = self.link();
        if link.is_alive() {
            return Ok(link);
        }
        if !RuntimeLink::is_running() {
            return Err(ClientError::NotRunning);
        }
        let options = ConnectOptions { timeout: RECONNECT_TIMEOUT, ..ConnectOptions::application(link.identity().clone(), false) };
        let link = RuntimeLink::connect(&options)?;
        tracing::info!("the runtime was started again");
        *lock(&self.link) = Arc::clone(&link);
        Ok(link)
    }

    /// The headset's display, or how it was when it was last there.
    pub fn display(&self) -> Option<Arc<DisplayDetail>> {
        let link = self.link();
        self.remember_display(if link.is_alive() { link.display() } else { None })
    }

    /// Note down the display if there is one.  Returns the newest known.
    pub fn remember_display(&self, display: Option<Arc<DisplayDetail>>) -> Option<Arc<DisplayDetail>> {
        let mut known = lock(&self.display);
        if display.is_some() {
            *known = display;
        }
        known.clone()
    }

    /// Its sessions; there is hardly ever more than one.
    pub fn sessions(&self) -> Vec<Arc<Session>> {
        SESSIONS.all().into_iter().filter(|session| session.instance.handle == self.handle).collect()
    }

    /// Notice what has happened since the last time.
    fn follow(&self) {
        for session in self.sessions() {
            session.follow();
        }
        if self.enabled.has(Extension::ViveTracker) {
            trackers::follow(self);
        }
    }
}

/// Keep this library loaded until the process ends.
///
/// The loader unloads it when the program destroys its instance.  Other
/// threads of the program may still be in here then, and the log would point
/// into memory that is gone.
fn pin_library() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut module = Default::default();
        let address = PCWSTR((pin_library as fn()) as *const u16);
        // SAFETY: the address is inside this library.
        let pinned = unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, address, &mut module) };
        if let Err(error) = pinned {
            tracing::warn!(%error, "the library can't make sure that it stays loaded");
        }
    });
}

/// `xrCreateInstance`
pub unsafe extern "system" fn create(info: *const XrInstanceCreateInfo, instance: *mut XrInstance) -> XrResult {
    guard("xrCreateInstance", || {
        let identity = AppIdentity::current();
        openvrx_client::log::init(&identity);
        pin_library();
        // SAFETY: the program passes pointers as the specification says.
        let (info, out, messenger) = unsafe {
            let info = input(info, "createInfo")?;
            (info, Out::new(instance, "instance")?, linked_messenger(info.next)?)
        };
        let _listening = messenger.as_ref().map(Temporary::new).transpose()?;
        // A failure has to be reported while the messenger listens.
        Ok(guard("xrCreateInstance", || {
            // SAFETY: as above.
            out.set(unsafe { create_instance(info, identity.clone(), messenger.clone()) }?);
            Ok(XrResult::SUCCESS)
        }))
    })
}

/// # Safety
/// The pointers in `info` must be as the specification says.
unsafe fn create_instance(info: &XrInstanceCreateInfo, identity: AppIdentity, messenger: Option<Messenger>) -> Outcome<XrInstance> {
    if info.create_flags != 0 {
        return Err(Failure::invalid(format!("createFlags is {:#x}; no flag is defined", info.create_flags)));
    }
    let application = &info.application_info;
    let name = fixed_text(&application.application_name, "applicationName")?;
    if name.is_empty() {
        return Err(Failure::new(XrResult::ERROR_NAME_INVALID, "applicationName is empty"));
    }
    let engine = fixed_text(&application.engine_name, "engineName")?;
    let version = application.api_version;
    let shown = |v| format!("{}.{}.{}", version_major(v), version_minor(v), version_patch(v));
    if version_major(version) != 1 || version_minor(version) > 1 {
        let text = format!("the program wants OpenXR {}; this runtime has 1.0 and 1.1", shown(version));
        return Err(Failure::new(XrResult::ERROR_API_VERSION_UNSUPPORTED, text));
    }
    let names = list(info.enabled_extension_names, info.enabled_extension_count, "enabledExtensionNames")?;
    let names = names.iter().map(|name| text(*name, XR_MAX_EXTENSION_NAME_SIZE, "an extension's name")).collect::<Outcome<Vec<_>>>()?;
    let enabled = enabled_extensions(&names)?;
    tracing::info!(
        program = name,
        version = application.application_version,
        engine,
        engine_version = application.engine_version,
        openxr = shown(version),
        extensions = ?enabled.names(),
        "the program creates an OpenXR instance"
    );
    let link = RuntimeLink::connect(&ConnectOptions::application(identity, true))
        .map_err(|error| Failure::runtime("cannot use the OpenVRX runtime", &error).with_code(XrResult::ERROR_RUNTIME_UNAVAILABLE))?;
    let (handle, _) = INSTANCES.insert_with(|handle| Instance {
        handle: XrInstance(handle),
        name: name.to_owned(),
        api_version: version,
        enabled,
        events: Queue::default(),
        names: Names::default(),
        paths: Paths::default(),
        suggestions: Suggestions::default(),
        trackers: trackers::Known::default(),
        requirements: AtomicU32::new(0),
        vulkan_instance: AtomicUsize::new(0),
        link: Mutex::new(link),
        display: Mutex::new(None),
        messenger,
    })?;
    Ok(XrInstance(handle))
}

/// `xrDestroyInstance`
pub unsafe extern "system" fn destroy(instance: XrInstance) -> XrResult {
    guard("xrDestroyInstance", || {
        let instance = instance.get()?;
        let _listening = instance.messenger.as_ref().map(Temporary::new).transpose()?;
        INSTANCES.remove(instance.handle.0)?;
        for session in SESSIONS.remove_where(|session| session.instance.handle == instance.handle) {
            session.close();
        }
        // Objects that threads of the program still use go when they are
        // done with them.
        drop(ACTIONS.remove_where(|action| action.instance == instance.handle));
        drop(ACTION_SETS.remove_where(|set| set.instance == instance.handle));
        drop(MESSENGERS.remove_where(|messenger| messenger.instance == instance.handle.0));
        tracing::info!(program = instance.name, "the OpenXR instance is gone");
        Ok(XrResult::SUCCESS)
    })
}

/// `xrGetInstanceProperties`
pub unsafe extern "system" fn properties(instance: XrInstance, properties: *mut XrInstanceProperties) -> XrResult {
    guard("xrGetInstanceProperties", || {
        instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let properties = unsafe { output(properties, "xrGetInstanceProperties", "instanceProperties") }?;
        properties.runtime_version = runtime_version();
        write_text(&mut properties.runtime_name, RUNTIME_NAME);
        Ok(XrResult::SUCCESS)
    })
}

/// The version of OpenVRX.
fn runtime_version() -> XrVersion {
    let part = |text: &str| text.parse::<u16>().unwrap_or(0);
    let (major, minor) = (part(env!("CARGO_PKG_VERSION_MAJOR")), part(env!("CARGO_PKG_VERSION_MINOR")));
    make_version(major, minor, part(env!("CARGO_PKG_VERSION_PATCH")).into())
}

/// `xrPollEvent`
pub unsafe extern "system" fn poll_event(instance: XrInstance, data: *mut XrEventDataBuffer) -> XrResult {
    guard("xrPollEvent", || {
        let instance = instance.get()?;
        // Programs must set the type again before each call, and many
        // forget; nothing depends on it.
        // SAFETY: the program passes pointers as the specification says.
        let buffer = unsafe { data.as_mut() }.ok_or_else(|| Failure::invalid("eventData is null"))?;
        instance.follow();
        Ok(if instance.events.next(buffer) { XrResult::SUCCESS } else { XrResult::EVENT_UNAVAILABLE })
    })
}

/// # Safety
/// `buffer` must be null or have room for 64 characters.
unsafe fn tell_name(instance: XrInstance, name: &str, buffer: *mut c_char) -> Outcome {
    const { assert!(XR_MAX_RESULT_STRING_SIZE == 64 && XR_MAX_STRUCTURE_NAME_SIZE == 64) };
    instance.get()?;
    let mut text = [0; 64];
    write_text(&mut text, name);
    // SAFETY: passed on to the caller.
    unsafe { Out::new(buffer.cast::<[u8; 64]>(), "buffer") }?.set(text);
    Ok(XrResult::SUCCESS)
}

/// `xrResultToString`
pub unsafe extern "system" fn result_to_string(instance: XrInstance, value: XrResult, buffer: *mut c_char) -> XrResult {
    // SAFETY: the program passes pointers as the specification says.
    guard("xrResultToString", || unsafe { tell_name(instance, &value.to_string(), buffer) })
}

/// `xrStructureTypeToString`
pub unsafe extern "system" fn structure_type_to_string(instance: XrInstance, value: XrStructureType, buffer: *mut c_char) -> XrResult {
    // SAFETY: the program passes pointers as the specification says.
    guard("xrStructureTypeToString", || unsafe { tell_name(instance, &value.to_string(), buffer) })
}

impl Instance {
    /// Note down that the program asked for a graphics API's requirements.
    pub fn asked_requirements(&self, api: crate::graphics::Api) {
        self.requirements.fetch_or(1 << api as u32, Ordering::AcqRel);
    }

    /// Whether it did.
    pub fn has_asked_requirements(&self, api: crate::graphics::Api) -> bool {
        self.requirements.load(Ordering::Acquire) & (1 << api as u32) != 0
    }
}
