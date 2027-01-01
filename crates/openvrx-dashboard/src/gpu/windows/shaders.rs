//! The shaders.  They are compiled when the dashboard starts, with the
//! compiler that is part of Windows.

use windows::core::{s, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11PixelShader, ID3D11VertexShader};

use super::{cannot, made, GpuError};

const SOURCE: &str = include_str!("../shaders/dashboard.hlsl");

fn compile(entry: &str, target: PCSTR) -> Result<ID3DBlob, GpuError> {
    let name = std::ffi::CString::new(entry).unwrap_or_default();
    let (mut code, mut messages) = (None, None);
    // SAFETY: the source and the names outlive the call, and the
    // out-pointers live for it.
    let result = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            s!("dashboard.hlsl"),
            None,
            None,
            PCSTR(name.as_ptr().cast()),
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut messages),
        )
    };
    if let (Err(_), Some(messages)) = (&result, &messages) {
        tracing::error!(entry, "a shader can't be compiled: {}", String::from_utf8_lossy(bytes(messages)));
    }
    result.map_err(cannot("compile a shader"))?;
    made(code, "compile a shader")
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: the pointer and the size describe the blob's memory, which
    // lives as long as the blob and never changes.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

/// Compile a vertex shader.  Its code is needed for the input layout.
pub fn vertex(device: &ID3D11Device, entry: &str) -> Result<(ID3D11VertexShader, Vec<u8>), GpuError> {
    let code = compile(entry, s!("vs_5_0"))?;
    let mut shader = None;
    // SAFETY: the code and the out-pointer live for the call.
    unsafe { device.CreateVertexShader(bytes(&code), None, Some(&mut shader)) }.map_err(cannot("make a shader"))?;
    Ok((made(shader, "make a shader")?, bytes(&code).to_vec()))
}

/// Compile a pixel shader.
pub fn pixel(device: &ID3D11Device, entry: &str) -> Result<ID3D11PixelShader, GpuError> {
    let code = compile(entry, s!("ps_5_0"))?;
    let mut shader = None;
    // SAFETY: the code and the out-pointer live for the call.
    unsafe { device.CreatePixelShader(bytes(&code), None, Some(&mut shader)) }.map_err(cannot("make a shader"))?;
    made(shader, "make a shader")
}
