//! Messages for developers (`XR_EXT_debug_utils`).
//!
//! A program sets up messengers, and everything this library has to
//! complain about goes to them as well as to the log.  Programs and engines
//! can also name their objects, label what they are doing, and send messages
//! of their own.

use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::{Arc, Mutex};

use crate::border::{find, guard, input, list, optional_input, text, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::handles::MESSENGERS;
use crate::instance::Instance;
use crate::lock;
use crate::sys::*;

/// Longest text a program may pass for a message, a name or a label.
const MAX_TEXT: usize = 64 * 1024;

/// Somebody who wants to hear messages.
#[derive(Clone)]
pub struct Messenger {
    /// Whose it is.  0 for one that only exists while an instance is
    /// created or destroyed.
    pub instance: u64,
    severities: XrDebugUtilsMessageSeverityFlagsEXT,
    types: XrDebugUtilsMessageTypeFlagsEXT,
    callback: PFN_xrDebugUtilsMessengerCallbackEXT,
    /// The program's pointer, passed back as it is.
    user_data: usize,
}

impl Messenger {
    fn new(instance: u64, info: &XrDebugUtilsMessengerCreateInfoEXT) -> Outcome<Self> {
        let callback = info.user_callback.ok_or_else(|| Failure::invalid("userCallback is null"))?;
        if info.message_severities == 0 || info.message_types == 0 {
            return Err(Failure::invalid("a messenger without severities or without types would never hear anything"));
        }
        Ok(Self { instance, severities: info.message_severities, types: info.message_types, callback, user_data: info.user_data as usize })
    }
}

/// A messenger for the time an instance is created or destroyed.
pub struct Temporary(u64);

impl Temporary {
    /// Let it listen until this object is dropped.
    pub fn new(messenger: &Messenger) -> Outcome<Self> {
        MESSENGERS.insert(messenger.clone()).map(Self)
    }
}

/// The messenger a program linked to `XrInstanceCreateInfo`, if it did.
///
/// # Safety
/// `next` must be null or start a chain of structures.
pub unsafe fn linked_messenger(next: *const c_void) -> Outcome<Option<Messenger>> {
    // SAFETY: passed on to the caller.
    unsafe { find::<XrDebugUtilsMessengerCreateInfoEXT>(next) }.map(|info| Messenger::new(0, info)).transpose()
}

impl Drop for Temporary {
    fn drop(&mut self) {
        // It can only be gone already if the program guessed its handle.
        let _ = MESSENGERS.remove(self.0);
    }
}

/// What a program is doing in a session.
#[derive(Default)]
struct Labels {
    /// Regions that have begun and not ended, the outermost first.
    regions: Vec<CString>,
    /// The single label set since then.
    single: Option<CString>,
}

/// Names and labels a program gave.
#[derive(Default)]
pub struct Names {
    objects: Mutex<HashMap<(XrObjectType, u64), CString>>,
    labels: Mutex<HashMap<u64, Labels>>,
}

impl Names {
    /// A session has ended.
    pub fn forget_session(&self, session: u64) {
        lock(&self.labels).remove(&session);
    }

    /// The labels of all sessions (there is hardly ever more than one), the
    /// newest first.
    fn current_labels(&self) -> Vec<CString> {
        let labels = lock(&self.labels);
        labels.values().flat_map(|l| l.single.iter().chain(l.regions.iter().rev())).cloned().collect()
    }
}

/// Tell every messenger that wants to know.  No lock may be held: the
/// program gets called.
pub fn tell(severity: XrDebugUtilsMessageSeverityFlagsEXT, kind: XrDebugUtilsMessageTypeFlagsEXT, function: &str, id: &str, message: &str) {
    let messengers = MESSENGERS.all();
    if messengers.is_empty() {
        return;
    }
    let text = |text: &str| CString::new(text.replace('\0', " ")).unwrap_or_default();
    let (function, id, message) = (text(function), text(id), text(message));
    let data = XrDebugUtilsMessengerCallbackDataEXT {
        message_id: id.as_ptr(),
        function_name: function.as_ptr(),
        message: message.as_ptr(),
        ..Default::default()
    };
    call(&messengers, severity, kind, data);
}

/// Call the messengers that want this kind of message.
fn call(
    messengers: &[Arc<Messenger>],
    severity: XrDebugUtilsMessageSeverityFlagsEXT,
    kind: XrDebugUtilsMessageTypeFlagsEXT,
    data: XrDebugUtilsMessengerCallbackDataEXT,
) {
    for messenger in messengers.iter().filter(|m| m.severities & severity != 0 && m.types & kind != 0) {
        let labels = match crate::handles::INSTANCES.get(messenger.instance) {
            Ok(instance) => instance.names.current_labels(),
            Err(_) => Vec::new(),
        };
        let mut labels: Vec<_> = labels.iter().map(|label| XrDebugUtilsLabelEXT { label_name: label.as_ptr(), ..Default::default() }).collect();
        let data = XrDebugUtilsMessengerCallbackDataEXT {
            session_label_count: labels.len() as u32,
            session_labels: if labels.is_empty() { std::ptr::null_mut() } else { labels.as_mut_ptr() },
            ..data
        };
        // SAFETY: the program gave this function for this purpose; all texts
        // and lists live until it returns.  What it returns has no meaning
        // for messages of a runtime.
        unsafe { (messenger.callback)(severity, kind, &data, messenger.user_data as *mut c_void) };
    }
}

fn instance_with_extension(handle: XrInstance) -> Outcome<Arc<Instance>> {
    let instance = handle.get()?;
    instance.need(Extension::DebugUtils)?;
    Ok(instance)
}

/// `xrCreateDebugUtilsMessengerEXT`
pub unsafe extern "system" fn create_messenger(
    instance: XrInstance,
    info: *const XrDebugUtilsMessengerCreateInfoEXT,
    messenger: *mut XrDebugUtilsMessengerEXT,
) -> XrResult {
    guard("xrCreateDebugUtilsMessengerEXT", || {
        let owner = instance_with_extension(instance)?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(messenger, "messenger")?) };
        out.set(XrDebugUtilsMessengerEXT(MESSENGERS.insert(Messenger::new(owner.handle.0, info)?)?));
        Ok(XrResult::SUCCESS)
    })
}

/// `xrDestroyDebugUtilsMessengerEXT`
pub unsafe extern "system" fn destroy_messenger(messenger: XrDebugUtilsMessengerEXT) -> XrResult {
    guard("xrDestroyDebugUtilsMessengerEXT", || MESSENGERS.remove(messenger.0).map(|_| XrResult::SUCCESS))
}

/// `xrSetDebugUtilsObjectNameEXT`
pub unsafe extern "system" fn set_object_name(instance: XrInstance, info: *const XrDebugUtilsObjectNameInfoEXT) -> XrResult {
    guard("xrSetDebugUtilsObjectNameEXT", || {
        let instance = instance_with_extension(instance)?;
        // SAFETY: the program passes pointers as the specification says.
        let info = unsafe { input(info, "nameInfo") }?;
        if info.object_handle == 0 {
            return Err(Failure::new(XrResult::ERROR_HANDLE_INVALID, "objectHandle is XR_NULL_HANDLE"));
        }
        // SAFETY: as above.
        let name = if info.object_name.is_null() { "" } else { unsafe { text(info.object_name, MAX_TEXT, "objectName") }? };
        let key = (info.object_type, info.object_handle);
        tracing::debug!("object {:#x} of type {} is called {name:?}", key.1, key.0);
        let mut names = lock(&instance.names.objects);
        match CString::new(name) {
            // An empty name takes the old one away.
            Ok(name) if !name.is_empty() => names.insert(key, name),
            _ => names.remove(&key),
        };
        Ok(XrResult::SUCCESS)
    })
}

/// `xrSubmitDebugUtilsMessageEXT`
pub unsafe extern "system" fn submit_message(
    instance: XrInstance,
    severity: XrDebugUtilsMessageSeverityFlagsEXT,
    types: XrDebugUtilsMessageTypeFlagsEXT,
    data: *const XrDebugUtilsMessengerCallbackDataEXT,
) -> XrResult {
    guard("xrSubmitDebugUtilsMessageEXT", || {
        let instance = instance_with_extension(instance)?;
        // SAFETY: the program passes pointers as the specification says.
        let (data, message, given) = unsafe {
            let data = input(data, "callbackData")?;
            (data, text(data.message, MAX_TEXT, "message")?, list(data.objects.cast_const(), data.object_count, "objects")?)
        };
        match severity {
            s if s >= XR_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT => tracing::error!(target: "program", "{message}"),
            s if s >= XR_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT => tracing::warn!(target: "program", "{message}"),
            s if s >= XR_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT => tracing::info!(target: "program", "{message}"),
            _ => tracing::debug!(target: "program", "{message}"),
        }
        // The names are looked up here, so that nothing is locked while the
        // messengers are called.
        let names: Vec<Option<CString>> = {
            let names = lock(&instance.names.objects);
            given.iter().map(|object| names.get(&(object.object_type, object.object_handle)).cloned()).collect()
        };
        let mut objects = given.to_vec();
        for (object, name) in objects.iter_mut().zip(&names) {
            if let (true, Some(name)) = (object.object_name.is_null(), name) {
                object.object_name = name.as_ptr();
            }
        }
        let own: Vec<_> = MESSENGERS.all().into_iter().filter(|m| m.instance == instance.handle.0).collect();
        let objects_pointer = if objects.is_empty() { std::ptr::null_mut() } else { objects.as_mut_ptr() };
        call(&own, severity, types, XrDebugUtilsMessengerCallbackDataEXT { objects: objects_pointer, ..*data });
        Ok(XrResult::SUCCESS)
    })
}

/// Change the labels of a session.
fn change_labels(session: XrSession, change: impl FnOnce(&mut Labels) -> Outcome<()>) -> Outcome {
    let session = session.get()?;
    session.instance.need(Extension::DebugUtils)?;
    change(lock(&session.instance.names.labels).entry(session.handle.0).or_default())?;
    Ok(XrResult::SUCCESS)
}

/// # Safety
/// `info` must be null or point to a label.
unsafe fn label(info: *const XrDebugUtilsLabelEXT) -> Outcome<CString> {
    // SAFETY: passed on to the caller.
    let name = unsafe { text(optional_input(info, "labelInfo")?.map_or(std::ptr::null(), |l| l.label_name), MAX_TEXT, "labelName") }?;
    CString::new(name).map_err(|_| Failure::invalid("labelName has a zero in it"))
}

/// `xrSessionBeginDebugUtilsLabelRegionEXT`
pub unsafe extern "system" fn begin_label_region(session: XrSession, info: *const XrDebugUtilsLabelEXT) -> XrResult {
    guard("xrSessionBeginDebugUtilsLabelRegionEXT", || {
        // SAFETY: the program passes pointers as the specification says.
        let label = unsafe { label(info) }?;
        change_labels(session, |labels| {
            labels.single = None;
            labels.regions.push(label);
            Ok(())
        })
    })
}

/// `xrSessionEndDebugUtilsLabelRegionEXT`
pub unsafe extern "system" fn end_label_region(session: XrSession) -> XrResult {
    guard("xrSessionEndDebugUtilsLabelRegionEXT", || {
        change_labels(session, |labels| {
            labels.single = None;
            labels.regions.pop().map(|_| ()).ok_or_else(|| Failure::new(XrResult::ERROR_CALL_ORDER_INVALID, "no label region has begun"))
        })
    })
}

/// `xrSessionInsertDebugUtilsLabelEXT`
pub unsafe extern "system" fn insert_label(session: XrSession, info: *const XrDebugUtilsLabelEXT) -> XrResult {
    guard("xrSessionInsertDebugUtilsLabelEXT", || {
        // SAFETY: the program passes pointers as the specification says.
        let label = unsafe { label(info) }?;
        change_labels(session, |labels| {
            labels.single = Some(label);
            Ok(())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    /// What a messenger heard, and how it was called.
    #[derive(Default)]
    struct Heard(Mutex<Vec<(u64, String, String)>>);

    unsafe extern "system" fn listen(
        severity: XrDebugUtilsMessageSeverityFlagsEXT,
        _: XrDebugUtilsMessageTypeFlagsEXT,
        data: *const XrDebugUtilsMessengerCallbackDataEXT,
        heard: *mut c_void,
    ) -> XrBool32 {
        // SAFETY: the test passes a `Heard`, and `call` complete data.
        unsafe {
            let data = &*data;
            let text = |text| CStr::from_ptr(text).to_str().unwrap().to_owned();
            lock(&(*heard.cast::<Heard>()).0).push((severity, text(data.function_name), text(data.message)));
        }
        XR_FALSE
    }

    #[test]
    fn a_messenger_hears_what_it_asked_for_and_only_while_it_exists() {
        let heard = Heard::default();
        let mut info = XrDebugUtilsMessengerCreateInfoEXT {
            message_severities: XR_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT,
            message_types: XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT,
            user_callback: Some(listen),
            user_data: (&raw const heard).cast_mut().cast(),
            ..Default::default()
        };
        let say = |severity, kind, text: &str| tell(severity, kind, "xrTestOfMessages", "id", text);
        let (error, warning) = (XR_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT, XR_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT);
        let validation = XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT;
        {
            let _messenger = Temporary::new(&Messenger::new(0, &info).unwrap()).unwrap();
            say(error, validation, "one");
            say(warning, validation, "not asked for");
            say(error, XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, "neither");
            say(error, validation, "two\0three");
        }
        say(error, validation, "too late");
        let heard: Vec<_> = lock(&heard.0).iter().filter(|(_, function, _)| function == "xrTestOfMessages").cloned().collect();
        assert_eq!(heard.iter().map(|(s, _, text)| (*s, text.as_str())).collect::<Vec<_>>(), [(error, "one"), (error, "two three")]);

        info.user_callback = None;
        assert!(Messenger::new(0, &info).is_err());
    }
}
