//! Render models: Wavefront OBJ geometry with MTL materials and PNG/TGA
//! textures, laid out the way SteamVR's `rendermodels` folders are.
//!
//! A model folder holds either one `<name>.obj`, or several component OBJs
//! listed in `<name>.json` (`components.<part>.filename`), or both.  The
//! complete `<name>.obj` is preferred; otherwise the visible components are
//! merged.  Coordinates are OpenVR's: metres, +Y up, -Z forward.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{json, AssetError, Rgba};

/// Largest texture side kept in memory (bigger ones are downscaled; some
/// SteamVR models ship 2048² uncompressed TGAs).
pub const MAX_TEXTURE_SIDE: u32 = 1024;

/// A texture image.
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    /// File it was loaded from.
    pub path: PathBuf,
    /// Pixels.
    pub image: Rgba,
}

/// Surface parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    /// Name in the MTL file.
    pub name: String,
    /// Diffuse color (used when there is no texture).
    pub diffuse: [f32; 3],
    /// Diffuse texture (index into [`RenderModel::textures`]).
    pub texture: Option<usize>,
    /// Specular strength (average of `Ks`).
    pub specular: f32,
    /// Specular exponent.
    pub shininess: f32,
    /// Opacity (`d`).
    pub opacity: f32,
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: "default".into(),
            diffuse: [0.55, 0.57, 0.6],
            texture: None,
            specular: 0.2,
            shininess: 24.0,
            opacity: 1.0,
        }
    }
}

/// One drawable piece: indexed triangles with one material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelMesh {
    /// Positions.
    pub positions: Vec<[f32; 3]>,
    /// Unit normals (same length as positions).
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates, `v` already flipped for top-row-first images.
    pub uvs: Vec<[f32; 2]>,
    /// Per-vertex colors (procedural models only; empty otherwise).
    pub colors: Vec<[f32; 3]>,
    /// Triangle list.
    pub indices: Vec<u32>,
    /// Index into [`RenderModel::materials`].
    pub material: usize,
}

/// A loaded render model.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderModel {
    /// Model name (folder name).
    pub name: String,
    /// Folder it came from (`None` for procedural models).
    pub folder: Option<PathBuf>,
    /// Meshes.
    pub meshes: Vec<ModelMesh>,
    /// Materials.
    pub materials: Vec<Material>,
    /// Textures.
    pub textures: Vec<Texture>,
    /// Axis-aligned bounds `(min, max)`.
    pub bounds: ([f32; 3], [f32; 3]),
    /// Files that failed to load (the model is still usable).
    pub warnings: Vec<String>,
}

impl RenderModel {
    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.meshes.iter().map(|m| m.indices.len() / 3).sum()
    }

    /// Recompute [`RenderModel::bounds`].
    pub fn update_bounds(&mut self) {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for p in self.meshes.iter().flat_map(|m| m.positions.iter()) {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        if min[0] > max[0] {
            min = [0.0; 3];
            max = [0.0; 3];
        }
        self.bounds = (min, max);
    }
}

/// Which OBJ files make up the model in `folder`.
fn model_files(folder: &Path, name: &str) -> Result<Vec<PathBuf>, AssetError> {
    let whole = folder.join(format!("{name}.obj"));
    if whole.is_file() {
        return Ok(vec![whole]);
    }
    let manifest = folder.join(format!("{name}.json"));
    if manifest.is_file() {
        let v = json::read(&manifest)?;
        let mut files = Vec::new();
        if let Some(components) = v.get("components").and_then(|c| c.as_object()) {
            for part in components.values() {
                let Some(file) = part.get("filename").and_then(|f| f.as_str()) else {
                    continue;
                };
                let hidden = part
                    .get("visibility")
                    .and_then(|vis| vis.get("default"))
                    .and_then(|d| d.as_bool())
                    == Some(false);
                let path = folder.join(file);
                if !hidden && path.is_file() && !files.contains(&path) {
                    files.push(path);
                }
            }
        }
        if !files.is_empty() {
            files.sort();
            return Ok(files);
        }
    }
    // No manifest: every OBJ except the alternate/touch-state parts.
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .map_err(|e| AssetError::io(folder, e))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("obj")))
        .filter(|p| {
            let n = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            !(n.contains("touch") || n.contains("low_res") || n.contains("scroll_wheel"))
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(AssetError::NotFound(format!(
            "no OBJ files in {}",
            folder.display()
        )));
    }
    Ok(files)
}

struct Loader {
    folder: PathBuf,
    materials: Vec<Material>,
    material_index: HashMap<String, usize>,
    textures: Vec<Texture>,
    texture_index: HashMap<PathBuf, Option<usize>>,
    warnings: Vec<String>,
}

impl Loader {
    fn texture(&mut self, path: PathBuf) -> Option<usize> {
        if let Some(t) = self.texture_index.get(&path) {
            return *t;
        }
        let loaded = match Rgba::load(&path) {
            Ok(img) => {
                self.textures.push(Texture {
                    path: path.clone(),
                    image: img.limited(MAX_TEXTURE_SIDE),
                });
                Some(self.textures.len() - 1)
            }
            Err(e) => {
                self.warnings.push(e.to_string());
                None
            }
        };
        self.texture_index.insert(path, loaded);
        loaded
    }

    fn parse_mtl(&mut self, path: &Path) {
        let text = match std::fs::read(path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                self.warnings.push(AssetError::io(path, e).to_string());
                return;
            }
        };
        let dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.folder.clone());
        let mut current: Option<Material> = None;
        let mut pending_texture: Option<PathBuf> = None;
        let finish = |loader: &mut Loader, m: Option<Material>, tex: Option<PathBuf>| {
            if let Some(mut m) = m {
                if let Some(t) = tex {
                    m.texture = loader.texture(t);
                }
                loader
                    .material_index
                    .insert(m.name.clone(), loader.materials.len());
                loader.materials.push(m);
            }
        };
        for line in text.lines() {
            let line = line.trim();
            let mut it = line.split_whitespace();
            let Some(tag) = it.next() else { continue };
            let nums = |it: std::str::SplitWhitespace<'_>| -> Vec<f32> {
                it.filter_map(|x| x.parse().ok()).collect()
            };
            match tag {
                "newmtl" => {
                    finish(self, current.take(), pending_texture.take());
                    let name = line["newmtl".len()..].trim().to_owned();
                    current = Some(Material {
                        name,
                        ..Material::default()
                    });
                }
                "Kd" => {
                    if let (Some(m), [r, g, b, ..]) = (current.as_mut(), nums(it).as_slice()) {
                        m.diffuse = [*r, *g, *b];
                    }
                }
                "Ks" => {
                    if let (Some(m), [r, g, b, ..]) = (current.as_mut(), nums(it).as_slice()) {
                        m.specular = (r + g + b) / 3.0;
                    }
                }
                "Ns" => {
                    if let (Some(m), [n, ..]) = (current.as_mut(), nums(it).as_slice()) {
                        m.shininess = n.clamp(1.0, 256.0);
                    }
                }
                "d" => {
                    if let (Some(m), [d, ..]) = (current.as_mut(), nums(it).as_slice()) {
                        m.opacity = d.clamp(0.0, 1.0);
                    }
                }
                "map_Kd" => {
                    // Options (`-bm 1`) may precede the file name; the name is last.
                    if let Some(file) = line.split_whitespace().last() {
                        pending_texture = Some(dir.join(file));
                    }
                }
                _ => {}
            }
        }
        finish(self, current, pending_texture);
    }

    fn material(&mut self, name: &str) -> usize {
        if let Some(i) = self.material_index.get(name) {
            return *i;
        }
        self.materials.push(Material {
            name: name.to_owned(),
            ..Material::default()
        });
        let i = self.materials.len() - 1;
        self.material_index.insert(name.to_owned(), i);
        i
    }

    /// The first material with a picture that one of these files describes.
    fn pictured_material(&self, libraries: &[PathBuf]) -> Option<usize> {
        let texts: Vec<String> =
            libraries.iter().filter_map(|path| std::fs::read(path).ok()).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).collect();
        let mut names = texts.iter().flat_map(|text| text.lines()).filter_map(|line| line.trim().strip_prefix("newmtl "));
        names.find_map(|name| self.material_index.get(name.trim()).copied().filter(|i| self.materials[*i].texture.is_some()))
    }

    fn parse_obj(&mut self, path: &Path, out: &mut Vec<ModelMesh>) -> Result<(), AssetError> {
        let bytes = std::fs::read(path).map_err(|e| AssetError::io(path, e))?;
        let text = String::from_utf8_lossy(&bytes);
        let dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.folder.clone());
        let mut v: Vec<[f32; 3]> = Vec::new();
        let mut vt: Vec<[f32; 2]> = Vec::new();
        let mut vn: Vec<[f32; 3]> = Vec::new();
        let mut meshes: Vec<(ModelMesh, HashMap<(i64, i64, i64), u32>)> = Vec::new();
        let mut current: Option<usize> = None;
        let mut libraries: Vec<PathBuf> = Vec::new();
        let default_material = self.material("default");

        for (line_no, line) in text.lines().enumerate() {
            let mut it = line.split_whitespace();
            let Some(tag) = it.next() else { continue };
            let floats = |it: std::str::SplitWhitespace<'_>| -> Vec<f32> {
                it.filter_map(|x| x.parse().ok()).collect()
            };
            match tag {
                "v" => match floats(it).as_slice() {
                    [x, y, z, ..] => v.push([*x, *y, *z]),
                    _ => {
                        return Err(AssetError::parse(
                            path,
                            format!("line {}: bad vertex", line_no + 1),
                        ))
                    }
                },
                "vt" => {
                    let f = floats(it);
                    vt.push([
                        f.first().copied().unwrap_or(0.0),
                        1.0 - f.get(1).copied().unwrap_or(0.0),
                    ]);
                }
                "vn" => match floats(it).as_slice() {
                    [x, y, z, ..] => vn.push(normalize([*x, *y, *z])),
                    _ => {
                        return Err(AssetError::parse(
                            path,
                            format!("line {}: bad normal", line_no + 1),
                        ))
                    }
                },
                "mtllib" => {
                    let file = line["mtllib".len()..].trim();
                    if !file.is_empty() {
                        self.parse_mtl(&dir.join(file));
                        libraries.push(dir.join(file));
                    }
                }
                "usemtl" => {
                    let name = line["usemtl".len()..].trim().to_owned();
                    let m = self.material(&name);
                    current = Some(
                        match meshes.iter().position(|(mesh, _)| mesh.material == m) {
                            Some(i) => i,
                            None => {
                                meshes.push((
                                    ModelMesh {
                                        material: m,
                                        ..Default::default()
                                    },
                                    HashMap::new(),
                                ));
                                meshes.len() - 1
                            }
                        },
                    );
                }
                "f" => {
                    let idx = match current {
                        Some(i) => i,
                        None => {
                            // The model doesn't say which material it uses,
                            // as that of the Vive's controller.  SteamVR
                            // takes one with a picture then.
                            let material = self.pictured_material(&libraries).unwrap_or(default_material);
                            meshes.push((
                                ModelMesh {
                                    material,
                                    ..Default::default()
                                },
                                HashMap::new(),
                            ));
                            current = Some(meshes.len() - 1);
                            meshes.len() - 1
                        }
                    };
                    let (mesh, lookup) = &mut meshes[idx];
                    let mut corners: Vec<u32> = Vec::with_capacity(4);
                    for tok in it {
                        let mut parts = tok.split('/');
                        let resolve = |s: Option<&str>, len: usize| -> Option<i64> {
                            let n: i64 = s.filter(|s| !s.is_empty())?.parse().ok()?;
                            let i = if n < 0 { len as i64 + n } else { n - 1 };
                            (0..len as i64).contains(&i).then_some(i)
                        };
                        let vi = resolve(parts.next(), v.len()).ok_or_else(|| {
                            AssetError::parse(
                                path,
                                format!("line {}: bad face index {tok}", line_no + 1),
                            )
                        })?;
                        let ti = resolve(parts.next(), vt.len()).unwrap_or(-1);
                        let ni = resolve(parts.next(), vn.len()).unwrap_or(-1);
                        let key = (vi, ti, ni);
                        let index = *lookup.entry(key).or_insert_with(|| {
                            mesh.positions.push(v[vi as usize]);
                            mesh.uvs
                                .push(if ti >= 0 { vt[ti as usize] } else { [0.0, 0.0] });
                            mesh.normals.push(if ni >= 0 {
                                vn[ni as usize]
                            } else {
                                [0.0, 0.0, 0.0]
                            });
                            (mesh.positions.len() - 1) as u32
                        });
                        corners.push(index);
                    }
                    for k in 1..corners.len().saturating_sub(1) {
                        mesh.indices
                            .extend_from_slice(&[corners[0], corners[k], corners[k + 1]]);
                    }
                }
                _ => {}
            }
        }
        for (mut mesh, _) in meshes {
            if mesh.indices.is_empty() {
                continue;
            }
            fill_missing_normals(&mut mesh);
            out.push(mesh);
        }
        Ok(())
    }
}

/// Load the render model `name` from `folder`.
pub fn load(folder: &Path, name: &str) -> Result<RenderModel, AssetError> {
    let files = model_files(folder, name)?;
    let mut loader = Loader {
        folder: folder.to_path_buf(),
        materials: Vec::new(),
        material_index: HashMap::new(),
        textures: Vec::new(),
        texture_index: HashMap::new(),
        warnings: Vec::new(),
    };
    let mut meshes = Vec::new();
    for f in &files {
        loader.parse_obj(f, &mut meshes)?;
    }
    if meshes.is_empty() {
        return Err(AssetError::parse(folder, "the model has no faces"));
    }
    let mut model = RenderModel {
        name: name.to_owned(),
        folder: Some(folder.to_path_buf()),
        meshes,
        materials: loader.materials,
        textures: loader.textures,
        bounds: ([0.0; 3], [0.0; 3]),
        warnings: loader.warnings,
    };
    model.update_bounds();
    Ok(model)
}

pub(crate) fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-12 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// Give vertices without a normal the average of their faces' normals.
pub(crate) fn fill_missing_normals(mesh: &mut ModelMesh) {
    let missing: Vec<bool> = mesh
        .normals
        .iter()
        .map(|n| n[0] == 0.0 && n[1] == 0.0 && n[2] == 0.0)
        .collect();
    if !missing.iter().any(|m| *m) {
        return;
    }
    let mut acc = vec![[0.0f32; 3]; mesh.positions.len()];
    for t in mesh.indices.chunks_exact(3) {
        let (a, b, c) = (
            mesh.positions[t[0] as usize],
            mesh.positions[t[1] as usize],
            mesh.positions[t[2] as usize],
        );
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            u[1] * w[2] - u[2] * w[1],
            u[2] * w[0] - u[0] * w[2],
            u[0] * w[1] - u[1] * w[0],
        ];
        for &i in t {
            for k in 0..3 {
                acc[i as usize][k] += n[k];
            }
        }
    }
    for (i, m) in missing.iter().enumerate() {
        if *m {
            mesh.normals[i] = normalize(acc[i]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_obj_with_quads_materials_and_negative_indices() {
        let dir = std::env::temp_dir().join(format!("openvrx-assets-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("thing");
        std::fs::create_dir_all(&folder).unwrap();
        // A 2x1 RGBA PNG texture.
        let mut png_bytes = Vec::new();
        image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255])
            .unwrap()
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        std::fs::write(folder.join("tex.png"), png_bytes).unwrap();
        std::fs::write(
            folder.join("thing.mtl"),
            "newmtl body\nKd 0 0 0\nmap_Kd tex.png\nNs 18\nnewmtl plain\nKd 0.2 0.4 0.6\n",
        )
        .unwrap();
        std::fs::write(
            folder.join("thing.obj"),
            "mtllib thing.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nvn 0 0 1\n\
             usemtl body\nf 1/1/1 2/2/1 3/3/1 4/4/1\nusemtl plain\nf -4 -3 -2\n",
        )
        .unwrap();
        let m = load(&folder, "thing").unwrap();
        assert_eq!(m.meshes.len(), 2);
        assert_eq!(m.triangle_count(), 3);
        assert_eq!(m.textures.len(), 1);
        assert_eq!(m.textures[0].image.width, 2);
        let body = &m.materials[m.meshes[0].material];
        assert_eq!(body.name, "body");
        assert_eq!(body.texture, Some(0));
        // v flipped: vt (0,0) is the bottom-left of the image = v 1.0.
        assert_eq!(m.meshes[0].uvs[0], [0.0, 1.0]);
        // The face without normals got computed ones (+Z for a CCW quad).
        let n = m.meshes[1].normals[0];
        assert!((n[2] - 1.0).abs() < 1e-5, "{n:?}");
        assert_eq!(m.bounds, ([0.0, 0.0, 0.0], [1.0, 1.0, 0.0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_model_without_a_choice_gets_the_material_with_a_picture() {
        let folder = std::env::temp_dir().join(format!("openvrx-assets-unchosen-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let picture = Rgba { width: 1, height: 1, pixels: vec![1, 2, 3, 255] };
        std::fs::write(folder.join("p.png"), picture.to_png().unwrap()).unwrap();
        std::fs::write(folder.join("thing.mtl"), "newmtl plain\nKd 1 1 1\nnewmtl pictured\nmap_Kd p.png\n").unwrap();
        std::fs::write(folder.join("thing.obj"), "mtllib thing.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 3\n").unwrap();
        let model = load(&folder, "thing").unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let material = &model.materials[model.meshes[0].material];
        assert_eq!((material.name.as_str(), material.texture), ("pictured", Some(0)));
    }

    #[test]
    fn component_manifest_skips_hidden_parts() {
        let dir =
            std::env::temp_dir().join(format!("openvrx-assets-components-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["body.obj", "trackpad_touch.obj"] {
            std::fs::write(dir.join(f), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        }
        std::fs::write(
            dir.join("ctl.json"),
            r#"{ "components": { "body": { "filename": "body.obj" }, "touch": { "filename": "trackpad_touch.obj", "visibility": { "default": false } }, "handgrip": {}, }, }"#,
        )
        .unwrap();
        let files = model_files(&dir, "ctl").unwrap();
        assert_eq!(files, vec![dir.join("body.obj")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
