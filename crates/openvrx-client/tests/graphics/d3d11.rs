//! A Direct3D 11 program.

use std::ffi::c_void;

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::GraphicsDevice;
use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_ipc::formats;
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11InfoQueue, ID3D11Texture2D, D3D11_BIND_DEPTH_STENCIL, D3D11_BIND_RENDER_TARGET, D3D11_CLEAR_DEPTH,
    D3D11_DEPTH_STENCIL_VIEW_DESC, D3D11_DEPTH_STENCIL_VIEW_DESC_0, D3D11_DSV_DIMENSION_TEXTURE2DARRAY, D3D11_RENDER_TARGET_VIEW_DESC,
    D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_RTV_DIMENSION_TEXTURE2DMSARRAY, D3D11_SUBRESOURCE_DATA,
    D3D11_TEX2DMS_ARRAY_RTV, D3D11_TEX2D_ARRAY_DSV, D3D11_TEX2D_ARRAY_RTV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::checks::{self, Own, Program, Shape, Target};
use crate::pixels::Colour;
use crate::{messages, on_both_adapters, skipped};

struct D3d11 {
    gpu: Gpu,
    graphics: Direct3D11,
    messages: Option<ID3D11InfoQueue>,
}

impl D3d11 {
    fn new(adapter: AdapterChoice) -> Self {
        let gpu = Gpu::new(adapter, true).expect("a device");
        let graphics = Direct3D11::new(&gpu.device.cast::<ID3D11Device>().unwrap()).expect("a usable device");
        let messages = gpu.device.cast().ok();
        if messages.is_none() {
            skipped("the messages of the Direct3D 11 debug layer, which isn't installed");
        }
        Self { gpu, graphics, messages }
    }
}

impl Program for D3d11 {
    fn graphics(&self) -> &dyn GraphicsDevice {
        &self.graphics
    }

    fn clear(&self, target: Target, colour: Colour) {
        let raw = target.image as *mut c_void;
        unsafe {
            let texture = ID3D11Texture2D::from_raw_borrowed(&raw).expect("a texture");
            if formats::find(target.format).unwrap().depth {
                let desc = D3D11_DEPTH_STENCIL_VIEW_DESC {
                    Format: DXGI_FORMAT(target.format as i32),
                    ViewDimension: D3D11_DSV_DIMENSION_TEXTURE2DARRAY,
                    Flags: 0,
                    Anonymous: D3D11_DEPTH_STENCIL_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_DSV { MipSlice: target.mip, FirstArraySlice: target.slice, ArraySize: 1 },
                    },
                };
                let mut view = None;
                self.gpu.device.CreateDepthStencilView(texture, Some(&desc), Some(&mut view)).expect("a view");
                self.gpu.context.ClearDepthStencilView(&view.unwrap(), D3D11_CLEAR_DEPTH.0, colour[0], 0);
            } else {
                let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                    Format: DXGI_FORMAT(target.format as i32),
                    ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_RTV { MipSlice: target.mip, FirstArraySlice: target.slice, ArraySize: 1 },
                    },
                };
                let mut view = None;
                self.gpu.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)).expect("a view");
                self.gpu.context.ClearRenderTargetView(&view.unwrap(), &colour);
            }
        }
    }

    /// Textures with several slices are typeless, as many games make them.
    fn own_texture(&self, shape: &Shape) -> Option<Own> {
        let format = formats::find(shape.format).unwrap();
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: shape.width,
            Height: shape.height,
            MipLevels: 1,
            ArraySize: shape.slices,
            Format: DXGI_FORMAT(if shape.slices > 1 { format.texture } else { shape.format } as i32),
            SampleDesc: DXGI_SAMPLE_DESC { Count: shape.samples, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        unsafe {
            let levels = self.gpu.device.CheckMultisampleQualityLevels(DXGI_FORMAT(shape.format as i32), shape.samples).unwrap_or(0);
            if shape.samples > 1 && levels == 0 {
                return None;
            }
            if format.depth {
                // Nothing clears a part of a depth texture, so it begins
                // with its content.
                desc.BindFlags = D3D11_BIND_DEPTH_STENCIL.0 as u32;
                if shape.samples > 1 {
                    self.gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)).expect("a texture");
                } else {
                    let rows: Vec<Vec<u8>> = (0..shape.slices).map(|slice| depth_rows(shape, slice)).collect();
                    let pitch = shape.width * format.bytes;
                    let data: Vec<_> = rows
                        .iter()
                        .map(|rows| D3D11_SUBRESOURCE_DATA { pSysMem: rows.as_ptr().cast(), SysMemPitch: pitch, SysMemSlicePitch: 0 })
                        .collect();
                    self.gpu.device.CreateTexture2D(&desc, Some(data.as_ptr()), Some(&mut texture)).expect("a texture");
                }
            } else {
                self.gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)).expect("a texture");
                let texture = texture.as_ref().unwrap();
                for slice in 0..shape.slices {
                    let array = D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 };
                    let samples = D3D11_TEX2DMS_ARRAY_RTV { FirstArraySlice: slice, ArraySize: 1 };
                    let (dimension, part) = if shape.samples > 1 {
                        (D3D11_RTV_DIMENSION_TEXTURE2DMSARRAY, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2DMSArray: samples })
                    } else {
                        (D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: array })
                    };
                    let desc = D3D11_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(shape.format as i32), ViewDimension: dimension, Anonymous: part };
                    let mut view = None;
                    self.gpu.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)).expect("a view");
                    let view = view.unwrap();
                    for (colour, [left, top, width, height]) in shape.quarters(slice) {
                        let [left, top, right, bottom] = [left, top, left + width, top + height].map(|v| v as i32);
                        self.gpu.context.ClearView(&view, &colour, Some(&[RECT { left, top, right, bottom }]));
                    }
                }
            }
        }
        let texture = texture.unwrap();
        Some(Own { texture: texture.as_raw(), _keep: Box::new(texture) })
    }

    fn complaints(&self) -> Vec<String> {
        self.messages.as_ref().map(messages::of_direct3d11).unwrap_or_default()
    }
}

/// The bytes of one slice of a depth texture.
fn depth_rows(shape: &Shape, slice: u32) -> Vec<u8> {
    let quarters = shape.quarters(slice);
    let mut bytes = Vec::new();
    for (x, y) in (0..shape.height).flat_map(|y| (0..shape.width).map(move |x| (x, y))) {
        let depth = quarters[(x / (shape.width / 2) + 2 * (y / (shape.height / 2))) as usize].0[0];
        match shape.format {
            formats::D16 => bytes.extend(((depth * 65535.0).round() as u16).to_le_bytes()),
            _ => bytes.extend(depth.to_le_bytes()),
        }
    }
    bytes
}

#[test]
fn both_eyes_arrive() {
    on_both_adapters("d3d11.eyes", |stage, adapter| checks::both_eyes_arrive(stage, &D3d11::new(adapter)));
}

#[test]
fn every_format_arrives() {
    on_both_adapters("d3d11.formats", |stage, adapter| checks::every_format_arrives(stage, &D3d11::new(adapter)));
}

#[test]
fn copies_arrive() {
    let all = formats::FORMATS.map(|f| f.format);
    on_both_adapters("d3d11.copies", |stage, adapter| {
        assert!(checks::copies_arrive(stage, &D3d11::new(adapter), &all) > 50);
    });
}

#[test]
fn hundreds_of_frames_arrive() {
    on_both_adapters("d3d11.frames", |stage, adapter| checks::hundreds_of_frames_arrive(stage, &D3d11::new(adapter), formats::RGBA8_SRGB));
}
