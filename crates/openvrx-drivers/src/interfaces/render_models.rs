//! `IVRRenderModels`: the 3D models of devices, as drivers see them.
//!
//! The interface is meant for programs, but SteamVR hands it to drivers too,
//! and the `lighthouse` driver uses it without asking whether it got it: when
//! a Vive wand connects, it asks where its model's file is, and without the
//! interface it reads through a null pointer and takes OpenVRX down.
//!
//! What a driver can learn here is where models are and what they are
//! called: the same answers programs get.  Models themselves aren't handed to
//! drivers; those functions say so with `VRRenderModelError_NotSupported` and
//! complain in the log, so that a driver that needs them is noticed.

use std::ffi::{c_char, c_void, CStr};
use std::path::Path;
use std::ptr::null_mut;

use openvrx_assets::SteamVrInstall;

use super::{give, give_text, serve, text, Call};
use crate::openvr::host_side::{RenderModelsVtable, This};

pub(super) static TABLE: RenderModelsVtable = RenderModelsVtable {
    load_render_model_async,
    free_render_model,
    load_texture_async,
    free_texture,
    load_texture_d3d11_async,
    load_into_texture_d3d11_async,
    free_texture_d3d11,
    get_render_model_name,
    get_render_model_count,
    get_component_count,
    get_component_name,
    get_component_button_mask,
    get_component_render_model_name,
    get_component_state_for_device_path,
    get_component_state,
    render_model_has_component,
    get_render_model_thumbnail_url,
    get_render_model_original_path,
    get_render_model_error_name_from_enum,
};

/// `EVRRenderModelError`.
mod error {
    pub const NONE: i32 = 0;
    pub const NOT_SUPPORTED: i32 = 200;
    pub const INVALID_ARG: i32 = 300;
    pub const INVALID_MODEL: i32 = 301;
}

/// Where SteamVR's and the drivers' models are: SteamVR's folder and that of
/// every driver OpenVRX knows.  Drivers ask rarely (once for a device), so
/// it is looked at again each time and is never out of date.
fn install(call: &Call) -> SteamVrInstall {
    let roots: Vec<_> = call.shared.drivers.iter().map(|driver| driver.installed.root.clone()).collect();
    SteamVrInstall::from_locations(call.shared.places.steamvr.clone(), &roots)
}

/// The names of all models, as programs see them: SteamVR's bare, the
/// drivers' with their driver in braces.
fn names(call: &Call) -> Vec<String> {
    let found = install(call).render_models();
    found.into_iter().map(|(source, name)| if source == "steamvr" { name } else { format!("{{{source}}}{name}") }).collect()
}

/// The address of a file, as a browser wants it.
fn file_url(path: &Path) -> String {
    let mut url = String::from("file:///");
    let path = path.to_string_lossy();
    // On Linux the path brings its first slash itself, and a backslash is a
    // letter like any other.
    let path = if cfg!(windows) { path.replace('\\', "/") } else { path.trim_start_matches('/').to_owned() };
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' | b'~' => url.push(char::from(byte)),
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

/// Where the model `name` is: its `.obj` file.
fn original_path(install: &SteamVrInstall, name: &str) -> Option<String> {
    let (folder, bare) = install.find_render_model(name)?;
    Some(folder.join(format!("{bare}.obj")).to_string_lossy().into_owned())
}

// SAFETY, for all functions below: drivers pass texts or null, and places or
// null for what they want to know, with as much room as they say.

unsafe extern "system" fn load_render_model_async(this: This, name: *const c_char, model: *mut *mut c_void) -> i32 {
    give(model, null_mut());
    serve(this, "IVRRenderModels::LoadRenderModel_Async", error::INVALID_ARG, |call| {
        let name = unsafe { text(name) }.unwrap_or_default();
        call.complain(|| format!("it wants the model `{name}`; OpenVRX doesn't hand models to drivers"));
        error::NOT_SUPPORTED
    })
}

unsafe extern "system" fn free_render_model(_this: This, _model: *mut c_void) {
    // Nothing was ever handed out.
}

unsafe extern "system" fn load_texture_async(this: This, _id: i32, texture: *mut *mut c_void) -> i32 {
    give(texture, null_mut());
    serve(this, "IVRRenderModels::LoadTexture_Async", error::INVALID_ARG, |call| {
        call.complain(|| "it wants a model's texture; OpenVRX doesn't hand them to drivers".into());
        error::NOT_SUPPORTED
    })
}

unsafe extern "system" fn free_texture(_this: This, _texture: *mut c_void) {
    // Nothing was ever handed out.
}

unsafe extern "system" fn load_texture_d3d11_async(this: This, _id: i32, _device: *mut c_void, texture: *mut *mut c_void) -> i32 {
    give(texture, null_mut());
    serve(this, "IVRRenderModels::LoadTextureD3D11_Async", error::INVALID_ARG, |call| {
        call.complain(|| "it wants a model's texture; OpenVRX doesn't hand them to drivers".into());
        error::NOT_SUPPORTED
    })
}

unsafe extern "system" fn load_into_texture_d3d11_async(this: This, _id: i32, _texture: *mut c_void) -> i32 {
    serve(this, "IVRRenderModels::LoadIntoTextureD3D11_Async", error::INVALID_ARG, |call| {
        call.complain(|| "it wants a model's texture; OpenVRX doesn't hand them to drivers".into());
        error::NOT_SUPPORTED
    })
}

unsafe extern "system" fn free_texture_d3d11(_this: This, _texture: *mut c_void) {
    // Nothing was ever handed out.
}

unsafe extern "system" fn get_render_model_name(this: This, index: u32, buffer: *mut c_char, size: u32) -> u32 {
    serve(this, "IVRRenderModels::GetRenderModelName", 0, |call| match names(call).get(index as usize) {
        Some(name) => unsafe { give_text(name, buffer, size) },
        None => {
            unsafe { give_text("", buffer, size) };
            0
        }
    })
}

unsafe extern "system" fn get_render_model_count(this: This) -> u32 {
    serve(this, "IVRRenderModels::GetRenderModelCount", 0, |call| u32::try_from(names(call).len()).unwrap_or(u32::MAX))
}

/// A model's parts are only known from the model, which drivers don't get:
/// the answer is "none", and the log says that a driver asked.
fn parts_unknown(call: &Call, model: *const c_char) {
    let model = unsafe { text(model) }.unwrap_or_default();
    call.complain(|| format!("it asks about the parts of the model `{model}`; OpenVRX doesn't tell drivers"));
}

unsafe extern "system" fn get_component_count(this: This, model: *const c_char) -> u32 {
    serve(this, "IVRRenderModels::GetComponentCount", 0, |call| {
        parts_unknown(call, model);
        0
    })
}

unsafe extern "system" fn get_component_name(this: This, model: *const c_char, _index: u32, buffer: *mut c_char, size: u32) -> u32 {
    unsafe { give_text("", buffer, size) };
    serve(this, "IVRRenderModels::GetComponentName", 0, |call| {
        parts_unknown(call, model);
        0
    })
}

unsafe extern "system" fn get_component_button_mask(this: This, model: *const c_char, _component: *const c_char) -> u64 {
    serve(this, "IVRRenderModels::GetComponentButtonMask", 0, |call| {
        parts_unknown(call, model);
        0
    })
}

unsafe extern "system" fn get_component_render_model_name(
    this: This,
    model: *const c_char,
    _component: *const c_char,
    buffer: *mut c_char,
    size: u32,
) -> u32 {
    unsafe { give_text("", buffer, size) };
    serve(this, "IVRRenderModels::GetComponentRenderModelName", 0, |call| {
        parts_unknown(call, model);
        0
    })
}

unsafe extern "system" fn get_component_state_for_device_path(
    this: This,
    model: *const c_char,
    _component: *const c_char,
    _device: u64,
    _mode: *const c_void,
    _state: *mut c_void,
) -> bool {
    serve(this, "IVRRenderModels::GetComponentStateForDevicePath", false, |call| {
        parts_unknown(call, model);
        false
    })
}

unsafe extern "system" fn get_component_state(
    this: This,
    model: *const c_char,
    _component: *const c_char,
    _controller: *const c_void,
    _mode: *const c_void,
    _state: *mut c_void,
) -> bool {
    serve(this, "IVRRenderModels::GetComponentState", false, |call| {
        parts_unknown(call, model);
        false
    })
}

unsafe extern "system" fn render_model_has_component(this: This, model: *const c_char, _component: *const c_char) -> bool {
    serve(this, "IVRRenderModels::RenderModelHasComponent", false, |call| {
        parts_unknown(call, model);
        false
    })
}

unsafe extern "system" fn get_render_model_thumbnail_url(this: This, name: *const c_char, buffer: *mut c_char, size: u32, failure: *mut i32) -> u32 {
    give(failure, error::INVALID_ARG);
    serve(this, "IVRRenderModels::GetRenderModelThumbnailURL", 0, |call| {
        let name = unsafe { text(name) }.unwrap_or_default();
        let url = install(call).thumbnail(&name).map(|path| file_url(&path));
        give(failure, if url.is_some() { error::NONE } else { error::INVALID_MODEL });
        unsafe { give_text(&url.unwrap_or_default(), buffer, size) }
    })
}

unsafe extern "system" fn get_render_model_original_path(this: This, name: *const c_char, buffer: *mut c_char, size: u32, failure: *mut i32) -> u32 {
    give(failure, error::INVALID_ARG);
    serve(this, "IVRRenderModels::GetRenderModelOriginalPath", 0, |call| {
        let name = unsafe { text(name) }.unwrap_or_default();
        let path = original_path(&install(call), &name);
        if path.is_none() {
            tracing::info!(driver = call.driver.name(), model = %name, "a driver asks for a model that isn't there");
        }
        give(failure, if path.is_some() { error::NONE } else { error::INVALID_MODEL });
        unsafe { give_text(&path.unwrap_or_default(), buffer, size) }
    })
}

unsafe extern "system" fn get_render_model_error_name_from_enum(_this: This, failure: i32) -> *const c_char {
    let name: &'static CStr = match failure {
        error::NONE => c"VRRenderModelError_None",
        100 => c"VRRenderModelError_Loading",
        error::NOT_SUPPORTED => c"VRRenderModelError_NotSupported",
        error::INVALID_ARG => c"VRRenderModelError_InvalidArg",
        error::INVALID_MODEL => c"VRRenderModelError_InvalidModel",
        302 => c"VRRenderModelError_NoShapes",
        303 => c"VRRenderModelError_MultipleShapes",
        304 => c"VRRenderModelError_TooManyVertices",
        305 => c"VRRenderModelError_MultipleTextures",
        306 => c"VRRenderModelError_BufferTooSmall",
        307 => c"VRRenderModelError_NotEnoughNormals",
        308 => c"VRRenderModelError_NotEnoughTexCoords",
        400 => c"VRRenderModelError_InvalidTexture",
        _ => c"VRRenderModelError_Unknown",
    };
    name.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_file_is_found_by_its_name_and_by_its_drivers() {
        let dir = std::env::temp_dir().join(format!("openvrx-driver-models-{}", std::process::id()));
        let wand = dir.join("SteamVR/resources/rendermodels/vr_controller_vive_1_5");
        std::fs::create_dir_all(&wand).unwrap();
        std::fs::write(wand.join("vr_controller_vive_1_5.obj"), "v 0 0 0\n").unwrap();
        std::fs::write(dir.join("SteamVR/resources/placeholder"), "").unwrap();
        let install = SteamVrInstall::from_locations(Some(dir.join("SteamVR")), &[]);
        let found = original_path(&install, "vr_controller_vive_1_5").expect("found");
        assert!(found.ends_with("vr_controller_vive_1_5.obj"), "{found}");
        assert_eq!(original_path(&install, "nothing_here"), None);
        #[cfg(windows)]
        assert!(file_url(Path::new(r"C:\a b\c.png")).starts_with("file:///C:/a%20b/c.png"));
        #[cfg(not(windows))]
        assert_eq!(file_url(Path::new("/a b/c.png")), "file:///a%20b/c.png");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
