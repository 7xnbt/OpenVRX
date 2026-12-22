//! `IVRRenderModels`: how controllers and other devices look.
//!
//! The models are those of SteamVR and its drivers, read from where they are
//! installed, or whole ones from OpenVRX's pack of device art.  What has been
//! loaded stays until the program says goodbye: programs ask for a model part
//! by part, and give each part back before they ask for the next.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;

use openvrx_assets::parts::{Controls, Part, Place, NOWHERE_ELSE};
use openvrx_assets::{RenderModel, Rgba, SteamVrInstall};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use crate::abi::{error_codes, method, In, Method, Name, Out, Text};
use crate::interfaces::input;
use crate::program::Program;
use crate::types::{layouts, ControllerState, Matrix34};

/// The methods.
pub const METHODS: &[Method] = &[
    method("LoadRenderModel_Async", load_render_model),
    method("FreeRenderModel", free),
    method("LoadTexture_Async", load_texture),
    method("FreeTexture", free),
    method("LoadTextureD3D11_Async", load_texture_d3d11),
    method("LoadIntoTextureD3D11_Async", load_into_texture_d3d11),
    method("FreeTextureD3D11", free_texture_d3d11),
    method("GetRenderModelName", get_render_model_name),
    method("GetRenderModelCount", get_render_model_count),
    method("GetComponentCount", get_component_count),
    method("GetComponentName", get_component_name),
    method("GetComponentButtonMask", get_component_button_mask),
    method("GetComponentRenderModelName", get_component_render_model_name),
    method("GetComponentStateForDevicePath", get_component_state_for_device_path),
    method("GetComponentState", get_component_state),
    method("RenderModelHasComponent", render_model_has_component),
    method("GetRenderModelThumbnailURL", get_render_model_thumbnail_url),
    method("GetRenderModelOriginalPath", get_render_model_original_path),
    method("GetRenderModelErrorNameFromEnum", get_render_model_error_name_from_enum),
];

error_codes! {
    /// `EVRRenderModelError`.
    pub struct ModelError, failed = INVALID_ARG {
        /// All is well.
        NONE = 0,
        /// Ask again later.
        LOADING = 100,
        /// The request makes no sense.
        INVALID_ARG = 300,
        /// There is no such model, or it can't be read.
        INVALID_MODEL = 301,
        /// It has nothing to draw.
        NO_SHAPES = 302,
        /// OpenVR counts them with 16 bits.
        TOO_MANY_VERTICES = 304,
        /// The texture can't be made or filled.
        INVALID_TEXTURE = 400,
    }
}

/// A point of a model (`RenderModel_Vertex_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
}

/// A model (`RenderModel_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ModelView {
    vertices: *const Vertex,
    vertex_count: u32,
    indices: *const u16,
    triangle_count: u32,
    texture: i32,
}

/// A picture (`RenderModel_TextureMap_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TextureView {
    width: u16,
    height: u16,
    pixels: *const u8,
    format: i32,
    mip_levels: u32,
}

/// `RenderModel_ComponentState_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComponentState {
    model: Matrix34,
    local: Matrix34,
    properties: u32,
}

/// `RenderModel_ControllerMode_State_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ControllerMode {
    scroll_wheel: u8,
}

layouts! { Vertex = 32, ModelView = 32, TextureView = 24, ComponentState = 100, ControllerMode = 1 }

/// Bits of [`ComponentState::properties`].
mod property {
    pub const STATIC: u32 = 1;
    pub const VISIBLE: u32 = 2;
    pub const TOUCHED: u32 = 4;
    pub const PRESSED: u32 = 8;
    pub const SCROLLED: u32 = 16;
}

/// What has to be remembered.
#[derive(Default)]
pub struct State {
    art: Arc<OnceLock<Art>>,
    parts: Mutex<HashMap<String, Arc<Vec<Part>>>>,
    models: Arc<Mutex<Models>>,
    /// Threads that still run the code of this library, which may be unloaded
    /// as soon as the program has said goodbye.
    loaders: Mutex<Vec<JoinHandle<()>>>,
}

impl Drop for State {
    fn drop(&mut self) {
        for loader in std::mem::take(&mut *lock(&self.loaders)) {
            // One that has panicked has said so already.
            let _ = loader.join();
        }
    }
}

/// Where models come from.
struct Art {
    install: SteamVrInstall,
    /// All their names, as programs see them.
    names: Vec<String>,
}

#[derive(Default)]
struct Models {
    loaded: HashMap<String, Loaded>,
    textures: Vec<Arc<Texture>>,
}

enum Loaded {
    NotYet,
    Failed(ModelError),
    Ready(Arc<Mesh>),
}

struct Mesh {
    // `view` points into these two.
    _vertices: Vec<Vertex>,
    _indices: Vec<u16>,
    view: ModelView,
}

// SAFETY: nobody changes what the pointers in `view` point to.
unsafe impl Send for Mesh {}
// SAFETY: as above.
unsafe impl Sync for Mesh {}

struct Texture {
    path: PathBuf,
    /// The picture, then smaller ones down to a single pixel.
    levels: Vec<Rgba>,
    view: TextureView,
}

// SAFETY: nobody changes what the pointer in `view` points to.
unsafe impl Send for Texture {}
// SAFETY: as above.
unsafe impl Sync for Texture {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Find out what is installed.  Takes a moment the first time.
fn find_art() -> Art {
    let mut install = SteamVrInstall::discover(None);
    let mut found = install.render_models();
    if found.is_empty() {
        // This is a game's process; OpenVRX's own file says where it is.
        let program = openvrx_ipc::launch::RuntimeProgram::load().ok().map(|runtime| runtime.program);
        install = openvrx_assets::source::art_of_program(program.as_deref(), &openvrx_core::logging::runtime_dir(), None);
        found = install.render_models();
    }
    let names = found.into_iter().map(|(source, name)| if source == "steamvr" { name } else { format!("{{{source}}}{name}") }).collect();
    Art { install, names }
}

impl State {
    fn art(&self) -> &Art {
        self.art.get_or_init(find_art)
    }

    fn parts(&self, model: &str) -> Arc<Vec<Part>> {
        if let Some(parts) = lock(&self.parts).get(model) {
            return Arc::clone(parts);
        }
        let parts = Arc::new(self.art().install.parts(model));
        lock(&self.parts).insert(model.to_owned(), Arc::clone(&parts));
        parts
    }

    fn texture(&self, id: i32) -> Option<Arc<Texture>> {
        lock(&self.models).textures.get(usize::try_from(id).ok()?).cloned()
    }

    /// Have a thread load a model.
    fn load(&self, name: &str) {
        let (art, models, wanted) = (Arc::clone(&self.art), Arc::clone(&self.models), name.to_owned());
        let work = move || {
            let result = read(&art.get_or_init(find_art).install, &wanted).and_then(|model| prepare(&model, &models));
            let loaded = result.map_or_else(Loaded::Failed, |mesh| Loaded::Ready(Arc::new(mesh)));
            lock(&models).loaded.insert(wanted, loaded);
        };
        let mut loaders = lock(&self.loaders);
        loaders.retain(|loader| !loader.is_finished());
        match std::thread::Builder::new().name("openvrx-model".into()).spawn(work) {
            Ok(loader) => loaders.push(loader),
            Err(error) => {
                tracing::error!("the model {name} can't be loaded: {error}");
                lock(&self.models).loaded.insert(name.to_owned(), Loaded::Failed(ModelError::INVALID_MODEL));
            }
        }
    }
}

/// Read a model by its name, or by the path of its file.
fn read(install: &SteamVrInstall, name: &str) -> Result<RenderModel, ModelError> {
    let path = Path::new(name);
    let result = if install.files.is_packed(path) {
        install.files.part(path)
    } else if path.is_absolute() {
        openvrx_assets::pack::Files::Disk.part(path)
    } else {
        let (folder, bare) = install.find_render_model(name).ok_or(ModelError::INVALID_MODEL)?;
        install.files.model(&folder, &bare)
    };
    result.map_err(|error| {
        tracing::warn!("the model {name} can't be read: {error}");
        ModelError::INVALID_MODEL
    })
}

/// Make one mesh of a model, and keep its picture.  OpenVR knows only one
/// picture per model, so the first counts.
fn prepare(model: &RenderModel, models: &Mutex<Models>) -> Result<Mesh, ModelError> {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for mesh in &model.meshes {
        let first = vertices.len();
        vertices.extend(mesh.positions.iter().enumerate().map(|(i, position)| Vertex {
            position: *position,
            normal: mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
            uv: mesh.uvs.get(i).copied().unwrap_or_default(),
        }));
        for index in &mesh.indices {
            indices.push(u16::try_from(first + *index as usize).map_err(|_| ModelError::TOO_MANY_VERTICES)?);
        }
    }
    if indices.is_empty() {
        return Err(ModelError::NO_SHAPES);
    }
    let picture = model
        .meshes
        .iter()
        .filter_map(|mesh| model.materials.get(mesh.material)?.texture)
        .find_map(|texture| model.textures.get(texture))
        .filter(|picture| picture.image.width > 0 && picture.image.height > 0);
    let texture = picture.map_or(-1, |picture| keep_texture(&picture.path, &picture.image, models));
    let view = ModelView {
        vertices: vertices.as_ptr(),
        vertex_count: vertices.len() as u32,
        indices: indices.as_ptr(),
        triangle_count: (indices.len() / 3) as u32,
        texture,
    };
    Ok(Mesh { _vertices: vertices, _indices: indices, view })
}

/// The number of a picture.  Parts of a model share theirs.
fn keep_texture(path: &Path, image: &Rgba, models: &Mutex<Models>) -> i32 {
    let find = |models: &Models| models.textures.iter().position(|texture| texture.path == path);
    if let Some(known) = find(&lock(models)) {
        return known as i32;
    }
    // The library of models makes large pictures smaller, which is right for
    // a window but not for a game.
    let picture = Rgba::load(path).unwrap_or_else(|_| image.clone());
    let mut levels = vec![picture.limited(u32::from(u16::MAX))];
    while let Some(last) = levels.last().filter(|last| last.width > 1 || last.height > 1) {
        levels.push(last.resized((last.width / 2).max(1), (last.height / 2).max(1)));
    }
    let view = TextureView {
        width: levels[0].width as u16,
        height: levels[0].height as u16,
        pixels: levels[0].pixels.as_ptr(),
        format: 0,
        // Only the first is behind the pointer.
        mip_levels: 1,
    };
    let mut models = lock(models);
    // Another part may have been quicker.
    find(&models).unwrap_or_else(|| {
        models.textures.push(Arc::new(Texture { path: path.to_owned(), levels, view }));
        models.textures.len() - 1
    }) as i32
}

// ------------------------------------------------------------------------ Models

fn load_render_model(program: &Program, name: Text, model: Out<*const ModelView>) -> ModelError {
    let Some(name) = name.get().filter(|name| !name.is_empty() && model.is_wanted()) else {
        return ModelError::INVALID_ARG;
    };
    let state = &program.states.render_models;
    match lock(&state.models).loaded.get(name) {
        Some(Loaded::NotYet) => return ModelError::LOADING,
        Some(Loaded::Failed(error)) => return *error,
        Some(Loaded::Ready(mesh)) => {
            // It stays where it is, in the state, until the program ends.
            model.write(&mesh.view);
            return ModelError::NONE;
        }
        None => {}
    }
    lock(&state.models).loaded.insert(name.to_owned(), Loaded::NotYet);
    state.load(name);
    ModelError::LOADING
}

/// Nothing to do: see above.
fn free(_: &Program, _: *mut c_void) {}

fn get_render_model_name(program: &Program, index: u32, name: Out<c_char>, room: u32) -> u32 {
    program.states.render_models.art().names.get(index as usize).map_or(0, |known| name.write_text(known, room))
}

fn get_render_model_count(program: &Program) -> u32 {
    program.states.render_models.art().names.len() as u32
}

fn get_render_model_thumbnail_url(program: &Program, name: Text, url: Out<c_char>, room: u32, error: Out<ModelError>) -> u32 {
    error.write(ModelError::NONE);
    let picture = program.states.render_models.art().install.thumbnail(name.or_empty());
    url.write_text(&picture.map(|path| file_url(&path)).unwrap_or_default(), room)
}

/// The address of a file, as a browser wants it.
fn file_url(path: &Path) -> String {
    let mut url = String::from("file:///");
    for byte in path.to_string_lossy().replace('\\', "/").bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' | b'~' => url.push(char::from(byte)),
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

fn get_render_model_original_path(program: &Program, name: Text, path: Out<c_char>, room: u32, error: Out<ModelError>) -> u32 {
    let found = program.states.render_models.art().install.find_render_model(name.or_empty());
    error.write(if found.is_some() { ModelError::NONE } else { ModelError::INVALID_MODEL });
    let file = found.map(|(folder, bare)| folder.join(format!("{bare}.obj")).to_string_lossy().into_owned());
    path.write_text(&file.unwrap_or_default(), room)
}

fn get_render_model_error_name_from_enum(_: &Program, error: i32) -> Name {
    static NAMES: Mutex<Option<HashMap<i32, &'static CStr>>> = Mutex::new(None);
    let mut names = lock(&NAMES);
    // Programs keep the addresses, so the names stay for good.
    let name = names.get_or_insert_with(HashMap::new).entry(error).or_insert_with(|| {
        let known = match ModelError(error) {
            ModelError::NONE => "VRRenderModelError_None",
            ModelError::LOADING => "VRRenderModelError_Loading",
            ModelError::INVALID_ARG => "VRRenderModelError_InvalidArg",
            ModelError::INVALID_MODEL => "VRRenderModelError_InvalidModel",
            ModelError::NO_SHAPES => "VRRenderModelError_NoShapes",
            ModelError::TOO_MANY_VERTICES => "VRRenderModelError_TooManyVertices",
            ModelError::INVALID_TEXTURE => "VRRenderModelError_InvalidTexture",
            _ => "Unknown render model error",
        };
        Box::leak(CString::new(format!("{known} ({error})")).unwrap_or_default().into_boxed_c_str())
    });
    Name(name)
}

// ---------------------------------------------------------------------- Pictures

fn load_texture(program: &Program, id: i32, texture: Out<*const TextureView>) -> ModelError {
    match program.states.render_models.texture(id) {
        Some(known) if texture.is_wanted() => {
            texture.write(&known.view);
            ModelError::NONE
        }
        _ => ModelError::INVALID_ARG,
    }
}

fn load_texture_d3d11(program: &Program, id: i32, device: *mut c_void, texture: Out<*mut c_void>) -> ModelError {
    // SAFETY: the program says that it's a Direct3D 11 device, and keeps it
    // during the call.
    let device = unsafe { ID3D11Device::from_raw_borrowed(&device) };
    let (Some(known), Some(device), true) = (program.states.render_models.texture(id), device, texture.is_wanted()) else {
        return ModelError::INVALID_ARG;
    };
    let description = D3D11_TEXTURE2D_DESC {
        Width: known.levels[0].width,
        Height: known.levels[0].height,
        MipLevels: known.levels.len() as u32,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let levels: Vec<D3D11_SUBRESOURCE_DATA> = known
        .levels
        .iter()
        .map(|level| D3D11_SUBRESOURCE_DATA { pSysMem: level.pixels.as_ptr().cast(), SysMemPitch: level.width * 4, SysMemSlicePitch: 0 })
        .collect();
    let mut made: Option<ID3D11Texture2D> = None;
    // SAFETY: there is a picture of the right size for every level.
    let result = unsafe { device.CreateTexture2D(&description, Some(levels.as_ptr()), Some(&mut made)) };
    match (result, made) {
        (Ok(()), Some(made)) => {
            // The program gives it back with `FreeTextureD3D11`.
            texture.write(made.into_raw());
            ModelError::NONE
        }
        (result, _) => {
            tracing::warn!("the texture of a model can't be made: {result:?}");
            ModelError::INVALID_TEXTURE
        }
    }
}

/// Fill a texture that the program has made.
fn load_into_texture_d3d11(program: &Program, id: i32, texture: *mut c_void) -> ModelError {
    // SAFETY: the program says that it's a Direct3D 11 texture, and keeps it
    // during the call.
    let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&texture) };
    let (Some(known), Some(texture)) = (program.states.render_models.texture(id), texture) else {
        return ModelError::INVALID_ARG;
    };
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain calls; the description is ours.
    unsafe { texture.GetDesc(&mut description) };
    // The formats from R8G8B8A8_TYPELESS to R8G8B8A8_SINT.
    if [description.Width, description.Height] != [known.levels[0].width, known.levels[0].height] || !(27..=32).contains(&description.Format.0) {
        return ModelError::INVALID_TEXTURE;
    }
    // SAFETY: as above.
    let Ok(context) = (unsafe { texture.GetDevice().and_then(|device| device.GetImmediateContext()) }) else {
        return ModelError::INVALID_TEXTURE;
    };
    for (number, level) in known.levels.iter().enumerate().take(description.MipLevels as usize) {
        // SAFETY: the level exists, and the picture has its size.
        unsafe { context.UpdateSubresource(texture, number as u32, None, level.pixels.as_ptr().cast(), level.width * 4, 0) };
    }
    ModelError::NONE
}

fn free_texture_d3d11(_: &Program, texture: *mut c_void) {
    if !texture.is_null() {
        // SAFETY: the program gives back what `load_texture_d3d11` gave it.
        drop(unsafe { ID3D11Texture2D::from_raw(texture) });
    }
}

// ------------------------------------------------------------------------- Parts

fn get_component_count(program: &Program, model: Text) -> u32 {
    program.states.render_models.parts(model.or_empty()).len() as u32
}

fn get_component_name(program: &Program, model: Text, index: u32, name: Out<c_char>, room: u32) -> u32 {
    program.states.render_models.parts(model.or_empty()).get(index as usize).map_or(0, |part| name.write_text(&part.name, room))
}

/// Do something with a part, if there is one of this name.
fn with_part<T>(program: &Program, model: &Text, name: &Text, work: impl FnOnce(&Part) -> T) -> Option<T> {
    let name = name.get()?;
    program.states.render_models.parts(model.or_empty()).iter().find(|part| part.name == name).map(work)
}

fn get_component_button_mask(program: &Program, model: Text, name: Text) -> u64 {
    with_part(program, &model, &name, Part::buttons).unwrap_or(0)
}

fn get_component_render_model_name(program: &Program, model: Text, name: Text, file: Out<c_char>, room: u32) -> u32 {
    let path = with_part(program, &model, &name, |part| part.file.as_ref().map(|file| file.to_string_lossy().into_owned()));
    path.flatten().map_or(0, |path| file.write_text(&path, room))
}

fn render_model_has_component(program: &Program, model: Text, name: Text) -> bool {
    with_part(program, &model, &name, |_| ()).is_some()
}

fn write_state(program: &Program, model: &Text, name: &Text, controls: &Controls, mode: &In<ControllerMode>, state: &Out<ComponentState>) -> bool {
    let scrolling = mode.read().is_some_and(|mode| mode.scroll_wheel != 0);
    let found = with_part(program, model, name, |part| part.state(controls, scrolling));
    let matrix = |place: &Place| Matrix34(*place);
    state.write(found.map_or(ComponentState { model: matrix(&NOWHERE_ELSE), local: matrix(&NOWHERE_ELSE), properties: 0 }, |part| {
        let bits = [
            (part.fixed, property::STATIC),
            (part.visible, property::VISIBLE),
            (part.touched, property::TOUCHED),
            (part.pressed, property::PRESSED),
            (scrolling, property::SCROLLED),
        ];
        let properties = bits.into_iter().filter(|(yes, _)| *yes).fold(0, |all, (_, bit)| all | bit);
        ComponentState { model: matrix(&part.model), local: matrix(&part.local), properties }
    }));
    found.is_some()
}

fn get_component_state(
    program: &Program,
    model: Text,
    name: Text,
    controller: In<ControllerState>,
    mode: In<ControllerMode>,
    state: Out<ComponentState>,
) -> bool {
    let controls = controller.read().map_or_else(Controls::default, |state| Controls {
        pressed: state.pressed,
        touched: state.touched,
        axes: state.axes.map(|axis| [axis.x, axis.y]),
    });
    write_state(program, &model, &name, &controls, &mode, &state)
}

/// The device's path comes from `IVRInput`.
fn get_component_state_for_device_path(
    program: &Program,
    model: Text,
    name: Text,
    device: u64,
    mode: In<ControllerMode>,
    state: Out<ComponentState>,
) -> bool {
    write_state(program, &model, &name, &input::controls_at(program, device), &mode, &state)
}

/// Write how a part is while the user holds the controller at `place`.
pub(super) fn write_state_at(program: &Program, model: &Text, name: &Text, place: u64, state: &Out<ComponentState>) -> bool {
    // SAFETY: there is no mode, and null stands for that.
    let mode = unsafe { In::new(std::ptr::null()) };
    write_state(program, model, name, &input::controls_at(program, place), &mode, state)
}

/// Whether a model has a part of this name.
pub(super) fn has_part(program: &Program, model: &str, name: &str) -> bool {
    program.states.render_models.parts(model).iter().any(|part| part.name == name)
}

/// Where a part of a model is, seen from the controller.
pub(super) fn place_of_part(program: &Program, model: &str, name: &str) -> Option<Matrix34> {
    let parts = program.states.render_models.parts(model);
    parts.iter().find(|part| part.name == name).map(|part| Matrix34(part.state(&Controls::default(), false).local))
}
