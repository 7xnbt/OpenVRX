//! What the OpenXR loader asks before there is an instance.

use std::ffi::c_char;

use crate::border::{enumerate, enumerate_structures, guard, text, write_text, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::sys::*;
use crate::table::{self, Needs};

/// The version of OpenXR this runtime implements: the one its structures and
/// numbers were written down from.
pub const API_VERSION: XrVersion = make_version(1, 1, 54);

/// Version of the negotiation below.
const INTERFACE_VERSION: u32 = 1;

/// The one function the library exports: the loader asks with it whether
/// they understand each other, and where all other functions are.
///
/// # Safety
/// Both pointers must be null or point to the structures of the loader's
/// interface.
#[no_mangle]
pub unsafe extern "system" fn xrNegotiateLoaderRuntimeInterface(
    loader_info: *const XrNegotiateLoaderInfo,
    runtime_request: *mut XrNegotiateRuntimeRequest,
) -> XrResult {
    guard("xrNegotiateLoaderRuntimeInterface", || {
        let failed = |why: &'static str| Failure::new(XrResult::ERROR_INITIALIZATION_FAILED, why);
        // SAFETY: the loader passes pointers as its interface says.
        let (loader, request) = unsafe { (loader_info.as_ref(), runtime_request.as_mut()) };
        let (Some(loader), Some(request)) = (loader, request) else { return Err(failed("the loader passed no structures")) };
        let known = loader.struct_type == XrNegotiateLoaderInfo::STRUCT_TYPE
            && loader.struct_version == 1
            && loader.struct_size == size_of::<XrNegotiateLoaderInfo>()
            && request.struct_type == XrNegotiateRuntimeRequest::STRUCT_TYPE
            && request.struct_version == 1
            && request.struct_size == size_of::<XrNegotiateRuntimeRequest>();
        if !known {
            return Err(failed("the loader speaks of structures this runtime doesn't know"));
        }
        if !(loader.min_interface_version..=loader.max_interface_version).contains(&INTERFACE_VERSION) {
            return Err(failed("the loader wants another version of the negotiation"));
        }
        request.runtime_api_version =
            version_for(loader.min_api_version, loader.max_api_version).ok_or_else(|| failed("the loader wants another version of OpenXR"))?;
        request.runtime_interface_version = INTERFACE_VERSION;
        request.get_instance_proc_addr = Some(get_instance_proc_addr);
        Ok(XrResult::SUCCESS)
    })
}

/// The version to tell a loader that accepts those from `min` to `max`.
fn version_for(min: XrVersion, max: XrVersion) -> Option<XrVersion> {
    let version = API_VERSION.min(max);
    (version >= min.max(make_version(1, 0, 0))).then_some(version)
}

/// `xrGetInstanceProcAddr`
pub unsafe extern "system" fn get_instance_proc_addr(
    instance: XrInstance,
    name: *const c_char,
    function: *mut Option<PFN_xrVoidFunction>,
) -> XrResult {
    guard("xrGetInstanceProcAddr", || {
        // SAFETY: the program passes pointers as the specification says.
        let (out, name) = unsafe {
            let out = Out::new(function, "function")?;
            out.set(None);
            (out, text(name, 1024, "name")?)
        };
        let found = table::find(name);
        if instance == XrInstance::NULL {
            let found = found
                .filter(|f| f.needs == Needs::Nothing)
                .ok_or_else(|| Failure::expected(XrResult::ERROR_HANDLE_INVALID, format!("{name} can only be had with an instance")))?;
            out.set(Some(found.pointer));
            return Ok(XrResult::SUCCESS);
        }
        let instance = instance.get()?;
        // Engines ask for everything they have ever heard of.
        let missing = |why: &str| Failure::expected(XrResult::ERROR_FUNCTION_UNSUPPORTED, format!("{name} {why}"));
        let found = found.ok_or_else(|| missing("doesn't exist here"))?;
        if !found.needs.satisfied(instance.api_version, instance.enabled) {
            return Err(missing("belongs to an extension or a version the program didn't ask for"));
        }
        out.set(Some(found.pointer));
        Ok(XrResult::SUCCESS)
    })
}

/// `xrEnumerateApiLayerProperties`
pub unsafe extern "system" fn enumerate_api_layers(capacity: u32, count: *mut u32, properties: *mut XrApiLayerProperties) -> XrResult {
    // The loader knows the layers and normally answers itself.
    // SAFETY: the program passes pointers as the specification says.
    guard("xrEnumerateApiLayerProperties", || unsafe { enumerate(&[], capacity, count, properties) })
}

/// `xrEnumerateInstanceExtensionProperties`
pub unsafe extern "system" fn enumerate_extensions(
    layer: *const c_char,
    capacity: u32,
    count: *mut u32,
    properties: *mut XrExtensionProperties,
) -> XrResult {
    guard("xrEnumerateInstanceExtensionProperties", || {
        if !layer.is_null() {
            return Err(Failure::new(XrResult::ERROR_API_LAYER_NOT_PRESENT, "a runtime has no API layers"));
        }
        // SAFETY: the program passes pointers as the specification says.
        unsafe {
            enumerate_structures(
                Extension::ALL,
                (capacity, count, properties),
                "xrEnumerateInstanceExtensionProperties",
                |extension, properties: &mut XrExtensionProperties| {
                    write_text(&mut properties.extension_name, extension.name());
                    properties.extension_version = extension.version();
                },
            )
        }
    })
}

/// The extensions a program wants, or why it can't have them.
pub fn enabled_extensions(names: &[&str]) -> Outcome<crate::extensions::Enabled> {
    names
        .iter()
        .map(|name| {
            Extension::find(name)
                .ok_or_else(|| Failure::new(XrResult::ERROR_EXTENSION_NOT_PRESENT, format!("this runtime doesn't have the extension {name}")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::border::fixed_text;

    fn question() -> (XrNegotiateLoaderInfo, XrNegotiateRuntimeRequest) {
        (
            // What loader 1.1.54 sends.
            XrNegotiateLoaderInfo {
                struct_type: 1,
                struct_version: 1,
                struct_size: 40,
                min_interface_version: 1,
                max_interface_version: 1,
                min_api_version: make_version(1, 0, 0),
                max_api_version: make_version(1, 0x3ff, 0xfff),
            },
            XrNegotiateRuntimeRequest {
                struct_type: 3,
                struct_version: 1,
                struct_size: 40,
                runtime_interface_version: 0,
                runtime_api_version: 0,
                get_instance_proc_addr: None,
            },
        )
    }

    #[test]
    fn the_loader_learns_where_the_functions_are() {
        let (loader, mut request) = question();
        // SAFETY: both structures are valid.
        unsafe {
            assert_eq!(xrNegotiateLoaderRuntimeInterface(&loader, &mut request), XrResult::SUCCESS);
            assert_eq!((request.runtime_interface_version, request.runtime_api_version), (1, API_VERSION));
            let get = request.get_instance_proc_addr.unwrap();
            let mut function = None;
            assert_eq!(get(XrInstance::NULL, c"xrCreateInstance".as_ptr(), &mut function), XrResult::SUCCESS);
            assert!(function.is_some());
            assert_eq!(get(XrInstance::NULL, c"xrWaitFrame".as_ptr(), &mut function), XrResult::ERROR_HANDLE_INVALID);
            assert!(function.is_none());
            assert_eq!(get(XrInstance(77), c"xrWaitFrame".as_ptr(), &mut function), XrResult::ERROR_HANDLE_INVALID);
            assert_eq!(get(XrInstance::NULL, std::ptr::null(), &mut function), XrResult::ERROR_VALIDATION_FAILURE);
        }
    }

    #[test]
    fn a_loader_from_another_world_is_turned_away() {
        let changes: [fn(&mut XrNegotiateLoaderInfo, &mut XrNegotiateRuntimeRequest); 6] = [
            |loader, _| loader.struct_type = 2,
            |loader, _| loader.struct_size = 48,
            |loader, _| loader.min_interface_version = 2,
            |loader, _| (loader.min_api_version, loader.max_api_version) = (make_version(2, 0, 0), make_version(2, 1, 0)),
            |_, request| request.struct_type = 1,
            |_, request| request.struct_version = 2,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let (mut loader, mut request) = question();
            change(&mut loader, &mut request);
            // SAFETY: both structures are valid.
            let result = unsafe { xrNegotiateLoaderRuntimeInterface(&loader, &mut request) };
            assert_eq!(result, XrResult::ERROR_INITIALIZATION_FAILED, "change {i}");
            assert!(request.get_instance_proc_addr.is_none());
        }
        // SAFETY: null is allowed to be passed, and refused.
        let nothing = unsafe { xrNegotiateLoaderRuntimeInterface(std::ptr::null(), std::ptr::null_mut()) };
        assert_eq!(nothing, XrResult::ERROR_INITIALIZATION_FAILED);
    }

    #[test]
    fn old_loaders_hear_a_version_they_know() {
        let v = make_version;
        assert_eq!(version_for(v(1, 0, 0), v(1, 0, 4095)), Some(v(1, 0, 4095)));
        assert_eq!(version_for(v(1, 0, 0), v(1, 1, 0)), Some(v(1, 1, 0)));
        assert_eq!(version_for(v(1, 2, 0), v(1, 3, 0)), None);
        assert_eq!(version_for(v(0, 0, 0), v(0, 9, 0)), None);
    }

    #[test]
    fn every_extension_in_the_list_can_be_enabled() {
        let mut count = 0;
        // SAFETY: the list has room for `count` elements.
        unsafe {
            assert_eq!(enumerate_extensions(std::ptr::null(), 0, &mut count, std::ptr::null_mut()), XrResult::SUCCESS);
            let mut properties = vec![XrExtensionProperties::default(); count as usize];
            assert_eq!(enumerate_extensions(std::ptr::null(), count, &mut count, properties.as_mut_ptr()), XrResult::SUCCESS);
            let names: Vec<_> = properties.iter().map(|p| fixed_text(&p.extension_name, "name").unwrap()).collect();
            assert!(names.contains(&"XR_KHR_vulkan_enable") && names.contains(&"XR_MND_headless"));
            assert!(names.iter().all(|name| enabled_extensions(&[name]).is_ok()));
            let layer = c"XR_APILAYER_test".as_ptr();
            assert_eq!(enumerate_extensions(layer, 0, &mut count, std::ptr::null_mut()), XrResult::ERROR_API_LAYER_NOT_PRESENT);
        }
        assert_eq!(enabled_extensions(&["XR_KHR_vulkan_enable", "XR_made_up"]).unwrap_err().code, XrResult::ERROR_EXTENSION_NOT_PRESENT);
    }
}
