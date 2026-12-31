//! OpenGL renderer for the VR View: OpenVRX's default environment and the
//! render models of every device (SteamVR's and third-party drivers' models,
//! loaded at run time from the user's install; SteamVR's generic ones when
//! missing).
//!
//! Drawing happens inside egui through a paint callback, so the 3D view is
//! an ordinary widget.  All GL objects live in the one GL context eframe
//! shares between its windows.

mod colors;
mod env;
mod gpu;
mod panorama;
#[cfg(all(test, windows))]
mod pictures;
mod shaders;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec2, Vec3};
use openvrx_assets::{AssetLibrary, Slot};
use openvrx_room_setup::RoomSetup;

pub use self::colors::SceneColors;
use self::gpu::{as_bytes, GpuModel, Program, ATTR_COLOR, ATTR_NORMAL, ATTR_POS, ATTR_UV};
use self::panorama::Panorama;
use crate::prefs::EnvironmentPrefs;

/// Something to draw with a render model.
#[derive(Debug, Clone)]
pub struct SceneObject {
    /// Render model name, from the device's driver.
    pub model: String,
    /// SteamVR's generic model, drawn while `model` loads or when it is
    /// missing.  Empty if there is none for the device.
    pub fallback: &'static str,
    /// Model-to-world transform.
    pub transform: Mat4,
    /// Rim highlight 0..1 (hover/selection).
    pub highlight: f32,
}

/// Everything one 3D view draws.
#[derive(Debug, Clone)]
pub struct Scene {
    pub view: Mat4,
    pub proj: Mat4,
    pub eye: Vec3,
    pub time: f32,
    pub env: EnvironmentPrefs,
    pub colors: SceneColors,
    /// Play area outline on the floor (world XZ), clockwise or not.  Only the
    /// first [`MOST_CORNERS`] are drawn.
    pub area: Vec<[f32; 2]>,
    /// Where the surroundings stand and what they face, on the floor: the
    /// middle of the play area and its front, as in the headset.
    pub origin: Mat4,
    pub objects: Vec<SceneObject>,
    /// How strongly the devices reflect the light that falls on them, as in
    /// the headset.
    pub reflections: f32,
}

/// Timing of the 3D views, for the performance graph.
#[derive(Debug, Default, Clone)]
pub struct RenderStats {
    /// CPU time spent issuing each view's GL commands (ms).
    pub cpu_ms: VecDeque<f32>,
    /// GPU time of each view (ms), when timer queries are available.
    pub gpu_ms: VecDeque<f32>,
    /// Triangles in the last view.
    pub triangles: usize,
    /// Draw calls in the last view.
    pub draw_calls: usize,
    /// GL renderer and version.
    pub gl_info: String,
    /// True when GPU timing works.
    pub gpu_timing: bool,
    /// Why the renderer is unavailable, if it is.
    pub failure: Option<String>,
    /// Render models that weren't found.
    pub missing_models: MissingModels,
    /// Why the panorama picture can't be shown.
    pub panorama_problem: Option<String>,
}

/// Render models that weren't found, by what their devices look like now.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MissingModels {
    /// SteamVR's generic model is drawn instead.
    pub replaced: Vec<String>,
    /// There is no generic model either, so nothing is drawn.
    pub not_drawn: Vec<String>,
}

impl MissingModels {
    fn add(&mut self, model: &str, replaced: bool) {
        let list = if replaced { &mut self.replaced } else { &mut self.not_drawn };
        if !list.iter().any(|known| known == model) {
            list.push(model.to_owned());
        }
    }

    /// What to tell the user about them, a line for each kind.
    pub fn text(&self) -> Option<String> {
        let line = |what: &str, models: &[String]| (!models.is_empty()).then(|| format!("{what}: {}", models.join(", ")));
        let lines = [
            line("Models not found, shown with SteamVR's generic ones", &self.replaced),
            line("Models not found, not shown", &self.not_drawn),
        ];
        let lines: Vec<String> = lines.into_iter().flatten().collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

const STATS_LEN: usize = 240;
/// As many corners of the play area as the floor's shader takes.
const MOST_CORNERS: usize = 32;

enum ModelEntry {
    Ready(GpuModel),
    Missing,
}

struct Gpu {
    model: Program,
    sky: Program,
    ground: Program,
    sky_vao: glow::VertexArray,
    sky_vbo: glow::Buffer,
    floor_vao: glow::VertexArray,
    floor_vbo: glow::Buffer,
    floor_ebo: glow::Buffer,
    floor_count: i32,
    queries: Vec<(glow::Query, bool)>,
    query_next: usize,
}

/// The renderer.  Share it as `Arc<Mutex<Renderer>>`.
pub struct Renderer {
    library: Arc<AssetLibrary>,
    gpu: Option<Gpu>,
    models: HashMap<String, ModelEntry>,
    panorama: Panorama,
    stats: Arc<Mutex<RenderStats>>,
    generation: u64,
}

impl Renderer {
    pub fn new(library: Arc<AssetLibrary>) -> Self {
        Renderer {
            generation: library.generation(),
            library,
            gpu: None,
            models: HashMap::new(),
            panorama: Panorama::default(),
            stats: Arc::new(Mutex::new(RenderStats::default())),
        }
    }

    /// Shared timing statistics.
    pub fn stats(&self) -> Arc<Mutex<RenderStats>> {
        self.stats.clone()
    }

    /// A paint callback drawing `scene` into `rect`.
    pub fn callback(this: &Arc<Mutex<Renderer>>, rect: egui::Rect, scene: Scene) -> egui::PaintCallback {
        let this = this.clone();
        egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_, painter| {
                let mut renderer = this.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: egui calls this while its context is current.  The
                // windows share that one context, so everything the renderer
                // has made belongs to it.
                unsafe { renderer.paint(painter.gl(), &scene) };
            })),
        }
    }

    /// Create everything that doesn't depend on the scene.
    unsafe fn init(&mut self, gl: &glow::Context) -> Result<(), String> {
        let version = gl.version();
        let info = format!("{} · OpenGL {}.{}", gl.get_parameter_string(glow::RENDERER), version.major, version.minor);
        if version.is_embedded || (version.major, version.minor) < (3, 1) {
            return Err(format!("the 3D view needs OpenGL 3.1 or newer; this system has {info}"));
        }
        let model_attribs = [(ATTR_POS, "a_pos"), (ATTR_NORMAL, "a_normal"), (ATTR_UV, "a_uv"), (ATTR_COLOR, "a_color")];
        let model = Program::new(
            gl,
            shaders::MODEL_VS,
            shaders::MODEL_FS,
            &model_attribs,
            &[
                "u_mvp",
                "u_model",
                "u_tex",
                "u_use_tex",
                "u_use_vcolor",
                "u_diffuse",
                "u_spec",
                "u_shininess",
                "u_alpha",
                "u_sun_dir",
                "u_sun_color",
                "u_sky",
                "u_ground",
                "u_eye",
                "u_fog_color",
                "u_fog_density",
                "u_highlight",
                "u_highlight_color",
                "u_brightness",
            ],
        )?;
        let sky = Program::new(
            gl,
            shaders::SKY_VS,
            shaders::SKY_FS,
            &[(ATTR_POS, "a_pos")],
            &[
                "u_inv_vp",
                "u_zenith",
                "u_horizon",
                "u_ground_haze",
                "u_panorama",
                "u_use_panorama",
                "u_dome",
                "u_dome_eye",
                "u_brightness",
            ],
        )?;
        let ground = Program::new(
            gl,
            shaders::GROUND_VS,
            shaders::GROUND_FS,
            &[(ATTR_POS, "a_pos")],
            &[
                "u_vp",
                "u_sand",
                "u_sand_dark",
                "u_grid_color",
                "u_glow_color",
                "u_sun_dir",
                "u_sun_color",
                "u_sky",
                "u_eye",
                "u_fog_color",
                "u_fog_density",
                "u_time",
                "u_grid",
                "u_grid_spacing",
                "u_area",
                "u_plain",
                "u_picture",
                "u_poly",
                "u_poly_n",
                "u_blobs",
                "u_blob_n",
                "u_brightness",
            ],
        )?;

        // Full-screen triangle.
        let sky_vao = gl.create_vertex_array()?;
        let sky_vbo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(sky_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(sky_vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(&[-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0]), glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(ATTR_POS);
        gl.vertex_attrib_pointer_f32(ATTR_POS, 2, glow::FLOAT, false, 8, 0);

        let (fv, fi) = env::floor(120.0, 96);
        let floor_vao = gl.create_vertex_array()?;
        let floor_vbo = gl.create_buffer()?;
        let floor_ebo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(floor_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(floor_vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(&fv), glow::STATIC_DRAW);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(floor_ebo));
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, as_bytes(&fi), glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(ATTR_POS);
        gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, 12, 0);

        gl.bind_vertex_array(None);

        let timer_ok = (version.major, version.minor) >= (3, 3) || gl.supported_extensions().contains("GL_ARB_timer_query");
        let mut queries = Vec::new();
        if timer_ok {
            for _ in 0..4 {
                if let Ok(q) = gl.create_query() {
                    queries.push((q, false));
                }
            }
        }
        {
            let mut stats = self.stats.lock().unwrap_or_else(|e| e.into_inner());
            stats.gl_info = info;
            stats.gpu_timing = !queries.is_empty();
        }
        self.gpu = Some(Gpu {
            model,
            sky,
            ground,
            sky_vao,
            sky_vbo,
            floor_vao,
            floor_vbo,
            floor_ebo,
            floor_count: fi.len() as i32,
            queries,
            query_next: 0,
        });
        Ok(())
    }

    /// The uploaded model for `name`, uploading it once it has loaded.
    unsafe fn model(&mut self, gl: &glow::Context, name: &str) -> Option<&GpuModel> {
        if !self.models.contains_key(name) {
            match self.library.model(name) {
                Slot::Loading => return None,
                Slot::Missing(why) => {
                    tracing::debug!(model = name, %why, "render model unavailable");
                    self.models.insert(name.to_owned(), ModelEntry::Missing);
                }
                Slot::Ready(model) => {
                    let entry = match GpuModel::new(gl, &model) {
                        Ok(m) => ModelEntry::Ready(m),
                        Err(e) => {
                            tracing::warn!(model = name, error = %e, "could not upload a render model");
                            ModelEntry::Missing
                        }
                    };
                    self.models.insert(name.to_owned(), entry);
                }
            }
        }
        match self.models.get(name)? {
            ModelEntry::Ready(m) => Some(m),
            ModelEntry::Missing => None,
        }
    }

    /// Draw a scene into the part of the window egui set up for it.
    unsafe fn paint(&mut self, gl: &glow::Context, scene: &Scene) {
        if self.library.generation() != self.generation {
            self.generation = self.library.generation();
            self.drop_models(gl);
        }
        if self.gpu.is_none() {
            let failed = self.stats.lock().map(|s| s.failure.is_some()).unwrap_or(true);
            if failed {
                return;
            }
            if let Err(e) = self.init(gl) {
                tracing::error!(error = %e, "3D renderer unavailable");
                if let Ok(mut s) = self.stats.lock() {
                    s.failure = Some(e);
                }
                return;
            }
        }
        let cpu_start = Instant::now();
        let mut draw_calls = 0usize;
        let mut triangles = 0usize;
        let mut missing = MissingModels::default();

        // Timer query: read the oldest finished one, start the next.
        let mut gpu_ms = None;
        let mut timing = false;
        if let Some(gpu) = self.gpu.as_mut() {
            if !gpu.queries.is_empty() {
                let n = gpu.queries.len();
                for k in 0..n {
                    let (q, pending) = gpu.queries[k];
                    if pending && gl.get_query_parameter_u32(q, glow::QUERY_RESULT_AVAILABLE) != 0 {
                        let ns = gl.get_query_parameter_u32(q, glow::QUERY_RESULT);
                        gpu_ms = Some(ns as f32 / 1.0e6);
                        gpu.queries[k].1 = false;
                    }
                }
                let slot = gpu.query_next;
                if !gpu.queries[slot].1 {
                    gl.begin_query(glow::TIME_ELAPSED, gpu.queries[slot].0);
                    gpu.queries[slot].1 = true;
                    timing = true;
                    gpu.query_next = (slot + 1) % n;
                }
            }
        }

        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.depth_mask(true);
        gl.clear_depth_f32(1.0);
        gl.clear(glow::DEPTH_BUFFER_BIT);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::BLEND);

        let vp = scene.proj * scene.view;
        let plain = !scene.env.enabled;
        self.panorama.update(gl, scene.env.picture().as_ref().filter(|_| !plain));
        let panorama = self.panorama.shown();
        let c = &scene.colors;
        {
            let gpu = self.gpu.as_ref().expect("initialized above");
            // Sky, as it is seen in the space of its origin.
            gl.depth_mask(false);
            gl.use_program(Some(gpu.sky.program));
            gl.uniform_matrix_4_f32_slice(gpu.sky.u("u_inv_vp"), false, &(vp * scene.origin).inverse().to_cols_array());
            gl.uniform_3_f32_slice(gpu.sky.u("u_zenith"), &c.zenith);
            gl.uniform_3_f32_slice(gpu.sky.u("u_horizon"), &c.horizon);
            gl.uniform_3_f32_slice(gpu.sky.u("u_ground_haze"), &c.ground_haze);
            gl.uniform_1_f32(gpu.sky.u("u_brightness"), c.brightness);
            gl.uniform_1_i32(gpu.sky.u("u_use_panorama"), panorama.is_some() as i32);
            gl.uniform_1_i32(gpu.sky.u("u_panorama"), 0);
            let dome = scene.env.dome.dome().map_or([0.0; 2], |dome| [dome.radius, dome.camera_height]);
            gl.uniform_2_f32_slice(gpu.sky.u("u_dome"), &dome);
            gl.uniform_3_f32_slice(gpu.sky.u("u_dome_eye"), &scene.origin.inverse().transform_point3(scene.eye).to_array());
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, panorama);
            gl.bind_vertex_array(Some(gpu.sky_vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_texture(glow::TEXTURE_2D, None);
            draw_calls += 1;
            gl.depth_mask(true);

            // Floor.
            gl.use_program(Some(gpu.ground.program));
            let g = &gpu.ground;
            gl.uniform_matrix_4_f32_slice(g.u("u_vp"), false, &vp.to_cols_array());
            gl.uniform_3_f32_slice(g.u("u_sand"), &c.sand);
            gl.uniform_3_f32_slice(g.u("u_sand_dark"), &c.sand_dark);
            gl.uniform_3_f32_slice(g.u("u_grid_color"), &c.grid);
            gl.uniform_3_f32_slice(g.u("u_glow_color"), &c.glow);
            gl.uniform_3_f32_slice(g.u("u_sun_dir"), &c.sun_dir);
            gl.uniform_3_f32_slice(g.u("u_sun_color"), &c.sun_color);
            gl.uniform_3_f32_slice(g.u("u_sky"), &c.sky_ambient);
            gl.uniform_3_f32_slice(g.u("u_eye"), &scene.eye.to_array());
            gl.uniform_3_f32_slice(g.u("u_fog_color"), &c.fog);
            gl.uniform_1_f32(g.u("u_fog_density"), c.fog_density);
            gl.uniform_1_f32(g.u("u_time"), scene.time);
            gl.uniform_1_f32(g.u("u_brightness"), c.brightness);
            gl.uniform_1_i32(g.u("u_grid"), (scene.env.grid || plain) as i32);
            gl.uniform_1_f32(g.u("u_grid_spacing"), if plain { 1.0 } else { scene.env.grid_spacing });
            gl.uniform_1_i32(g.u("u_area"), scene.env.play_area as i32);
            gl.uniform_1_i32(g.u("u_plain"), plain as i32);
            gl.uniform_1_i32(g.u("u_picture"), panorama.is_some() as i32);
            let mut poly: Vec<f32> = scene.area.iter().take(MOST_CORNERS).flat_map(|p| [p[0], p[1]]).collect();
            let poly_n = (poly.len() / 2) as i32;
            poly.resize(2 * MOST_CORNERS, 0.0);
            gl.uniform_2_f32_slice(g.u("u_poly"), &poly);
            gl.uniform_1_i32(g.u("u_poly_n"), poly_n);
            let mut blobs: Vec<f32> = Vec::new();
            if scene.env.show_devices {
                for o in scene.objects.iter().take(16) {
                    let p = o.transform.w_axis;
                    if p.y < 3.0 {
                        let r = 0.12 + p.y.max(0.0) * 0.06;
                        blobs.extend_from_slice(&[p.x, p.z, r]);
                    }
                }
            }
            let blob_n = (blobs.len() / 3) as i32;
            blobs.resize(48, 0.0);
            gl.uniform_3_f32_slice(g.u("u_blobs"), &blobs);
            gl.uniform_1_i32(g.u("u_blob_n"), blob_n);
            gl.bind_vertex_array(Some(gpu.floor_vao));
            if panorama.is_some() {
                gl.enable(glow::BLEND);
                gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE);
            }
            gl.draw_elements(glow::TRIANGLES, gpu.floor_count, glow::UNSIGNED_INT, 0);
            gl.disable(glow::BLEND);
            draw_calls += 1;
        }

        // Device models: opaque, then translucent parts.
        if scene.env.show_devices {
            for pass_translucent in [false, true] {
                if pass_translucent {
                    gl.enable(glow::BLEND);
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                    gl.depth_mask(false);
                }
                for o in &scene.objects {
                    let name = if self.model(gl, &o.model).is_some() { o.model.as_str() } else { o.fallback };
                    let ready = !name.is_empty() && self.model(gl, name).is_some();
                    if !pass_translucent && !o.model.is_empty() && matches!(self.models.get(&o.model), Some(ModelEntry::Missing)) {
                        // One that still loads will be there in a moment.
                        let replaced = !name.is_empty() && !matches!(self.models.get(name), Some(ModelEntry::Missing));
                        missing.add(&o.model, replaced);
                    }
                    if !ready {
                        continue;
                    }
                    let gpu = self.gpu.as_ref().expect("initialized above");
                    let model = match self.models.get(name) {
                        Some(ModelEntry::Ready(m)) => m,
                        _ => continue,
                    };
                    Self::begin_model_program(gl, gpu, scene, c);
                    let p = &gpu.model;
                    gl.uniform_matrix_4_f32_slice(p.u("u_mvp"), false, &(vp * o.transform).to_cols_array());
                    gl.uniform_matrix_4_f32_slice(p.u("u_model"), false, &o.transform.to_cols_array());
                    gl.uniform_1_f32(p.u("u_highlight"), o.highlight);
                    gl.uniform_1_i32(p.u("u_tex"), 0);
                    gl.active_texture(glow::TEXTURE0);
                    for mesh in &model.meshes {
                        let material = model.materials.get(mesh.material).cloned().unwrap_or_default();
                        let translucent = material.opacity < 0.99;
                        if translucent != pass_translucent {
                            continue;
                        }
                        let tex = material.texture.and_then(|t| model.textures.get(t).copied());
                        gl.uniform_1_i32(p.u("u_use_tex"), tex.is_some() as i32);
                        gl.bind_texture(glow::TEXTURE_2D, tex);
                        gl.uniform_1_i32(p.u("u_use_vcolor"), mesh.colored as i32);
                        gl.uniform_3_f32_slice(p.u("u_diffuse"), &material.diffuse);
                        gl.uniform_1_f32(p.u("u_spec"), material.specular.clamp(0.0, 1.0));
                        gl.uniform_1_f32(p.u("u_shininess"), material.shininess.clamp(1.0, 256.0));
                        gl.uniform_1_f32(p.u("u_alpha"), material.opacity.clamp(0.0, 1.0));
                        gl.bind_vertex_array(Some(mesh.vao));
                        gl.draw_elements(glow::TRIANGLES, mesh.count, glow::UNSIGNED_INT, 0);
                        draw_calls += 1;
                    }
                    if !pass_translucent {
                        triangles += model.triangles;
                    }
                }
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }

        gl.bind_vertex_array(None);
        gl.use_program(None);
        gl.disable(glow::DEPTH_TEST);

        if timing {
            gl.end_query(glow::TIME_ELAPSED);
        }

        let cpu_ms = cpu_start.elapsed().as_secs_f32() * 1000.0;
        if let Ok(mut s) = self.stats.lock() {
            s.cpu_ms.push_back(cpu_ms);
            while s.cpu_ms.len() > STATS_LEN {
                s.cpu_ms.pop_front();
            }
            if let Some(g) = gpu_ms {
                s.gpu_ms.push_back(g);
                while s.gpu_ms.len() > STATS_LEN {
                    s.gpu_ms.pop_front();
                }
            }
            s.triangles = triangles;
            s.draw_calls = draw_calls;
            s.missing_models = missing;
            s.panorama_problem = self.panorama.problem().map(str::to_owned);
        }
    }

    /// Use the program for models and set what all of them share.
    unsafe fn begin_model_program(gl: &glow::Context, gpu: &Gpu, scene: &Scene, c: &SceneColors) {
        let p = &gpu.model;
        gl.use_program(Some(p.program));
        gl.uniform_1_f32(p.u("u_brightness"), c.brightness);
        gl.uniform_3_f32_slice(p.u("u_sun_dir"), &c.sun_dir);
        let around = openvrx_config::light_around(scene.reflections);
        gl.uniform_3_f32_slice(p.u("u_sun_color"), &c.sun_color.map(|c| c * scene.reflections));
        gl.uniform_3_f32_slice(p.u("u_sky"), &c.sky_ambient.map(|c| c * around));
        gl.uniform_3_f32_slice(p.u("u_ground"), &c.ground_ambient.map(|c| c * around));
        gl.uniform_3_f32_slice(p.u("u_eye"), &scene.eye.to_array());
        gl.uniform_3_f32_slice(p.u("u_fog_color"), &c.fog);
        gl.uniform_1_f32(p.u("u_fog_density"), c.fog_density);
        gl.uniform_3_f32_slice(p.u("u_highlight_color"), &c.highlight);
    }

    unsafe fn drop_models(&mut self, gl: &glow::Context) {
        for (_, entry) in self.models.drain() {
            if let ModelEntry::Ready(m) = entry {
                m.free(gl);
            }
        }
    }

    /// Free every GL object (call from `eframe::App::on_exit`).
    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: eframe makes the context current for `on_exit`; everything
        // freed here was made in it and is forgotten at the same time.
        unsafe {
            self.drop_models(gl);
            self.panorama.free(gl);
            if let Some(gpu) = self.gpu.take() {
                for p in [&gpu.model, &gpu.sky, &gpu.ground] {
                    gl.delete_program(p.program);
                }
                gl.delete_vertex_array(gpu.sky_vao);
                gl.delete_buffer(gpu.sky_vbo);
                gl.delete_vertex_array(gpu.floor_vao);
                gl.delete_buffer(gpu.floor_vbo);
                gl.delete_buffer(gpu.floor_ebo);
                for (q, _) in gpu.queries {
                    gl.delete_query(q);
                }
            }
        }
    }
}

/// Model-to-world transform of a device pose.
pub fn pose_matrix(pose: &openvrx_core::pose::Pose) -> Mat4 {
    Mat4::from_rotation_translation(pose.orientation, pose.position)
}

/// SteamVR's generic model for a device, drawn when its driver's model
/// isn't there, as in SteamVR.  Empty for devices SteamVR has none for.
pub fn fallback_for(dev: &openvrx_core::DeviceSnapshot) -> &'static str {
    openvrx_assets::generic::generic_model(crate::devicon::kind_of(dev)).unwrap_or("")
}

/// The play-area outline of a room setup in world XZ, for [`Scene::area`].
pub fn play_area(room: &RoomSetup) -> Vec<[f32; 2]> {
    let corners = if room.chaperone.len() >= 3 { thinned(room.chaperone.clone()) } else { room.play_area_corners().to_vec() };
    corners.iter().map(Vec2::to_array).collect()
}

/// An outline without the corners that matter least, so that all of it can be
/// drawn: again and again the one goes that makes the smallest triangle with
/// its neighbors.
fn thinned(mut corners: Vec<Vec2>) -> Vec<Vec2> {
    let matters = |corners: &[Vec2], at: usize| {
        let [before, after] = [at + corners.len() - 1, at + 1].map(|at| corners[at % corners.len()]);
        (corners[at] - before).perp_dot(after - before).abs()
    };
    let mut sizes: Vec<f32> = (0..corners.len()).map(|at| matters(&corners, at)).collect();
    while corners.len() > MOST_CORNERS {
        let least = (1..sizes.len()).fold(0, |least, at| if sizes[at] < sizes[least] { at } else { least });
        corners.remove(least);
        sizes.remove(least);
        for beside in [least + corners.len() - 1, least].map(|at| at % corners.len()) {
            sizes[beside] = matters(&corners, beside);
        }
    }
    corners
}

/// Where the surroundings stand in a room, for [`Scene::origin`].  The floor of
/// the 3D view is at 0, wherever the room's is.
pub fn origin(room: &RoomSetup) -> Mat4 {
    let (middle, turned) = room.standing_origin();
    Mat4::from_rotation_translation(turned, Vec3::new(middle.x, 0.0, middle.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_play_area_without_walls_is_turned_as_the_room_is() {
        let room = RoomSetup {
            play_area_center: Vec3::new(1.0, 0.0, -2.0),
            play_area_size: Vec2::new(2.0, 3.0),
            play_area_yaw: 0.5,
            floor_height: Some(0.0),
            ..RoomSetup::default()
        };
        assert_eq!(play_area(&room), room.play_area_corners().map(|corner| corner.to_array()));
        // The front is the middle of the side between its first two corners.
        let front = origin(&room).transform_point3(Vec3::new(0.0, 0.0, -1.5));
        let side = room.play_area_corners();
        assert!(Vec2::new(front.x, front.z).distance((side[0] + side[1]) / 2.0) < 1e-5, "{front}");
    }

    #[test]
    fn the_surroundings_go_along_with_the_standing_origin_and_not_with_the_walls() {
        let walls = [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)].map(Vec2::from).to_vec();
        let mut room = RoomSetup { chaperone: walls.clone(), play_area_size: Vec2::splat(4.0), floor_height: Some(0.3), ..RoomSetup::default() };
        assert_eq!(origin(&room), Mat4::IDENTITY, "on the floor of the view");
        room.move_standing_origin(Vec3::new(1.0, 1.7, 0.0), std::f32::consts::FRAC_PI_2);
        assert_eq!(play_area(&room), walls.iter().map(Vec2::to_array).collect::<Vec<_>>());
        let ahead = origin(&room).transform_point3(Vec3::NEG_Z);
        assert!(ahead.distance(Vec3::ZERO) < 1e-5, "a metre to the left of the new middle: {ahead}");
    }

    #[test]
    fn an_outline_with_many_corners_is_drawn_all_around_with_fewer() {
        // A room of 4 x 4 m without its upper right quarter, with a corner
        // every few centimetres, as other programs may keep it.
        let sharp = [(-2.0, -2.0), (0.0, -2.0), (0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (-2.0, 2.0)].map(Vec2::from);
        let along = |(from, to): (&Vec2, &Vec2)| (0..170).map(|n| from.lerp(*to, n as f32 / 170.0)).collect::<Vec<_>>();
        let chaperone: Vec<Vec2> = sharp.iter().zip(sharp.iter().cycle().skip(1)).flat_map(along).collect();
        assert_eq!(chaperone.len(), 1020);
        let area = play_area(&RoomSetup { chaperone, ..RoomSetup::default() });
        assert_eq!(area.len(), MOST_CORNERS);
        for corner in sharp {
            assert!(area.iter().any(|at| Vec2::from(*at).distance(corner) < 1e-4), "{corner} is gone");
        }
        // A round one stays round, and one that fits stays as it is.
        let round = |n: usize| (0..n).map(|i| Vec2::from_angle(i as f32 / n as f32 * std::f32::consts::TAU) * 2.0).collect::<Vec<_>>();
        let thin = thinned(round(1000));
        let gaps = thin.iter().zip(thin.iter().cycle().skip(1)).map(|(a, b)| a.distance(*b));
        assert!(thin.len() == MOST_CORNERS && gaps.fold(0.0, f32::max) < 0.8, "{thin:?}");
        assert_eq!(thinned(round(MOST_CORNERS)), round(MOST_CORNERS));
    }

    #[test]
    fn missing_models_are_named_with_what_is_shown_instead() {
        let mut missing = MissingModels::default();
        assert_eq!(missing.text(), None);
        for model in ["a_headset", "a_glove", "a_headset"] {
            missing.add(model, true);
        }
        let replaced = "Models not found, shown with SteamVR's generic ones: a_headset, a_glove";
        assert_eq!(missing.text().as_deref(), Some(replaced));
        // Without SteamVR there is nothing to show instead.
        missing.add("generic_tracker", false);
        assert_eq!(missing.text(), Some(format!("{replaced}\nModels not found, not shown: generic_tracker")));
    }
}
