//! # OpenVRX device assets
//!
//! Status icons and render models for the devices OpenVRX shows, taken from
//! where SteamVR itself takes them: the user's SteamVR installation and the
//! drivers registered with it (Vive, Index, Oculus/Quest, PlayStation VR2,
//! Windows Mixed Reality via Oasis, PICO, Pimax, Varjo, ...).
//!
//! No device art is bundled with OpenVRX.  Those files belong to Valve and the
//! hardware vendors; they are read at run time from the user's own install,
//! exactly like SteamVR reads them from its drivers, or from a pack made of
//! them that only stays on the user's PC.  When a driver names no model, or
//! one that isn't there, SteamVR's generic one stands in (see [`generic`]),
//! as in SteamVR.  OpenVRX draws no device art of its own.
//!
//! * [`steamvr`] finds the SteamVR runtime and every driver folder
//!   (`openvrpaths.vrpath`, `drivers/*`, external drivers) and parses their
//!   `driver.vrresources` status icon tables.
//! * [`icons`] resolves the icon for a device kind and state, preferring the
//!   high-resolution `_2x`/`@2x` variants, and upscales it with Lanczos-3.
//! * [`model`] loads OBJ/MTL render models (with their JSON component lists)
//!   and their PNG/TGA/JPEG textures.
//! * [`library`] caches all of it and loads in the background.
//! * `devices` (feature `devices`) picks the icon of a device.
//! * `tint` (feature `tint`) paints icons in the user's colors, for the
//!   programs with a window.
//! * [`own_picture`] keeps pictures of the user's that stand in for icons.
//! * [`generic`] names SteamVR's generic models.
//! * [`backgrounds`] has the pictures around the user while no application
//!   runs.  They are OpenVRX's own, and the only pictures in the program.

pub mod backgrounds;
#[cfg(feature = "devices")]
pub mod devices;
/// Simple models drawn from code, only for tests of the renderers: devices
/// are never shown with them.
#[cfg(any(test, feature = "test-models"))]
pub mod fallback;
pub mod firmware;
pub mod generic;
pub mod icons;
pub mod json;
pub mod library;
pub mod model;
pub mod steamvr;
pub mod model_file;
pub mod own_picture;
pub mod own_steamvr;
pub mod pack;
pub mod parts;
pub mod source;
#[cfg(feature = "tint")]
pub mod tint;
pub mod upscale;

pub use icons::{IconKind, IconRequest, IconState};
pub use library::{AssetLibrary, Slot};
pub use model::{Material, ModelMesh, RenderModel, Texture};
pub use pack::{ArtPack, Files, PackSummary};
pub use steamvr::{DriverResources, SteamVrInstall};

/// Errors while loading assets.
#[derive(Debug, thiserror::Error)]
pub enum AssetError {
    /// A file could not be read.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: std::path::PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// A file was read but could not be understood.
    #[error("{path}: {message}")]
    Parse {
        /// The file.
        path: std::path::PathBuf,
        /// What was wrong.
        message: String,
    },
    /// The asset does not exist in any searched location.
    #[error("not found: {0}")]
    NotFound(String),
}

impl AssetError {
    pub(crate) fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        AssetError::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    pub(crate) fn parse(path: &std::path::Path, message: impl Into<String>) -> Self {
        AssetError::Parse {
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

/// An RGBA8 image (straight alpha, row-major, top row first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

impl Rgba {
    /// Decode a PNG, TGA, JPEG or BMP file.
    pub fn load(path: &std::path::Path) -> Result<Rgba, AssetError> {
        let bytes = std::fs::read(path).map_err(|e| AssetError::io(path, e))?;
        Self::decode(&bytes, path)
    }

    /// Decode image bytes; `path` names the source in errors and selects the
    /// format when the bytes have no signature (TGA).
    pub fn decode(bytes: &[u8], path: &std::path::Path) -> Result<Rgba, AssetError> {
        let format = image::guess_format(bytes)
            .ok()
            .or_else(|| image::ImageFormat::from_path(path).ok());
        let img = match format {
            Some(f) => image::load_from_memory_with_format(bytes, f),
            None => image::load_from_memory(bytes),
        }
        .map_err(|e| AssetError::parse(path, e.to_string()))?;
        let rgba = img.into_rgba8();
        Ok(Rgba {
            width: rgba.width(),
            height: rgba.height(),
            pixels: rgba.into_raw(),
        })
    }

    /// Resize with a Lanczos-3 filter (sharp upscaling of small icons).
    pub fn resized(&self, width: u32, height: u32) -> Rgba {
        if width == self.width && height == self.height {
            return self.clone();
        }
        let Some(src) = image::RgbaImage::from_raw(self.width, self.height, self.pixels.clone())
        else {
            return self.clone();
        };
        // Resample premultiplied so transparent pixels do not bleed their
        // (meaningless) color into the edges.
        let mut pre = src;
        for p in pre.pixels_mut() {
            let a = p[3] as u32;
            for c in 0..3 {
                p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
            }
        }
        let mut out = image::imageops::resize(
            &pre,
            width.max(1),
            height.max(1),
            image::imageops::FilterType::Lanczos3,
        );
        for p in out.pixels_mut() {
            let a = p[3] as u32;
            if a > 0 {
                for c in 0..3 {
                    p[c] = ((p[c] as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Rgba {
            width: out.width(),
            height: out.height(),
            pixels: out.into_raw(),
        }
    }

    /// Shrink (never enlarge) so neither side exceeds `max`.
    pub fn limited(self, max: u32) -> Rgba {
        if self.width <= max && self.height <= max {
            return self;
        }
        let k = max as f32 / self.width.max(self.height) as f32;
        let (w, h) = (
            ((self.width as f32 * k).round() as u32).max(1),
            ((self.height as f32 * k).round() as u32).max(1),
        );
        let Some(src) = image::RgbaImage::from_raw(self.width, self.height, self.pixels) else {
            return Rgba {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            };
        };
        let out = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
        Rgba {
            width: out.width(),
            height: out.height(),
            pixels: out.into_raw(),
        }
    }

    /// Encode as PNG bytes.
    pub fn to_png(&self) -> Result<Vec<u8>, AssetError> {
        let path = std::path::Path::new("<image>");
        let img = image::RgbaImage::from_raw(self.width, self.height, self.pixels.clone())
            .ok_or_else(|| AssetError::parse(path, "image dimensions do not match the pixel buffer"))?;
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .map_err(|e| AssetError::parse(path, e.to_string()))?;
        Ok(out.into_inner())
    }
}
