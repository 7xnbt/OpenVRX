//! The shader programs, compiled once when the compositor starts.
//!
//! The compiled code is kept, so that a lost graphics device can be replaced
//! without compiling everything again.

use std::sync::{Arc, OnceLock};

use tracing::debug;
use windows::core::PCSTR;
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCompile, D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_WARNINGS_ARE_ERRORS,
};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, ID3DInclude};

/// Put in front of every other file.
const COMMON: &str = include_str!("../shaders/common.hlsl");
/// For what is in the common file itself.
const NOTHING: &str = "";
const LAYERS: &str = include_str!("../shaders/layers.hlsl");
const SURROUNDINGS: &str = include_str!("../shaders/surroundings.hlsl");
const BOUNDARY: &str = include_str!("../shaders/boundary.hlsl");
const MODELS: &str = include_str!("../shaders/models.hlsl");
const LENS: &str = include_str!("../shaders/lens.hlsl");
const CAMERA: &str = include_str!("../shaders/camera.hlsl");
const MOTION: &str = include_str!("../shaders/motion.hlsl");
const VIEW: &str = include_str!("../shaders/view.hlsl");

macro_rules! programs {
    ($($(#[$doc:meta])* $name:ident = $source:ident $entry:literal $profile:literal,)*) => {
        /// A shader program.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Program {
            $($(#[$doc])* $name,)*
        }

        impl Program {
            /// Program, source, and the names of the function and the profile
            /// with the zero byte the compiler wants.
            const ALL: &'static [(Program, &'static str, &'static str, &'static str)] =
                &[$((Program::$name, $source, concat!($entry, "\0"), concat!($profile, "\0")),)*];
        }
    };
}

programs! {
    /// One triangle over the whole target.
    FullVs = NOTHING "full_vs" "vs_5_0",
    /// A whole view of a program.
    ViewPs = LAYERS "view_ps" "ps_5_0",
    /// A flat or bent panel.
    PanelVs = LAYERS "panel_vs" "vs_5_0",
    /// Its picture.
    PanelPs = LAYERS "panel_ps" "ps_5_0",
    /// Part of a sphere.
    GlobePs = LAYERS "globe_ps" "ps_5_0",
    /// The headset's camera, all around.
    CameraPs = CAMERA "camera_ps" "ps_5_0",
    /// A flat screen for it.
    CameraScreenVs = CAMERA "camera_screen_vs" "vs_5_0",
    /// Its picture on that.
    CameraScreenPs = CAMERA "camera_screen_ps" "ps_5_0",
    /// A plain ground below a plain colour.
    GroundPs = SURROUNDINGS "ground_ps" "ps_5_0",
    /// One colour.
    EmptyPs = SURROUNDINGS "empty_ps" "ps_5_0",
    /// A picture of all directions.
    PanoramaPs = SURROUNDINGS "panorama_ps" "ps_5_0",
    /// One that has a size.
    DomePs = SURROUNDINGS "dome_ps" "ps_5_0",
    /// Walls and floor line of the boundary.
    BoundaryVs = BOUNDARY "boundary_vs" "vs_5_0",
    /// A wall.
    WallPs = BOUNDARY "wall_ps" "ps_5_0",
    /// The line on the floor.
    LinePs = BOUNDARY "line_ps" "ps_5_0",
    /// The floor beside that line.
    FloorPs = BOUNDARY "floor_ps" "ps_5_0",
    /// A render model's geometry.
    ModelVs = MODELS "model_vs" "vs_5_0",
    /// A render model's surface.
    ModelPs = MODELS "model_ps" "ps_5_0",
    /// The mesh of the lens correction.
    LensVs = LENS "lens_vs" "vs_5_0",
    /// The lens correction, colour by colour.
    LensPs = LENS "lens_ps" "ps_5_0",
    /// What the lens can't show.
    HiddenVs = LENS "hidden_vs" "vs_5_0",
    /// A copy in another size.
    CopyPs = LENS "copy_ps" "ps_5_0",
    /// An eye image as a camera beside the eye would have it.
    CameraViewPs = VIEW "camera_view_ps" "ps_5_0",
    /// Both eyes' images as one.
    JoinedPs = VIEW "joined_ps" "ps_5_0",
    /// How far apart these are where they meet, for every guess how close things
    /// are there.
    DifferencePs = VIEW "difference_ps" "ps_5_0",
    /// The best of these guesses.
    ClosenessPs = VIEW "closeness_ps" "ps_5_0",
    /// An image of the same size with a weight.
    BlendPs = LENS "blend_ps" "ps_5_0",
    /// One colour over everything.
    ColorPs = LENS "color_ps" "ps_5_0",
    /// Motion smoothing: a small picture of the brightness.
    BrightnessPs = MOTION "brightness_ps" "ps_5_0",
    /// That of two frames beside each other.
    PairPs = MOTION "pair_ps" "ps_5_0",
    /// Half the size.
    HalfPs = MOTION "half_ps" "ps_5_0",
    /// How every place moved.
    SearchPs = MOTION "search_ps" "ps_5_0",
    /// How far that can be trusted.
    TrustPs = MOTION "trust_ps" "ps_5_0",
    /// The same without strays.
    AgreedPs = MOTION "agreed_ps" "ps_5_0",
    /// A net that moves on.
    MovedVs = MOTION "moved_vs" "vs_5_0",
    /// Where its places came from.
    MovedPs = MOTION "moved_ps" "ps_5_0",
}

/// Every program as the graphics driver takes it.
pub struct Compiled {
    code: Vec<(Program, Vec<u8>)>,
}

impl Compiled {
    /// Compile everything, or return what was compiled before.  The error
    /// says which program it was.
    pub fn get() -> Result<Arc<Self>, String> {
        static COMPILED: OnceLock<Result<Arc<Compiled>, String>> = OnceLock::new();
        COMPILED.get_or_init(|| Self::compile().map(Arc::new)).clone()
    }

    fn compile() -> Result<Self, String> {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = Program::ALL
                .iter()
                .map(|(program, source, entry, profile)| (program, scope.spawn(move || compile(source, entry, profile))))
                .collect();
            let code = jobs
                .into_iter()
                .map(|(program, job)| match job.join() {
                    Ok(Ok(code)) => Ok((*program, code)),
                    Ok(Err(text)) => Err(format!("the shader {program:?} can't be compiled: {text}")),
                    Err(_) => Err(format!("compiling the shader {program:?} failed")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Self { code })
        })
    }

    /// The code of a program.
    pub fn code(&self, program: Program) -> &[u8] {
        self.code.iter().find(|(p, _)| *p == program).map_or(&[], |(_, code)| code)
    }
}

/// Compile one function; both names end with a zero byte.
fn compile(source: &str, entry: &'static str, profile: &'static str) -> Result<Vec<u8>, String> {
    if !entry.ends_with('\0') || !profile.ends_with('\0') {
        return Err("its name has no end".into());
    }
    let text = format!("{COMMON}\n#line 1\n{source}");
    // The compiler belongs to Windows.  Another version of it may warn about
    // something this one doesn't; that must not keep the headset dark.
    let strict = if cfg!(test) { D3DCOMPILE_WARNINGS_ARE_ERRORS } else { 0 };
    let flags = D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3 | strict;
    let (mut code, mut messages) = (None, None);
    // SAFETY: the source is valid for its length, both names end with a zero
    // byte, and the results are checked.
    let result = unsafe {
        let (entry, profile) = (PCSTR(entry.as_ptr()), PCSTR(profile.as_ptr()));
        let (source, size, no_files) = (text.as_ptr().cast(), text.len(), None::<&ID3DInclude>);
        D3DCompile(source, size, PCSTR::null(), None, no_files, entry, profile, flags, 0, &mut code, Some(&mut messages))
    };
    let messages = messages.as_ref().map(|m| String::from_utf8_lossy(bytes(m)).trim_end_matches('\0').trim().to_owned());
    match (result, code) {
        (Ok(()), Some(code)) => {
            if let Some(messages) = messages.filter(|m| !m.is_empty()) {
                debug!("the shader compiler has remarks about {}: {messages}", entry.trim_end_matches('\0'));
            }
            Ok(bytes(&code).to_vec())
        }
        (result, _) => {
            let error = result.err().map(|e| e.to_string());
            Err(messages.or(error).unwrap_or_else(|| "the compiler returned nothing".into()))
        }
    }
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob owns that many bytes and lives as long as the slice.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shader_compiles_without_a_warning() {
        let compiled = Compiled::get().expect("every shader");
        for (program, ..) in Program::ALL {
            assert!(compiled.code(*program).starts_with(b"DXBC"), "{program:?}");
        }
    }
}
