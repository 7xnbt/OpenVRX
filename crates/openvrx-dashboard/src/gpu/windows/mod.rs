//! With Direct3D 11.

mod canvas;
mod painter;
mod shaders;

#[cfg(test)]
pub use canvas::testing;
pub use canvas::{Canvas, Target};
pub use painter::Painter;

use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RasterizerState,
    ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER, D3D11_BLEND,
    D3D11_BLEND_DESC, D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_INV_SRC_COLOR, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BLEND_ZERO, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_REMOVED};

use super::Adapter;

/// Direct3D failed.
#[derive(Debug, Clone, thiserror::Error)]
#[error("Direct3D can't {what}: {source}")]
pub struct GpuError {
    /// What was to be done.
    pub what: &'static str,
    /// Direct3D's answer.
    pub source: windows::core::Error,
}

impl GpuError {
    /// The device is gone.
    pub(crate) fn lost() -> Self {
        Self { what: "go on", source: DXGI_ERROR_DEVICE_REMOVED.into() }
    }
}

/// Name what was to be done in an error.
pub(crate) fn cannot(what: &'static str) -> impl Fn(windows::core::Error) -> GpuError {
    move |source| GpuError { what, source }
}

/// What a call that succeeded made; it never is missing, but the bindings
/// can't know.
pub(crate) fn made<T>(object: Option<T>, what: &'static str) -> Result<T, GpuError> {
    object.ok_or_else(|| GpuError { what, source: windows::Win32::Foundation::E_POINTER.into() })
}

/// How what is drawn is combined with what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blend {
    /// It replaces it.
    Replace,
    /// It covers it, by as much as its alpha says; its colours contain alpha
    /// already.
    Over,
    /// It inverts it where it is white.
    Invert,
}

/// A device with everything that painting needs.  Used by one thread.
pub struct Gpu {
    /// The device.
    pub device: ID3D11Device,
    /// Its immediate context.
    pub context: ID3D11DeviceContext,
    luid: u64,
    blends: [ID3D11BlendState; 3],
    rasterizer: ID3D11RasterizerState,
    linear: ID3D11SamplerState,
    full: ID3D11VertexShader,
    placed: ID3D11VertexShader,
    to_linear: ID3D11PixelShader,
    copy: ID3D11PixelShader,
    place: ID3D11Buffer,
}

/// LUID as one number, as the runtime passes it around.
fn luid_number(luid: LUID) -> u64 {
    (luid.HighPart as u32 as u64) << 32 | u64::from(luid.LowPart)
}

fn find_adapter(choice: Adapter) -> windows::core::Result<IDXGIAdapter1> {
    // SAFETY: plain COM calls whose results are checked.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        match choice {
            Adapter::Software => factory.EnumWarpAdapter(),
            Adapter::Luid(luid) => factory.EnumAdapterByLuid(LUID { LowPart: luid as u32, HighPart: (luid >> 32) as i32 }).or_else(|error| {
                // Windows doesn't always find the software renderer by its
                // number.
                let software: IDXGIAdapter1 = factory.EnumWarpAdapter()?;
                let same = software.GetDesc1().is_ok_and(|d| luid_number(d.AdapterLuid) == luid);
                if same {
                    Ok(software)
                } else {
                    Err(error)
                }
            }),
        }
    }
}

/// Create a plain device on an adapter.
pub(crate) fn create_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext), GpuError> {
    let (mut device, mut context) = (None, None);
    let result = {
        // SAFETY: the out-pointers live for the call.
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
    };
    result.map_err(cannot("use the headset's graphics card"))?;
    Ok((made(device, "make a device")?, made(context, "make a device")?))
}

impl Gpu {
    /// Create a device.
    pub fn new(adapter: Adapter) -> Result<Self, GpuError> {
        let adapter = find_adapter(adapter).map_err(cannot("find the headset's graphics card"))?;
        let (device, context) = create_device(&adapter)?;
        // SAFETY: plain COM call.
        let luid = unsafe { adapter.GetDesc1() }.map(|d| luid_number(d.AdapterLuid)).map_err(cannot("describe the graphics card"))?;
        let blend = |source: D3D11_BLEND, target: D3D11_BLEND, alpha: D3D11_BLEND| blend_state(&device, source, target, alpha);
        Ok(Self {
            blends: [
                blend(D3D11_BLEND_ONE, D3D11_BLEND_ZERO, D3D11_BLEND_ZERO)?,
                blend(D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA)?,
                blend(D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR, D3D11_BLEND_ONE)?,
            ],
            rasterizer: rasterizer(&device)?,
            linear: sampler(&device)?,
            full: shaders::vertex(&device, "full_vertex")?.0,
            placed: shaders::vertex(&device, "placed_vertex")?.0,
            to_linear: shaders::pixel(&device, "to_linear_pixel")?,
            copy: shaders::pixel(&device, "copy_pixel")?,
            place: constant_buffer(&device, std::mem::size_of::<[[f32; 4]; 4]>() as u32)?,
            device,
            context,
            luid,
        })
    }

    /// LUID of its adapter.
    pub fn luid(&self) -> u64 {
        self.luid
    }

    /// False once the device is gone: the driver was updated or crashed, or
    /// the card was removed.  Everything made with it is useless then.
    pub fn is_alive(&self) -> bool {
        // SAFETY: plain COM call.
        unsafe { self.device.GetDeviceRemovedReason() }.is_ok()
    }

    /// Whether `error` means that the device is gone.
    pub fn is_lost(error: &GpuError) -> bool {
        error.source.code() == DXGI_ERROR_DEVICE_REMOVED
    }

    /// Prepare drawing into a whole target.
    pub(crate) fn begin(&self, target: &ID3D11RenderTargetView, width: u32, height: u32, blend: Blend) {
        let viewport = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: width as f32, Height: height as f32, MinDepth: 0.0, MaxDepth: 1.0 };
        let everything = windows::Win32::Foundation::RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 };
        // SAFETY: plain COM calls with objects of this device.
        unsafe {
            // The target may be bound as a texture from the last pass.
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            self.context.OMSetBlendState(&self.blends[blend as usize], None, u32::MAX);
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.RSSetScissorRects(Some(&[everything]));
            self.context.RSSetState(&self.rasterizer);
            self.context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.PSSetSamplers(0, Some(&[Some(self.linear.clone())]));
        }
    }

    /// Draw a texture over the whole target.
    fn draw_full(&self, texture: &ID3D11ShaderResourceView, shader: &ID3D11PixelShader) {
        // SAFETY: plain COM calls with objects of this device; three
        // vertices that the shader makes up cover the target.
        unsafe {
            self.context.IASetInputLayout(None);
            self.context.VSSetShader(&self.full, None);
            self.context.PSSetShader(shader, None);
            self.context.PSSetShaderResources(0, Some(&[Some(texture.clone())]));
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None]));
        }
    }

    /// Draw a texture into a part of the target that was set with
    /// [`Gpu::begin`].  `corners` are where the texture's upper left, upper
    /// right, lower left and lower right corners go, in 0..1 from the upper
    /// left of the target.
    pub(crate) fn draw_placed(&self, texture: &ID3D11ShaderResourceView, corners: [[f32; 2]; 4]) {
        let data = corners.map(|[x, y]| [2.0 * x - 1.0, 1.0 - 2.0 * y, 0.0, 1.0]);
        // SAFETY: as above; the buffer has the size of `data`.
        unsafe {
            self.context.UpdateSubresource(&self.place, 0, None, data.as_ptr().cast(), 0, 0);
            self.context.IASetInputLayout(None);
            self.context.VSSetShader(&self.placed, None);
            self.context.VSSetConstantBuffers(0, Some(&[Some(self.place.clone())]));
            self.context.PSSetShader(&self.copy, None);
            self.context.PSSetShaderResources(0, Some(&[Some(texture.clone())]));
            self.context.Draw(6, 0);
            self.context.PSSetShaderResources(0, Some(&[None]));
        }
    }

    /// Convert a finished canvas into a shared texture, with all its mip
    /// levels.
    pub fn publish(&self, canvas: &Canvas, target: &Target) {
        let mut source = canvas.view();
        let mut shader = &self.to_linear;
        for level in target.levels() {
            self.begin(&level.target, level.width, level.height, Blend::Replace);
            self.draw_full(source, shader);
            // From here on each level is half of the one before; reading and
            // writing go through sRGB views, so light is averaged.
            source = &level.view;
            shader = &self.copy;
        }
    }

    /// Put a picture into each level of a texture, the largest one first: four
    /// bytes per pixel, as the texture stores them.
    pub(crate) fn fill(&self, target: &Target, levels: &[Vec<u8>]) -> Result<(), GpuError> {
        for (index, (level, bytes)) in target.levels().iter().zip(levels).enumerate() {
            debug_assert_eq!(bytes.len() as u32, level.width * level.height * 4);
            // SAFETY: plain COM calls; there are four bytes for each pixel
            // of the level.
            unsafe {
                let texture = level.view.GetResource().map_err(cannot("find a texture"))?;
                self.context.UpdateSubresource(&texture, index as u32, None, bytes.as_ptr().cast(), level.width * 4, 0);
            }
        }
        Ok(())
    }
}

/// A constant buffer of `size` bytes.
pub(crate) fn constant_buffer(device: &ID3D11Device, size: u32) -> Result<ID3D11Buffer, GpuError> {
    let desc =
        D3D11_BUFFER_DESC { ByteWidth: size, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
    let mut buffer = None;
    // SAFETY: the description and the out-pointer live for the call.
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer)) }.map_err(cannot("make a buffer"))?;
    made(buffer, "make a buffer")
}

fn blend_state(device: &ID3D11Device, source: D3D11_BLEND, target: D3D11_BLEND, target_alpha: D3D11_BLEND) -> Result<ID3D11BlendState, GpuError> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: source,
        DestBlend: target,
        BlendOp: D3D11_BLEND_OP_ADD,
        // What inverts leaves alpha as it is.
        SrcBlendAlpha: if target_alpha == D3D11_BLEND_ONE { D3D11_BLEND_ZERO } else { D3D11_BLEND_ONE },
        DestBlendAlpha: target_alpha,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut state = None;
    // SAFETY: the description and the out-pointer live for the call.
    unsafe { device.CreateBlendState(&desc, Some(&mut state)) }.map_err(cannot("set up blending"))?;
    made(state, "set up blending")
}

fn rasterizer(device: &ID3D11Device) -> Result<ID3D11RasterizerState, GpuError> {
    let desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), ..Default::default() };
    let mut state = None;
    // SAFETY: the description and the out-pointer live for the call.
    unsafe { device.CreateRasterizerState(&desc, Some(&mut state)) }.map_err(cannot("set up drawing"))?;
    made(state, "set up drawing")
}

fn sampler(device: &ID3D11Device) -> Result<ID3D11SamplerState, GpuError> {
    let desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    let mut state = None;
    // SAFETY: the description and the out-pointer live for the call.
    unsafe { device.CreateSamplerState(&desc, Some(&mut state)) }.map_err(cannot("set up texture filtering"))?;
    made(state, "set up texture filtering")
}
