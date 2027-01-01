//! The tools with Direct3D 11.

use std::mem::size_of;

use windows::core::{Error, Result};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, D3D_SRV_DIMENSION_TEXTURE2DARRAY};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32_UINT,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};

use super::super::shaders::{Compiled, Program};
use super::{Depth, Edges, Layout, Level, Mix, TextureRequest, MOST_CONSTANTS, PIXEL_PROGRAMS, VERTEX_PROGRAMS};
use crate::gpu::Gpu;

/// What a "successful" call that returned nothing becomes.
pub fn missing() -> Error {
    Error::from(E_POINTER)
}

/// Vertex and index buffer of a mesh.
#[derive(Clone)]
pub struct Mesh {
    vertices: ID3D11Buffer,
    indices: Option<ID3D11Buffer>,
    stride: u32,
    /// Number of indices, or of vertices without any.
    count: u32,
}

struct Vertexes {
    program: Program,
    layout: Layout,
    shader: ID3D11VertexShader,
    input: Option<ID3D11InputLayout>,
}

/// The tools.
pub struct Tools {
    /// The device.
    pub gpu: Gpu,
    vertex: Vec<Vertexes>,
    pixel: Vec<(Program, ID3D11PixelShader)>,
    eye: ID3D11Buffer,
    draw: ID3D11Buffer,
    grade: ID3D11Buffer,
    over: ID3D11BlendState,
    no_color: ID3D11BlendState,
    depth: [ID3D11DepthStencilState; 4],
    mark: ID3D11DepthStencilState,
    raster: ID3D11RasterizerState,
    smooth: ID3D11SamplerState,
    mipped: ID3D11SamplerState,
    around: ID3D11SamplerState,
    bordered: ID3D11SamplerState,
}

fn element(name: windows::core::PCSTR, index: u32, floats: u32, offset: u32) -> D3D11_INPUT_ELEMENT_DESC {
    D3D11_INPUT_ELEMENT_DESC {
        SemanticName: name,
        SemanticIndex: index,
        Format: if floats == 2 { DXGI_FORMAT_R32G32_FLOAT } else { DXGI_FORMAT_R32G32B32_FLOAT },
        InputSlot: 0,
        AlignedByteOffset: offset,
        InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
        InstanceDataStepRate: 0,
    }
}

impl Layout {
    fn elements(self) -> Vec<D3D11_INPUT_ELEMENT_DESC> {
        use windows::core::s;
        match self {
            Layout::None => Vec::new(),
            Layout::Boundary => vec![element(s!("POSITION"), 0, 2, 0), element(s!("TEXCOORD"), 0, 2, 8), element(s!("TEXCOORD"), 1, 2, 16)],
            Layout::Model => vec![
                element(s!("POSITION"), 0, 3, 0),
                element(s!("NORMAL"), 0, 3, 12),
                element(s!("TEXCOORD"), 0, 2, 24),
                element(s!("COLOR"), 0, 3, 32),
            ],
            Layout::Lens => vec![
                element(s!("POSITION"), 0, 2, 0),
                element(s!("TEXCOORD"), 0, 2, 8),
                element(s!("TEXCOORD"), 1, 2, 16),
                element(s!("TEXCOORD"), 2, 2, 24),
            ],
            Layout::Hidden => vec![element(s!("POSITION"), 0, 2, 0)],
        }
    }
}

impl Tools {
    /// Make everything on a device.
    pub fn new(gpu: &Gpu, shaders: &Compiled) -> Result<Self> {
        let device = &gpu.device;
        // SAFETY: plain COM calls with descriptions that live as long as the
        // call; every result is checked.
        unsafe {
            let mut vertex = Vec::new();
            for (program, layout) in VERTEX_PROGRAMS {
                let code = shaders.code(program);
                let mut shader = None;
                device.CreateVertexShader(code, None, Some(&mut shader))?;
                let elements = layout.elements();
                let mut input = None;
                if !elements.is_empty() {
                    device.CreateInputLayout(&elements, code, Some(&mut input))?;
                }
                vertex.push(Vertexes { program, layout, shader: shader.ok_or_else(missing)?, input });
            }
            let mut pixel = Vec::new();
            for program in PIXEL_PROGRAMS {
                let mut shader = None;
                device.CreatePixelShader(shaders.code(program), None, Some(&mut shader))?;
                pixel.push((program, shader.ok_or_else(missing)?));
            }
            let blend = |write: bool| {
                let mut desc = D3D11_BLEND_DESC::default();
                let all = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
                desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: write.into(),
                    SrcBlend: D3D11_BLEND_ONE,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: if write { all } else { 0 },
                };
                let mut state = None;
                device.CreateBlendState(&desc, Some(&mut state))?;
                state.ok_or_else(missing)
            };
            let depth = |test: Option<D3D11_COMPARISON_FUNC>, stencil: bool, marks: bool| {
                let face = D3D11_DEPTH_STENCILOP_DESC {
                    StencilFailOp: D3D11_STENCIL_OP_KEEP,
                    StencilDepthFailOp: D3D11_STENCIL_OP_KEEP,
                    StencilPassOp: if marks { D3D11_STENCIL_OP_REPLACE } else { D3D11_STENCIL_OP_KEEP },
                    StencilFunc: if marks { D3D11_COMPARISON_ALWAYS } else { D3D11_COMPARISON_EQUAL },
                };
                let desc = D3D11_DEPTH_STENCIL_DESC {
                    DepthEnable: test.is_some().into(),
                    DepthWriteMask: if test.is_some() { D3D11_DEPTH_WRITE_MASK_ALL } else { D3D11_DEPTH_WRITE_MASK_ZERO },
                    DepthFunc: test.unwrap_or(D3D11_COMPARISON_ALWAYS),
                    StencilEnable: stencil.into(),
                    StencilReadMask: 0xFF,
                    StencilWriteMask: if marks { 0xFF } else { 0 },
                    FrontFace: face,
                    BackFace: face,
                };
                let mut state = None;
                device.CreateDepthStencilState(&desc, Some(&mut state))?;
                state.ok_or_else(missing)
            };
            let sampler = |filter: D3D11_FILTER, across: D3D11_TEXTURE_ADDRESS_MODE, down: D3D11_TEXTURE_ADDRESS_MODE| {
                let desc = D3D11_SAMPLER_DESC {
                    Filter: filter,
                    AddressU: across,
                    AddressV: down,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MipLODBias: 0.0,
                    MaxAnisotropy: 8,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    BorderColor: [0.0, 0.0, 0.0, 1.0],
                    MinLOD: 0.0,
                    MaxLOD: f32::MAX,
                };
                let mut state = None;
                device.CreateSamplerState(&desc, Some(&mut state))?;
                state.ok_or_else(missing)
            };
            let raster = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                // Panels can be seen from both sides, and not every render
                // model has its triangles the right way round.
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                MultisampleEnable: true.into(),
                ..Default::default()
            };
            let mut raster_state = None;
            device.CreateRasterizerState(&raster, Some(&mut raster_state))?;
            let (clamp, wrap, border) = (D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE_ADDRESS_WRAP, D3D11_TEXTURE_ADDRESS_BORDER);
            Ok(Self {
                vertex,
                pixel,
                eye: constants(gpu)?,
                draw: constants(gpu)?,
                grade: constants(gpu)?,
                over: blend(true)?,
                no_color: blend(false)?,
                depth: [
                    depth(None, false, false)?,
                    depth(None, true, false)?,
                    depth(Some(D3D11_COMPARISON_ALWAYS), true, false)?,
                    depth(Some(D3D11_COMPARISON_LESS_EQUAL), true, false)?,
                ],
                mark: depth(None, true, true)?,
                raster: raster_state.ok_or_else(missing)?,
                smooth: sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, clamp, clamp)?,
                mipped: sampler(D3D11_FILTER_ANISOTROPIC, clamp, clamp)?,
                around: sampler(D3D11_FILTER_ANISOTROPIC, wrap, clamp)?,
                bordered: sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, border, border)?,
                gpu: gpu.clone(),
            })
        }
    }

    /// Set what stays the same for a whole frame.  Others may have used the
    /// context in between.
    pub fn begin(&self) {
        // SAFETY: plain COM calls on the immediate context, which belongs to
        // the calling thread.
        unsafe {
            let context = &self.gpu.context;
            context.ClearState();
            context.RSSetState(&self.raster);
            let buffers = [Some(self.eye.clone()), Some(self.draw.clone())];
            context.VSSetConstantBuffers(0, Some(&buffers));
            context.PSSetConstantBuffers(0, Some(&buffers));
            context.PSSetConstantBuffers(2, Some(&[Some(self.grade.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.smooth.clone()), Some(self.mipped.clone())]));
        }
    }

    /// Set the constants of the eye that is drawn.
    pub fn eye<T: Copy>(&self, constants: &T) -> Result<()> {
        self.fill(&self.eye, constants)
    }

    /// Set the constants of the next draw call.
    pub fn constants<T: Copy>(&self, constants: &T) -> Result<()> {
        self.fill(&self.draw, constants)
    }

    /// Set the colours for programs that show a picture in those of the user.
    pub fn grade<T: Copy>(&self, constants: &T) -> Result<()> {
        self.fill(&self.grade, constants)
    }

    fn fill<T: Copy>(&self, buffer: &ID3D11Buffer, value: &T) -> Result<()> {
        const { assert!(size_of::<T>() <= MOST_CONSTANTS && size_of::<T>() % 16 == 0) };
        // SAFETY: the mapped memory has room for `MOST_CONSTANTS` bytes, and
        // `T` is plain numbers (it is only used with the structs of this
        // module's neighbours).
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.gpu.context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping((value as *const T).cast::<u8>(), mapped.pData.cast::<u8>(), size_of::<T>());
            self.gpu.context.Unmap(buffer, 0);
        }
        Ok(())
    }

    /// Choose the programs of the next draw calls.
    pub fn programs(&self, vertex: Program, pixel: Program, mix: Mix, depth: Depth) {
        // SAFETY: as in `begin`.
        unsafe {
            let context = &self.gpu.context;
            self.vertex_program(vertex);
            context.PSSetShader(self.pixel.iter().find(|(p, _)| *p == pixel).map(|(_, shader)| shader), None);
            context.OMSetBlendState(if mix == Mix::Over { Some(&self.over) } else { None }, None, u32::MAX);
            context.OMSetDepthStencilState(&self.depth[depth as usize], 0);
        }
    }

    fn vertex_program(&self, program: Program) {
        let found = self.vertex.iter().find(|v| v.program == program);
        // SAFETY: as in `begin`.
        unsafe {
            let context = &self.gpu.context;
            context.VSSetShader(found.map(|v| &v.shader), None);
            context.IASetInputLayout(found.and_then(|v| v.input.as_ref()));
            let strip = found.is_some_and(|v| v.layout == Layout::None);
            context.IASetPrimitiveTopology(if strip { D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP } else { D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST });
        }
    }

    /// Mark the part of the target no lens shows: nothing but
    /// [`Depth::Ignored`] draws there afterwards.
    pub fn mark_hidden(&self, mesh: &Mesh) {
        // SAFETY: as in `begin`.
        unsafe {
            let context = &self.gpu.context;
            self.vertex_program(Program::HiddenVs);
            context.PSSetShader(None::<&ID3D11PixelShader>, None);
            context.OMSetBlendState(&self.no_color, None, u32::MAX);
            context.OMSetDepthStencilState(&self.mark, 1);
            self.mesh(mesh);
        }
    }

    /// Choose the image the next draw call shows.
    pub fn image(&self, image: &ID3D11ShaderResourceView) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.PSSetShaderResources(0, Some(&[Some(image.clone())])) };
    }

    /// Choose three images, or none, so that they can be drawn to.
    pub fn images(&self, images: [Option<&ID3D11ShaderResourceView>; 3]) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.PSSetShaderResources(0, Some(&images.map(|image| image.cloned()))) };
    }

    /// Choose one more image beside those of [`Self::images`], or none.
    pub fn fourth_image(&self, image: Option<&ID3D11ShaderResourceView>) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.PSSetShaderResources(3, Some(&[image.cloned()])) };
    }

    /// Choose where the image that [`Self::image`] shows has moved from.
    pub fn shift(&self, shift: Option<&ID3D11ShaderResourceView>) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.PSSetShaderResources(1, Some(&[shift.cloned()])) };
    }

    /// Choose the second and the third image for vertex programs, or none.
    pub fn vertex_images(&self, images: [Option<&ID3D11ShaderResourceView>; 2]) {
        // SAFETY: as in `begin`.
        unsafe {
            self.gpu.context.VSSetShaderResources(1, Some(&images.map(|image| image.cloned())));
            self.gpu.context.VSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
        }
    }

    /// Stop reading images, so that they can be drawn to.
    pub fn no_image(&self) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.PSSetShaderResources(0, Some(&[None])) };
    }

    /// What is beyond the edges of the images from now on.
    pub fn beyond(&self, edges: Edges) {
        let sampler = match edges {
            Edges::Repeat => &self.around,
            Edges::Black => &self.bordered,
            Edges::Same => &self.smooth,
        };
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.PSSetSamplers(0, Some(&[Some(sampler.clone())])) };
    }

    /// Draw vertices that the vertex program makes up.
    pub fn draw(&self, count: u32) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.Draw(count, 0) };
    }

    /// The same for several strips.
    pub fn draw_rows(&self, count: u32, rows: u32) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.DrawInstanced(count, rows, 0, 0) };
    }

    /// Draw a mesh.
    pub fn mesh(&self, mesh: &Mesh) {
        // SAFETY: as in `begin`; the buffers are read within their bounds, or
        // as zeros beyond them.
        unsafe {
            let context = &self.gpu.context;
            context.IASetVertexBuffers(0, 1, Some(&Some(mesh.vertices.clone())), Some(&mesh.stride), Some(&0));
            match &mesh.indices {
                Some(indices) => {
                    context.IASetIndexBuffer(indices, DXGI_FORMAT_R32_UINT, 0);
                    context.DrawIndexed(mesh.count, 0, 0);
                }
                None => context.Draw(mesh.count, 0),
            }
        }
    }

    /// Draw to a target from now on, all of it or the rectangle x, y, width,
    /// height.
    pub fn target(&self, color: Option<&ID3D11RenderTargetView>, depth: Option<&ID3D11DepthStencilView>, area: [f32; 4]) {
        // SAFETY: as in `begin`.
        unsafe {
            let context = &self.gpu.context;
            context.OMSetRenderTargets(Some(&[color.cloned()]), depth);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: area[0],
                TopLeftY: area[1],
                Width: area[2],
                Height: area[3],
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
        }
    }

    /// Draw nowhere, so that what was drawn can be read.
    pub fn no_target(&self) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.OMSetRenderTargets(None, None) };
    }

    /// Fill a target with a colour in linear light.
    pub fn clear(&self, color: &ID3D11RenderTargetView, value: [f32; 4]) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.ClearRenderTargetView(color, &value) };
    }

    /// Forget distances and marks.
    pub fn clear_depth(&self, depth: &ID3D11DepthStencilView) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.ClearDepthStencilView(depth, D3D11_CLEAR_DEPTH.0 | D3D11_CLEAR_STENCIL.0, 1.0, 0) };
    }

    /// Make one sample per pixel of several.  Both textures have the same size
    /// and [`RGBA8_IMAGE`](crate::renderer::backend::RGBA8_IMAGE) as their format.
    pub fn resolve(&self, from: &ID3D11Texture2D, into: &ID3D11Texture2D) {
        // SAFETY: as in `begin`.
        unsafe { self.gpu.context.ResolveSubresource(into, 0, from, 0, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) };
    }
}

fn constants(gpu: &Gpu) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: MOST_CONSTANTS as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buffer = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateBuffer(&desc, None, Some(&mut buffer))? };
    buffer.ok_or_else(missing)
}

fn buffer<T: Copy>(gpu: &Gpu, data: &[T], bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let bytes = u32::try_from(std::mem::size_of_val(data)).map_err(|_| missing())?;
    let desc = D3D11_BUFFER_DESC { ByteWidth: bytes, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: bind.0 as u32, ..Default::default() };
    let initial = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), SysMemPitch: 0, SysMemSlicePitch: 0 };
    let mut buffer = None;
    // SAFETY: `data` is valid for `bytes` bytes; the result is checked.
    unsafe { gpu.device.CreateBuffer(&desc, Some(&initial), Some(&mut buffer))? };
    buffer.ok_or_else(missing)
}

impl Mesh {
    /// Put a mesh on the graphics card.  `None` when it is empty.  May be
    /// called from any thread.
    pub fn new<T: Copy>(gpu: &Gpu, vertices: &[T], indices: Option<&[u32]>) -> Result<Option<Self>> {
        if vertices.is_empty() || indices.is_some_and(<[u32]>::is_empty) {
            return Ok(None);
        }
        Ok(Some(Self {
            vertices: buffer(gpu, vertices, D3D11_BIND_VERTEX_BUFFER)?,
            indices: indices.map(|i| buffer(gpu, i, D3D11_BIND_INDEX_BUFFER)).transpose()?,
            stride: size_of::<T>() as u32,
            count: indices.map_or(vertices.len(), <[u32]>::len) as u32,
        }))
    }
}

/// Allocate a texture of the compositor's own.
pub fn texture(gpu: &Gpu, request: TextureRequest) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: request.size[0],
        Height: request.size[1],
        MipLevels: 1,
        ArraySize: 1,
        Format: request.format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: request.samples, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: request.bind as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    texture.ok_or_else(missing)
}

/// A texture that is only looked at, with all its levels, the largest first.  May
/// be called from any thread.
pub fn filled(gpu: &Gpu, format: DXGI_FORMAT, levels: &[Level<'_>]) -> Result<ID3D11Texture2D> {
    let Some(first) = levels.first().filter(|_| levels.iter().all(Level::is_whole)) else { return Err(missing()) };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: first.size[0],
        Height: first.size[1],
        MipLevels: levels.len() as u32,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let initial: Vec<D3D11_SUBRESOURCE_DATA> = levels
        .iter()
        .map(|level| D3D11_SUBRESOURCE_DATA { pSysMem: level.pixels.as_ptr().cast(), SysMemPitch: level.size[0] * 4, SysMemSlicePitch: 0 })
        .collect();
    let mut texture = None;
    // SAFETY: every level points to as many bytes as its size needs, which was
    // checked; the result is checked.
    unsafe { gpu.device.CreateTexture2D(&desc, Some(initial.as_ptr()), Some(&mut texture))? };
    texture.ok_or_else(missing)
}

/// A texture of one level that [`fill`] puts pixels into again and again.
pub fn fillable(gpu: &Gpu, format: DXGI_FORMAT, size: [u32; 2]) -> Result<ID3D11Texture2D> {
    texture(gpu, TextureRequest { size, format, samples: 1, bind: D3D11_BIND_SHADER_RESOURCE.0 })
}

/// Put pixels into all of a texture.  Only for the thread that draws.
pub fn fill(gpu: &Gpu, texture: &ID3D11Texture2D, level: Level<'_>) -> Result<()> {
    if !level.is_whole() {
        return Err(missing());
    }
    // SAFETY: the callers made the texture with this size, the pixels are as
    // many as that needs, and the context belongs to this thread.
    unsafe { gpu.context.UpdateSubresource(texture, 0, None, level.pixels.as_ptr().cast(), level.size[0] * 4, 0) };
    Ok(())
}

/// Copy all of a texture into another one of the same size and format.  Only for
/// the thread that draws.
pub fn copy_all(gpu: &Gpu, from: &ID3D11Texture2D, into: &ID3D11Texture2D) {
    // SAFETY: plain COM call on the context of this thread.
    unsafe { gpu.context.CopyResource(into, from) };
}

/// Distances and marks of a target.
pub fn depth(gpu: &Gpu, size: [u32; 2], samples: u32) -> Result<ID3D11DepthStencilView> {
    let texture = texture(gpu, TextureRequest { size, format: DXGI_FORMAT_D24_UNORM_S8_UINT, samples, bind: D3D11_BIND_DEPTH_STENCIL.0 })?;
    let mut view = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateDepthStencilView(&texture, None, Some(&mut view))? };
    view.ok_or_else(missing)
}

/// A view to draw to a texture through.
pub fn target_view(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT, samples: u32) -> Result<ID3D11RenderTargetView> {
    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: if samples > 1 { D3D11_RTV_DIMENSION_TEXTURE2DMS } else { D3D11_RTV_DIMENSION_TEXTURE2D },
        ..Default::default()
    };
    let mut view = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view))? };
    view.ok_or_else(missing)
}

/// A view to read one slice of a texture through, as an array of one.  Only
/// the first `mips` levels are visible.
pub fn slice_view(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT, slice: u32, mips: u32) -> Result<ID3D11ShaderResourceView> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D11_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: mips, FirstArraySlice: slice, ArraySize: 1 },
        },
    };
    let mut view = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view))? };
    view.ok_or_else(missing)
}

/// A view to read a texture of the compositor's own through.
pub fn plain_view(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
    use windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION_TEXTURE2D;
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: u32::MAX } },
    };
    let mut view = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view))? };
    view.ok_or_else(missing)
}
