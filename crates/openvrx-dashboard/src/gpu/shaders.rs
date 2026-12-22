//! The shaders.  They are compiled when the dashboard starts, with the
//! compiler that is part of Windows.

use windows::core::{s, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11PixelShader, ID3D11VertexShader};

use super::{cannot, made, GpuError};

const SOURCE: &str = r"
Texture2D picture : register(t0);
SamplerState smooth : register(s0);

// egui's shapes.

cbuffer Canvas : register(b0) {
    float2 points;
    float2 unused;
};

struct Corner {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
    float4 color : COLOR0;
};

Corner shape_vertex(float2 position : POSITION, float2 uv : TEXCOORD0, float4 color : COLOR0) {
    Corner corner;
    corner.position = float4(2.0 * position.x / points.x - 1.0, 1.0 - 2.0 * position.y / points.y, 0.0, 1.0);
    corner.uv = uv;
    corner.color = color;
    return corner;
}

float4 shape_pixel(Corner corner) : SV_TARGET {
    return corner.color * picture.Sample(smooth, corner.uv);
}

// Whole textures.

struct Place {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
};

// One triangle that covers the target.
Place full_vertex(uint id : SV_VertexID) {
    Place place;
    place.uv = float2((id << 1) & 2, id & 2);
    place.position = float4(place.uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return place;
}

cbuffer Corners : register(b0) {
    float4 corners[4];
};

// Two triangles between four corners.
Place placed_vertex(uint id : SV_VertexID) {
    static const uint order[6] = { 0, 1, 2, 2, 1, 3 };
    uint corner = order[id];
    Place place;
    place.uv = float2(corner & 1, corner >> 1);
    place.position = corners[corner];
    return place;
}

float4 copy_pixel(Place place) : SV_TARGET {
    return picture.Sample(smooth, place.uv);
}

float3 linear_from_srgb(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow(abs((c + 0.055) / 1.055), 2.4);
}

// From gamma-encoded colours that were multiplied by alpha to linear ones
// that are.  The target encodes them again when it stores them.
float4 to_linear_pixel(Place place) : SV_TARGET {
    float4 c = picture.Load(int3(place.position.xy, 0));
    if (c.a <= 0.0) {
        return 0.0;
    }
    return float4(linear_from_srgb(saturate(c.rgb / c.a)) * c.a, c.a);
}
";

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
