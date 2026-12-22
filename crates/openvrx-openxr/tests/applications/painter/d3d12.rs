//! Drawing with Direct3D 12.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;

use openvrx_openxr::sys::*;
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL;
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateDevice, D3D12GetDebugInterface, ID3D12CommandAllocator, ID3D12CommandQueue, ID3D12Debug, ID3D12DescriptorHeap, ID3D12Device,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12InfoQueue, ID3D12Resource, D3D12_CLEAR_FLAG_DEPTH, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_COMMAND_QUEUE_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC_0, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_TYPE_DSV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DSV_DIMENSION_TEXTURE2DARRAY, D3D12_FENCE_FLAG_NONE, D3D12_MESSAGE,
    D3D12_MESSAGE_ID, D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE, D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE,
    D3D12_MESSAGE_SEVERITY_WARNING, D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RENDER_TARGET_VIEW_DESC_0, D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
    D3D12_TEX2D_ARRAY_DSV, D3D12_TEX2D_ARRAY_RTV,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};

use super::{d3d11, Painter, Part};
use crate::call;
use crate::xr::{list, ok, Functions};

/// A list with its memory, and the value of the fence that frees both.
type Recorded = (u64, ID3D12CommandAllocator, ID3D12GraphicsCommandList);

/// Hints that clearing would be faster in the colour a texture was made for.
/// Nobody tells the runtime such a colour.
const ABOUT_SPEED: [D3D12_MESSAGE_ID; 2] =
    [D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE, D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE];

/// A Direct3D 12 device and its queue.
pub struct Direct3D12 {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// What the fence gets after the last list.
    value: Cell<u64>,
    lists: RefCell<VecDeque<Recorded>>,
    colour_views: ID3D12DescriptorHeap,
    depth_views: ID3D12DescriptorHeap,
    binding: XrGraphicsBindingD3D12KHR,
    /// Where the debug layer complains.
    messages: Option<ID3D12InfoQueue>,
}

impl Direct3D12 {
    /// A device on the graphics card that the runtime names.
    pub fn new(xr: &Functions, instance: XrInstance, system: XrSystemId) -> Self {
        let mut requirements = XrGraphicsRequirementsD3D12KHR::default();
        ok(call!(xr.xrGetD3D12GraphicsRequirementsKHR(instance, system, &mut requirements)));
        let adapter = d3d11::adapter(requirements.adapter_luid);
        unsafe {
            // Has to come before the device.
            let mut debug: Option<ID3D12Debug> = None;
            match D3D12GetDebugInterface(&mut debug) {
                Ok(()) => debug.expect("a debug layer").EnableDebugLayer(),
                Err(error) => eprintln!("skipped: the messages of the Direct3D 12 debug layer ({error})"),
            }
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL(requirements.min_feature_level), &mut device).expect("a Direct3D 12 device");
            let device = device.expect("a device");
            let direct = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&direct).expect("a queue");
            let heap = |kind| -> ID3D12DescriptorHeap {
                let one = D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: 1, ..Default::default() };
                device.CreateDescriptorHeap(&one).expect("room for a view")
            };
            Self {
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence"),
                value: Cell::new(0),
                lists: RefCell::default(),
                colour_views: heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
                depth_views: heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV),
                binding: XrGraphicsBindingD3D12KHR { device: device.as_raw(), queue: queue.as_raw(), ..Default::default() },
                messages: device.cast().ok(),
                device,
                queue,
            }
        }
    }

    /// Have the GPU do something, without waiting for it.
    fn run(&self, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
        let mut lists = self.lists.borrow_mut();
        unsafe {
            let done = self.fence.GetCompletedValue();
            let is_free = lists.front().is_some_and(|(value, ..)| *value <= done);
            let free = if is_free { lists.pop_front() } else { None };
            let (allocator, list) = match free {
                Some((_, allocator, list)) => {
                    allocator.Reset().expect("free memory");
                    list.Reset(&allocator, None).expect("a free list");
                    (allocator, list)
                }
                None => {
                    let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("memory");
                    let list = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
                    (allocator, list)
                }
            };
            record(&list);
            list.Close().expect("a valid list");
            self.queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            self.value.set(self.value.get() + 1);
            self.queue.Signal(&self.fence, self.value.get()).expect("a signal");
            lists.push_back((self.value.get(), allocator, list));
        }
    }
}

/// Run something with a texture that the runtime owns.
fn with_texture<T>(image: u64, run: impl FnOnce(&ID3D12Resource) -> T) -> T {
    let raw = image as *mut c_void;
    run(unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.expect("a texture"))
}

impl Painter for Direct3D12 {
    fn binding(&self) -> *const c_void {
        (&raw const self.binding).cast()
    }

    fn images(&self, xr: &Functions, swapchain: XrSwapchain) -> Vec<u64> {
        let images = list(XrSwapchainImageD3D12KHR::default(), |capacity, count, room| {
            call!(xr.xrEnumerateSwapchainImages(swapchain, capacity, count, room.cast()))
        });
        images.iter().map(|image| image.texture as u64).collect()
    }

    fn fill(&self, part: &Part, colour: [f32; 4]) {
        let desc = D3D12_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT(part.format as i32),
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_RTV { MipSlice: part.mip, FirstArraySlice: part.slice, ArraySize: 1, PlaneSlice: 0 },
            },
        };
        let [x, y, width, height] = part.rect.map(|v| v as i32);
        let rect = RECT { left: x, top: y, right: x + width, bottom: y + height };
        with_texture(part.image, |texture| unsafe {
            // The list takes over what the view says when it is recorded.
            let view = self.colour_views.GetCPUDescriptorHandleForHeapStart();
            self.device.CreateRenderTargetView(texture, Some(&desc), view);
            self.run(|list| list.ClearRenderTargetView(view, &colour, Some(&[rect])));
        });
    }

    fn fill_depth(&self, part: &Part, depth: f32) {
        let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT(part.format as i32),
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_DSV { MipSlice: part.mip, FirstArraySlice: part.slice, ArraySize: 1 },
            },
            ..Default::default()
        };
        with_texture(part.image, |texture| unsafe {
            let view = self.depth_views.GetCPUDescriptorHandleForHeapStart();
            self.device.CreateDepthStencilView(texture, Some(&desc), view);
            self.run(|list| list.ClearDepthStencilView(view, D3D12_CLEAR_FLAG_DEPTH, depth, 0, &[]));
        });
    }

    fn colour_format(&self) -> i64 {
        i64::from(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB.0)
    }

    fn depth_format(&self) -> i64 {
        i64::from(DXGI_FORMAT_D32_FLOAT.0)
    }

    fn dxgi(&self, format: i64) -> u32 {
        format as u32
    }

    fn finish(&self) {
        // The GPU may not lose what it still works with.
        while unsafe { self.fence.GetCompletedValue() } < self.value.get() {
            std::thread::yield_now();
        }
    }

    fn complaints(&self) -> Vec<String> {
        let Some(queue) = &self.messages else { return Vec::new() };
        let mut found = Vec::new();
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut size = 0;
                // This only asks for the size, which some versions of
                // Windows call an error.
                let _ = queue.GetMessage(i, None, &mut size);
                let mut buffer = vec![0u64; size.div_ceil(8)];
                queue.GetMessage(i, Some(buffer.as_mut_ptr().cast()), &mut size).expect("a message");
                let message = &*buffer.as_ptr().cast::<D3D12_MESSAGE>();
                if message.Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 && !ABOUT_SPEED.contains(&message.ID) {
                    let text = std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength.saturating_sub(1));
                    found.push(String::from_utf8_lossy(text).into_owned());
                }
            }
            queue.ClearStoredMessages();
        }
        found
    }
}
