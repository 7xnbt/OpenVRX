//! A small VR program with something to look at: a chequered floor, coloured
//! posts at different distances, and two cubes that move.  It draws with
//! Direct3D 11 like any other program.

use std::time::{Duration, Instant};

use glam::{Mat4, Quat, Vec3};
use openvrx_client::graphics::OpenSwapchain;
use openvrx_client::ClientError;
use openvrx_core::display::Eye;
use openvrx_ipc::shared::FrameSubmission;
use windows::core::{s, Error, Result, PCSTR};
use windows::Win32::Foundation::{E_FAIL, E_POINTER};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_SAMPLE_DESC};

use crate::common::{Program, RGBA8_SRGB, SECOND, WHOLE};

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

/// A box: a unit cube, placed and stretched.
struct Object {
    placement: Mat4,
    color: [f32; 4],
}

impl Object {
    fn new(size: Vec3, turned: Quat, at: Vec3, [r, g, b]: [f32; 3]) -> Self {
        Self { placement: Mat4::from_scale_rotation_translation(size, turned, at), color: [r, g, b, 0.0] }
    }
}

/// What is there after some seconds.
fn objects(seconds: f32) -> Vec<Object> {
    const COLORS: [[f32; 3]; 6] = [[0.9, 0.12, 0.08], [0.95, 0.5, 0.05], [0.9, 0.8, 0.12], [0.1, 0.6, 0.2], [0.1, 0.35, 0.9], [0.5, 0.15, 0.75]];
    let mut floor = Object::new(Vec3::new(40.0, 0.02, 40.0), Quat::IDENTITY, Vec3::new(0.0, -0.01, 0.0), [0.32, 0.42, 0.5]);
    floor.color[3] = 0.5;
    let mut objects = vec![floor];
    for i in 0..18 {
        let angle = i as f32 * std::f32::consts::TAU / 18.0;
        let far = 3.0 + (i % 3) as f32 * 2.5;
        let at = Vec3::new(angle.sin() * far, 0.6, -angle.cos() * far);
        objects.push(Object::new(Vec3::new(0.25, 1.2, 0.25), Quat::IDENTITY, at, COLORS[i % 6]));
    }
    let middle = Vec3::new(0.0, 1.45, -1.6);
    let turned = Quat::from_rotation_y(seconds) * Quat::from_rotation_x(0.6);
    objects.push(Object::new(Vec3::splat(0.35), turned, middle, COLORS[0]));
    let orbit = Vec3::new((seconds * 1.7).cos(), 0.25 * (seconds * 2.3).sin(), (seconds * 1.7).sin()) * 0.7;
    objects.push(Object::new(Vec3::splat(0.12), Quat::from_rotation_z(seconds * 2.0), middle + orbit, COLORS[2]));
    objects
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
struct Brush {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    surface: ID3D11RasterizerState,
    depth: ID3D11DepthStencilView,
    size: [u32; 2],
}

impl Brush {
    fn new(device: &ID3D11Device, size: [u32; 2]) -> Result<Self> {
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

    fn draw(&self, context: &ID3D11DeviceContext, target: ID3D11RenderTargetView, clip_from_room: Mat4, objects: &[Object]) {
        let constants = [Some(self.constants.clone())];
        unsafe {
            context.ClearRenderTargetView(&target, &[0.05, 0.07, 0.12, 1.0]);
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

/// Draw one frame after the other until `keep_going` says no or the runtime
/// asks the program to quit.  Returns when each ticket was issued.
pub fn run(program: &Program, keep_going: impl Fn() -> bool) -> std::result::Result<Vec<u64>, ClientError> {
    let views = program.views();
    let chain: OpenSwapchain = program.open(views.swapchain(RGBA8_SRGB));
    let brush = Brush::new(&program.device, views.render_size).expect("shaders and buffers");
    let (start, mut issued) = (Instant::now(), Vec::new());
    while keep_going() && !program.session.should_quit() {
        let ticket = program.session.wait_frame(2 * SECOND)?;
        program.session.begin_frame(ticket.index);
        issued.push(ticket.issued_ns);
        let mut submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, ..Default::default() };
        if ticket.should_render != 0 {
            let head = program.head(&ticket);
            let objects = objects(start.elapsed().as_secs_f32());
            let image = chain.swapchain.next_image(Duration::from_secs(2))?;
            for eye in Eye::BOTH {
                let clip_from_room = views.fov[eye.index()].projection(0.05, 100.0) * views.eye_pose(eye, &head).matrix().inverse();
                brush.draw(&program.context, program.target(&chain, image, eye.index() as u32), clip_from_room, &objects);
            }
            submission.fence_value = program.session.signal(&program.graphics)?;
            let images = [chain.swapchain.image_ref(image, 0), chain.swapchain.image_ref(image, 1)];
            submission.push(views.projection_layer(images, [WHOLE; 2], &head, 0));
        }
        program.session.submit(submission);
    }
    Ok(issued)
}
