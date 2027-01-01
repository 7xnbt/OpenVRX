//! Compiled by Windows' own compiler.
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

use super::Program;

/// Put in front of every other file.
const COMMON: &str = include_str!("../../shaders/common.hlsl");
/// For what is in the common file itself.
pub(super) const NOTHING: &str = "";
pub(super) const LAYERS: &str = include_str!("../../shaders/layers.hlsl");
pub(super) const SURROUNDINGS: &str = include_str!("../../shaders/surroundings.hlsl");
pub(super) const BOUNDARY: &str = include_str!("../../shaders/boundary.hlsl");
pub(super) const MODELS: &str = include_str!("../../shaders/models.hlsl");
pub(super) const LENS: &str = include_str!("../../shaders/lens.hlsl");
pub(super) const CAMERA: &str = include_str!("../../shaders/camera.hlsl");
pub(super) const MOTION: &str = include_str!("../../shaders/motion.hlsl");
pub(super) const VIEW: &str = include_str!("../../shaders/view.hlsl");
pub(super) const RIM: &str = include_str!("../../shaders/rim.hlsl");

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
