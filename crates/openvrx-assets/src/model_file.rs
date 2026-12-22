//! Render models in OpenVRX's own binary form, as stored in art packs.
//!
//! SteamVR's models are text files with textures of up to 48 MB that take
//! seconds to read.  This form holds the same geometry ready for the
//! graphics card and the textures as JPEG or, with transparency, PNG.

use std::io::Cursor;
use std::path::PathBuf;

use crate::model::{Material, ModelMesh, RenderModel, Texture};
use crate::{AssetError, Rgba};

const MAGIC: &[u8; 4] = b"OVM1";
/// Quality of JPEG textures.
const JPEG_QUALITY: u8 = 90;

fn put_text(out: &mut Vec<u8>, text: &str) {
    let bytes = &text.as_bytes()[..text.len().min(u16::MAX as usize)];
    out.extend((bytes.len() as u16).to_le_bytes());
    out.extend(bytes);
}

fn put_floats(out: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    for v in values {
        out.extend(v.to_le_bytes());
    }
}

fn texture_bytes(texture: &Texture) -> Result<Vec<u8>, AssetError> {
    let image = &texture.image;
    if image.pixels.chunks_exact(4).any(|p| p[3] < 250) {
        return image.to_png();
    }
    let rgb: Vec<u8> = image.pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode(&rgb, image.width, image.height, image::ExtendedColorType::Rgb8)
        .map_err(|e| AssetError::parse(&texture.path, e.to_string()))?;
    Ok(out.into_inner())
}

/// Encode a model.
pub fn encode(model: &RenderModel) -> Result<Vec<u8>, AssetError> {
    let mut out = MAGIC.to_vec();
    put_text(&mut out, &model.name);
    out.extend((model.materials.len() as u32).to_le_bytes());
    for m in &model.materials {
        put_text(&mut out, &m.name);
        put_floats(&mut out, m.diffuse);
        put_floats(&mut out, [m.specular, m.shininess, m.opacity]);
        out.extend(m.texture.map_or(u32::MAX, |t| t as u32).to_le_bytes());
    }
    out.extend((model.textures.len() as u32).to_le_bytes());
    for texture in &model.textures {
        let name = texture.path.file_name().unwrap_or_default().to_string_lossy();
        put_text(&mut out, &name);
        let bytes = texture_bytes(texture)?;
        out.extend((bytes.len() as u32).to_le_bytes());
        out.extend(bytes);
    }
    out.extend((model.meshes.len() as u32).to_le_bytes());
    for mesh in &model.meshes {
        out.extend((mesh.material as u32).to_le_bytes());
        out.extend((mesh.positions.len() as u32).to_le_bytes());
        out.extend((mesh.indices.len() as u32).to_le_bytes());
        put_floats(&mut out, mesh.positions.iter().flatten().copied());
        // One part in 32767 is far below what shading shows.
        let normal = |i: usize| mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
        for v in (0..mesh.positions.len()).flat_map(normal) {
            out.extend(((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
        }
        let uv = |i: usize| mesh.uvs.get(i).copied().unwrap_or_default();
        put_floats(&mut out, (0..mesh.positions.len()).flat_map(uv));
        for i in &mesh.indices {
            out.extend(i.to_le_bytes());
        }
    }
    Ok(out)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.0.len() {
            return Err("the model is cut off".into());
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("four bytes")))
    }

    /// A number of things that take at least `size` bytes each.
    fn count(&mut self, size: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n.checked_mul(size).is_none_or(|bytes| bytes > self.0.len()) {
            return Err("the model is cut off".into());
        }
        Ok(n)
    }

    fn text(&mut self) -> Result<String, String> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().expect("two bytes"));
        Ok(String::from_utf8_lossy(self.take(n as usize)?).into_owned())
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N], String> {
        let bytes = self.take(4 * N)?;
        Ok(std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().expect("four bytes"))))
    }
}

/// Decode a model.
pub fn decode(bytes: &[u8]) -> Result<RenderModel, String> {
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC {
        return Err("not a model".into());
    }
    let name = r.text()?;
    let mut materials = Vec::new();
    for _ in 0..r.count(30)? {
        let name = r.text()?;
        let diffuse = r.floats()?;
        let [specular, shininess, opacity] = r.floats()?;
        let texture = Some(r.u32()?).filter(|t| *t != u32::MAX).map(|t| t as usize);
        materials.push(Material { name, diffuse, texture, specular, shininess, opacity });
    }
    let mut textures = Vec::new();
    for _ in 0..r.count(6)? {
        let path = PathBuf::from(r.text()?);
        let n = r.u32()? as usize;
        let image = Rgba::decode(r.take(n)?, &path).map_err(|e| e.to_string())?;
        textures.push(Texture { path, image });
    }
    let mut meshes = Vec::new();
    for _ in 0..r.count(12)? {
        let material = r.u32()? as usize;
        let vertices = r.u32()? as usize;
        let indices = r.u32()? as usize;
        if vertices.checked_mul(26).zip(indices.checked_mul(4)).is_none_or(|(v, i)| v + i > r.0.len()) {
            return Err("the model is cut off".into());
        }
        let positions = (0..vertices).map(|_| r.floats()).collect::<Result<_, _>>()?;
        let mut normals = Vec::with_capacity(vertices);
        for _ in 0..vertices {
            let b = r.take(6)?;
            normals.push(std::array::from_fn(|i| i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as f32 / 32767.0));
        }
        let uvs = (0..vertices).map(|_| r.floats()).collect::<Result<_, _>>()?;
        let indices = (0..indices).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
        if indices.iter().any(|i| *i as usize >= vertices) || material >= materials.len().max(1) {
            return Err("the model refers to parts it doesn't have".into());
        }
        meshes.push(ModelMesh { positions, normals, uvs, colors: Vec::new(), indices, material });
    }
    if materials.iter().any(|m| m.texture.is_some_and(|t| t >= textures.len())) {
        return Err("the model refers to parts it doesn't have".into());
    }
    let mut model = RenderModel { name, folder: None, meshes, materials, textures, bounds: Default::default(), warnings: Vec::new() };
    model.update_bounds();
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> RenderModel {
        let mut model = RenderModel {
            name: "thing".into(),
            folder: None,
            meshes: vec![ModelMesh {
                positions: vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.2, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 3],
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]],
                colors: Vec::new(),
                indices: vec![0, 1, 2],
                material: 0,
            }],
            materials: vec![Material { name: "shell".into(), texture: Some(0), ..Default::default() }],
            textures: vec![Texture { path: "shell.png".into(), image: Rgba { width: 2, height: 2, pixels: [10, 20, 30, 128].repeat(4) } }],
            bounds: Default::default(),
            warnings: Vec::new(),
        };
        model.update_bounds();
        model
    }

    #[test]
    fn models_survive_the_round_trip() {
        let model = model();
        assert_eq!(decode(&encode(&model).unwrap()).unwrap(), model);
    }

    #[test]
    fn damaged_models_are_refused() {
        let bytes = encode(&model()).unwrap();
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n]).is_err(), "cut off after {n} bytes");
        }
        let mut wild = bytes.clone();
        let last = wild.len() - 4;
        wild[last..].copy_from_slice(&900u32.to_le_bytes());
        assert!(decode(&wild).is_err());
    }
}
