//! With Direct3D 11.

use std::time::Duration;

use glam::Mat4;
use openvrx_client::graphics::OpenSwapchain;
use windows::core::{s, Error, Result, PCSTR};
use windows::Win32::Foundation::{E_FAIL, E_POINTER, FILETIME};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

use crate::common::Program;
use crate::scene::{Object, SKY};

/// Time the processor has spent on this program so far.
pub fn processor_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: plain call for this process that fills in the four times.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) }.expect("every process may ask that");
    let ticks = |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_nanos((ticks(&times[2]) + ticks(&times[3])) * 100)
}

const SHADERS: &str = "
cbuffer Object : register(b0) {
    float4x4 clip_from_room;
    float4x4 room_from_object;
    float4 color; // alpha: side of the squares of a pattern in metres, 0 for none
};
struct Corner { float4 clip : SV_Position; float3 normal : NORMAL; float3 at : AT; };
static const float3 SIDES[6] = { float3(1,0,0), float3(-1,0,0), float3(0,1,0), float3(0,-1,0), float3(0,0,1), float3(0,0,-1) };
static const float2 CORNERS[6] = { float2(-1,-1), float2(1,-1), float2(1,1), float2(-1,-1), float2(1,1), float2(-1,1) };
Corner cube_vs(uint id : SV_VertexID) {
    float3 n = SIDES[id / 6], u = n.yzx, w = cross(n, u);
    float2 c = CORNERS[id % 6];
    float4 at = mul(room_from_object, float4((n + u * c.x + w * c.y) * 0.5, 1));
    Corner o;
    o.clip = mul(clip_from_room, at);
    o.normal = mul((float3x3)room_from_object, n);
    o.at = at.xyz;
    return o;
}
float4 cube_ps(Corner i) : SV_Target {
    float light = 0.25 + 0.75 * saturate(dot(normalize(i.normal), normalize(float3(0.4, 0.8, 0.45))));
    float3 paint = color.rgb;
    if (color.a > 0) {
        float2 square = floor(i.at.xz / color.a);
        paint *= frac((square.x + square.y) * 0.5) < 0.25 ? 1.0 : 0.45;
    }
    return float4(paint * light, 1);
}
";

#[repr(C)]
struct ObjectConstants {
    clip_from_room: [f32; 16],
    room_from_object: [f32; 16],
    color: [f32; 4],
}

fn missing() -> Error {
    Error::from(E_POINTER)
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let (mut code, mut errors) = (None, None);
    let text = SHADERS.as_bytes();
    let compiled = unsafe { D3DCompile(text.as_ptr().cast(), text.len(), None, None, None, entry, target, 0, 0, &mut code, Some(&mut errors)) };
    match errors.filter(|_| compiled.is_err()) {
        Some(errors) => Err(Error::new(E_FAIL, &*String::from_utf8_lossy(bytes(&errors)))),
        None => compiled.and(code.ok_or_else(missing)),
    }
}

/// What the program draws with.
pub struct Brush {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    surface: ID3D11RasterizerState,
    depth: ID3D11DepthStencilView,
    size: [u32; 2],
}

impl Brush {
    /// How large its images are for a headset that wants them like this.
    pub fn size(wanted: [u32; 2]) -> [u32; 2] {
        wanted
    }

    /// For images of this size.
    pub fn new(program: &Program, size: [u32; 2]) -> Self {
        Self::made(&program.card.device, size).expect("shaders and buffers")
    }

    fn made(device: &ID3D11Device, size: [u32; 2]) -> Result<Self> {
        let (mut vertex, mut pixel, mut constants, mut surface, mut texture, mut depth) = (None, None, None, None, None, None);
        unsafe {
            device.CreateVertexShader(bytes(&compile(s!("cube_vs"), s!("vs_5_0"))?), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&compile(s!("cube_ps"), s!("ps_5_0"))?), None, Some(&mut pixel))?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<ObjectConstants>() as u32,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            device.CreateBuffer(&desc, None, Some(&mut constants))?;
            let desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            };
            device.CreateRasterizerState(&desc, Some(&mut surface))?;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size[0],
                Height: size[1],
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_D32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: D3D11_BIND_DEPTH_STENCIL.0 as u32,
                ..Default::default()
            };
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            device.CreateDepthStencilView(&texture.ok_or_else(missing)?, None, Some(&mut depth))?;
        }
        Ok(Self {
            vertex: vertex.ok_or_else(missing)?,
            pixel: pixel.ok_or_else(missing)?,
            constants: constants.ok_or_else(missing)?,
            surface: surface.ok_or_else(missing)?,
            depth: depth.ok_or_else(missing)?,
            size,
        })
    }

    /// Draw an eye's image.
    pub fn draw(&self, program: &Program, chain: &OpenSwapchain, image: u32, slice: u32, clip_from_room: Mat4, objects: &[Object]) {
        let (context, target) = (&program.card.context, program.card.target(chain, image, slice));
        let constants = [Some(self.constants.clone())];
        unsafe {
            context.ClearRenderTargetView(&target, &SKY);
            context.ClearDepthStencilView(&self.depth, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            context.OMSetRenderTargets(Some(&[Some(target)]), &self.depth);
            let area = D3D11_VIEWPORT { Width: self.size[0] as f32, Height: self.size[1] as f32, MaxDepth: 1.0, ..Default::default() };
            context.RSSetViewports(Some(&[area]));
            context.RSSetState(&self.surface);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.VSSetConstantBuffers(0, Some(&constants));
            context.PSSetConstantBuffers(0, Some(&constants));
            for object in objects {
                let values = ObjectConstants {
                    clip_from_room: clip_from_room.to_cols_array(),
                    room_from_object: object.placement.to_cols_array(),
                    color: object.color,
                };
                context.UpdateSubresource(&self.constants, 0, None, (&values as *const ObjectConstants).cast(), 0, 0);
                context.Draw(36, 0);
            }
            context.OMSetRenderTargets(None, None);
        }
    }
}
