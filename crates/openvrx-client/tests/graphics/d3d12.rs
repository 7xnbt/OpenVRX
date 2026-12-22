//! A Direct3D 12 program.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::OnceLock;

use openvrx_client::graphics::d3d12::Direct3D12;
use openvrx_client::graphics::{GraphicsDevice, Source};
use openvrx_compositor::gpu::luid_from_u64;
use openvrx_core::display::PixelRect;
use openvrx_ipc::formats;
use openvrx_ipc::session::SwapchainRequest;
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS};

use crate::checks::{self, Own, Program, Shape, Target};
use crate::pixels::{self, Colour};
use crate::stage::{Stage, PATIENCE};
use crate::{messages, on_both_adapters, skipped};

/// A list, its memory, and the value of the fence that frees both.
type Recorded = (u64, ID3D12CommandAllocator, ID3D12GraphicsCommandList);

struct D3d12 {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    value: Cell<u64>,
    lists: RefCell<VecDeque<Recorded>>,
    colour_views: ID3D12DescriptorHeap,
    depth_views: ID3D12DescriptorHeap,
    graphics: Direct3D12,
    messages: Option<ID3D12InfoQueue>,
}

/// Switch the debug layer on before there is any device.
fn watch() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        match D3D12GetDebugInterface(&mut debug) {
            Ok(()) => debug.unwrap().EnableDebugLayer(),
            Err(error) => skipped(&format!("the messages of the Direct3D 12 debug layer: {error}")),
        }
    });
}

fn transition(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

impl D3d12 {
    fn new(stage: &Stage) -> Self {
        watch();
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid_from_u64(stage.luid())).expect("the compositor's adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
            let device = device.unwrap();
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).expect("a queue");
            let heap = |kind| -> ID3D12DescriptorHeap {
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: 1, ..Default::default() }).expect("descriptors")
            };
            Self {
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence"),
                value: Cell::new(0),
                lists: RefCell::default(),
                colour_views: heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
                depth_views: heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV),
                graphics: Direct3D12::new(device.as_raw(), queue.as_raw()).expect("a usable device"),
                messages: device.cast().ok(),
                device,
                queue,
            }
        }
    }

    /// Have the GPU do something, without waiting for it.
    fn run(&self, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
        unsafe {
            let mut lists = self.lists.borrow_mut();
            let done = self.fence.GetCompletedValue();
            let (_, allocator, list) = match lists.front() {
                Some((value, _, _)) if *value <= done => {
                    let (value, allocator, list) = lists.pop_front().unwrap();
                    allocator.Reset().unwrap();
                    list.Reset(&allocator, None).unwrap();
                    (value, allocator, list)
                }
                _ => {
                    let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                    let list = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
                    (0, allocator, list)
                }
            };
            record(&list);
            list.Close().expect("a valid command list");
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.value.set(self.value.get() + 1);
            self.queue.Signal(&self.fence, self.value.get()).unwrap();
            lists.push_back((self.value.get(), allocator, list));
        }
    }

    fn view(&self, texture: &ID3D12Resource, format: u32, samples: u32, mip: u32, slice: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        unsafe {
            if formats::find(format).unwrap().depth {
                let handle = self.depth_views.GetCPUDescriptorHandleForHeapStart();
                let (dimension, part) = if samples > 1 {
                    let part = D3D12_TEX2DMS_ARRAY_DSV { FirstArraySlice: slice, ArraySize: 1 };
                    (D3D12_DSV_DIMENSION_TEXTURE2DMSARRAY, D3D12_DEPTH_STENCIL_VIEW_DESC_0 { Texture2DMSArray: part })
                } else {
                    let part = D3D12_TEX2D_ARRAY_DSV { MipSlice: mip, FirstArraySlice: slice, ArraySize: 1 };
                    (D3D12_DSV_DIMENSION_TEXTURE2DARRAY, D3D12_DEPTH_STENCIL_VIEW_DESC_0 { Texture2DArray: part })
                };
                let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: DXGI_FORMAT(format as i32),
                    ViewDimension: dimension,
                    Flags: D3D12_DSV_FLAG_NONE,
                    Anonymous: part,
                };
                self.device.CreateDepthStencilView(texture, Some(&desc), handle);
                handle
            } else {
                let handle = self.colour_views.GetCPUDescriptorHandleForHeapStart();
                let (dimension, part) = if samples > 1 {
                    let part = D3D12_TEX2DMS_ARRAY_RTV { FirstArraySlice: slice, ArraySize: 1 };
                    (D3D12_RTV_DIMENSION_TEXTURE2DMSARRAY, D3D12_RENDER_TARGET_VIEW_DESC_0 { Texture2DMSArray: part })
                } else {
                    let part = D3D12_TEX2D_ARRAY_RTV { MipSlice: mip, FirstArraySlice: slice, ArraySize: 1, PlaneSlice: 0 };
                    (D3D12_RTV_DIMENSION_TEXTURE2DARRAY, D3D12_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: part })
                };
                let desc = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(format as i32), ViewDimension: dimension, Anonymous: part };
                self.device.CreateRenderTargetView(texture, Some(&desc), handle);
                handle
            }
        }
    }
}

/// A texture of the program's own.
struct OwnTexture {
    _texture: ID3D12Resource,
    /// The program's fence, and its value after the last use.
    fence: ID3D12Fence,
    used_until: u64,
}

impl Drop for OwnTexture {
    /// The program may not free what its own lists still use.  What the
    /// library's lists use is the library's business.
    fn drop(&mut self) {
        while unsafe { self.fence.GetCompletedValue() } < self.used_until {
            std::thread::yield_now();
        }
    }
}

/// The states a game draws in, and samples in.
fn states(format: u32) -> (D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES) {
    if formats::find(format).unwrap().depth {
        (D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_DEPTH_READ | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)
    } else {
        (D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)
    }
}

impl Program for D3d12 {
    fn graphics(&self) -> &dyn GraphicsDevice {
        &self.graphics
    }

    fn clear(&self, target: Target, colour: Colour) {
        let raw = target.image as *mut c_void;
        let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.expect("a texture");
        let view = self.view(texture, target.format, 1, target.mip, target.slice);
        let (draw, sample) = states(target.format);
        self.run(|list| unsafe {
            if formats::find(target.format).unwrap().depth {
                list.ClearDepthStencilView(view, D3D12_CLEAR_FLAG_DEPTH, colour[0], 0, &[]);
            } else {
                list.ClearRenderTargetView(view, &colour, None);
            }
            // As if a mirror on the desktop showed the picture: this finds
            // images that aren't in the state OpenXR promises.
            list.ResourceBarrier(&[transition(texture, draw, sample)]);
            list.ResourceBarrier(&[transition(texture, sample, draw)]);
        });
    }

    /// Textures with several slices are typeless, as many games make them.
    fn own_texture(&self, shape: &Shape) -> Option<Own> {
        let format = formats::find(shape.format).unwrap();
        unsafe {
            let mut levels = D3D12_FEATURE_DATA_MULTISAMPLE_QUALITY_LEVELS {
                Format: DXGI_FORMAT(shape.format as i32),
                SampleCount: shape.samples,
                ..Default::default()
            };
            let size = std::mem::size_of_val(&levels) as u32;
            let answer: *mut D3D12_FEATURE_DATA_MULTISAMPLE_QUALITY_LEVELS = &mut levels;
            self.device.CheckFeatureSupport(D3D12_FEATURE_MULTISAMPLE_QUALITY_LEVELS, answer.cast(), size).ok()?;
            if levels.NumQualityLevels == 0 {
                return None;
            }
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(shape.width),
                Height: shape.height,
                DepthOrArraySize: shape.slices as u16,
                MipLevels: 1,
                Format: DXGI_FORMAT(if shape.slices > 1 { format.texture } else { shape.format } as i32),
                SampleDesc: DXGI_SAMPLE_DESC { Count: shape.samples, Quality: 0 },
                Flags: if format.depth { D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL } else { D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET },
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let (draw, _) = states(shape.format);
            let mut texture: Option<ID3D12Resource> = None;
            self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, draw, None, &mut texture).expect("a texture");
            let texture = texture.unwrap();
            for slice in 0..shape.slices {
                let view = self.view(&texture, shape.format, shape.samples, 0, slice);
                self.run(|list| {
                    for (colour, [left, top, width, height]) in shape.quarters(slice) {
                        let [left, top, right, bottom] = [left, top, left + width, top + height].map(|v| v as i32);
                        let area = [RECT { left, top, right, bottom }];
                        if format.depth {
                            list.ClearDepthStencilView(view, D3D12_CLEAR_FLAG_DEPTH, colour[0], 0, &area);
                        } else {
                            list.ClearRenderTargetView(view, &colour, Some(&area));
                        }
                    }
                });
            }
            // What OpenVR asks for.
            self.run(|list| list.ResourceBarrier(&[transition(&texture, draw, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]));
            let own = texture.as_raw();
            Some(Own { texture: own, _keep: Box::new(OwnTexture { _texture: texture, fence: self.fence.clone(), used_until: self.value.get() }) })
        }
    }

    fn complaints(&self) -> Vec<String> {
        self.messages.as_ref().map(messages::of_direct3d12).unwrap_or_default()
    }
}

impl Drop for D3d12 {
    fn drop(&mut self) {
        // The GPU may not lose what it still works with.
        while unsafe { self.fence.GetCompletedValue() } < self.value.get() {
            std::thread::yield_now();
        }
    }
}

#[test]
fn both_eyes_arrive() {
    on_both_adapters("d3d12.eyes", |stage, _| checks::both_eyes_arrive(stage, &D3d12::new(stage)));
}

#[test]
fn every_format_arrives() {
    on_both_adapters("d3d12.formats", |stage, _| checks::every_format_arrives(stage, &D3d12::new(stage)));
}

#[test]
fn copies_arrive() {
    let all = formats::FORMATS.map(|f| f.format);
    on_both_adapters("d3d12.copies", |stage, _| {
        assert!(checks::copies_arrive(stage, &D3d12::new(stage), &all) > 50);
    });
}

/// Games free a texture right after they handed it over, and close the
/// swapchain too.  The debug layer ends the process when the GPU still has to
/// use something that is gone.
#[test]
fn a_copy_keeps_what_it_needs() {
    on_both_adapters("d3d12.lifetime", |stage, _| {
        let program = D3d12::new(stage);
        program.graphics.import_fence(stage.take_fence()).expect("the fence opens");
        for samples in [1, 4] {
            let shape = Shape { width: 64, height: 48, slices: 1, samples, format: formats::RGBA8_SRGB };
            let own = program.own_texture(&shape).expect("a texture of the program's own");
            let open = stage.swapchain(&program.graphics, SwapchainRequest::new(64, 48, 1, formats::RGBA8_SRGB));
            let image = open.chain.swapchain.next_image(PATIENCE).expect("a free image") as usize;
            let seen = open.textures[image].clone();
            // The GPU stands still until this says 1.
            let gate: ID3D12Fence = unsafe { program.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.expect("a fence");
            unsafe { program.queue.Wait(&gate, 1) }.expect("a queue that waits");
            let (source, whole) = (Source { texture: own.texture, slice: 0 }, PixelRect { x: 0, y: 0, width: 64, height: 48 });
            unsafe { program.graphics.copy(&source, whole, open.chain.images.native()[image], 0) }.expect("a copy");
            let value = stage.session.signal(&program.graphics).expect("the fence is signalled");
            drop(own);
            drop(open);
            unsafe { gate.Signal(1) }.expect("a signal");
            stage.reader.wait(value);
            let picture = stage.reader.read(&seen, 0, 0);
            for (wanted, [x, y, ..]) in shape.quarters(0) {
                assert!(pixels::is(shape.format, picture.pixel(x, y), wanted), "{samples} samples, pixel {x},{y}");
            }
        }
        let complaints = program.complaints();
        assert!(complaints.is_empty(), "the validation complains:\n{}", complaints.join("\n"));
    });
}

#[test]
fn hundreds_of_frames_arrive() {
    on_both_adapters("d3d12.frames", |stage, _| checks::hundreds_of_frames_arrive(stage, &D3d12::new(stage), formats::RGBA8_SRGB));
}
