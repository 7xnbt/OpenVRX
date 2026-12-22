//! Overlays of programs that draw with Direct3D 12, OpenGL and Vulkan.

use std::ffi::c_void;

use ash::vk::{self, Handle};
use openvrx_client::graphics::vulkan::Vulkan;
use openvrx_compositor::gpu::{luid_from_u64, AdapterChoice};
use openvrx_openvr::types::{Direct3D12Texture, Texture, VulkanTexture};
use openvrx_sessions::testing::TestOptions;
use windows::core::{w, Interface as _};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS};
use windows::Win32::Graphics::Gdi::GetDC;
use windows::Win32::Graphics::OpenGL::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE};

use super::*;
use crate::pictures::{wait_for_rows, Pixel};

const TOP: Pixel = [255, 0, 0, 255];
const BOTTOM: Pixel = [0, 0, 255, 255];
const WIDTH: u32 = 8;
const HEIGHT: u32 = 4;

/// Half of the rows in one colour, the others in another.
fn halves(first: Pixel, second: Pixel) -> Vec<u8> {
    [first, second].iter().flat_map(|color| color.repeat((WIDTH * HEIGHT / 2) as usize)).collect()
}

/// The graphics card OpenVR tells the program to use.
fn card(game: &Game<'_>, kind: i32, instance: u64) -> u64 {
    let mut card = 0u64;
    call!(game.object("IVRSystem_022"), GetOutputDevice(&mut card, kind, instance));
    card
}

/// Show the texture twice, the second time while the first one is there.
fn show(test: &TestRuntime, overlays: &Overlays, key: &str, texture: &Texture) {
    let overlay = overlays.create(key);
    overlays.show(overlay);
    for _ in 0..2 {
        assert_eq!(call!(overlays.0, SetOverlayTexture(overlay, texture) -> i32), 0);
        wait_for_rows(test, key, &[TOP, TOP, BOTTOM, BOTTOM]);
    }
    let (mut width, mut height) = (0u32, 0u32);
    assert_eq!(call!(overlays.0, GetOverlayTextureSize(overlay, &mut width, &mut height) -> i32), 0);
    assert_eq!((width, height), (WIDTH, HEIGHT));
}

#[test]
fn programs_draw_with_direct3d_12() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    // SAFETY: calls of Direct3D with live objects; what the GPU uses lives
    // until the end.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid_from_u64(card(&game, 4, 0))).expect("the runtime's graphics card");
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
        let device = device.unwrap();
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
        let description = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(WIDTH),
            Height: HEIGHT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(28),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let memory = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut texture: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(
                &memory,
                D3D12_HEAP_FLAG_NONE,
                &description,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                None,
                &mut texture,
            )
            .expect("a texture");
        let texture = texture.unwrap();
        let views: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
            .unwrap();
        let view = views.GetCPUDescriptorHandleForHeapStart();
        device.CreateRenderTargetView(&texture, None, view);
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        let half = HEIGHT as i32 / 2;
        let rows = |top: i32| RECT { left: 0, top, right: WIDTH as i32, bottom: top + half };
        list.ClearRenderTargetView(view, &TOP.map(|part| f32::from(part) / 255.0), Some(&[rows(0)]));
        list.ClearRenderTargetView(view, &BOTTOM.map(|part| f32::from(part) / 255.0), Some(&[rows(half)]));
        // The state OpenVR wants it in.
        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&texture),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: D3D12_RESOURCE_STATE_RENDER_TARGET,
                    StateAfter: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                }),
            },
        }]);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let data = Direct3D12Texture { resource: texture.as_raw(), queue: queue.as_raw(), node_mask: 0 };
        let given = Texture { handle: std::ptr::from_ref(&data).cast_mut().cast(), kind: 4, color_space: 0 };
        show(&test, &Overlays::of(&game), "direct3d 12", &given);
        // Nothing may be in use any more when it goes away.
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        wait_until("the GPU is done", || fence.GetCompletedValue() == 1);
    }
}

/// On the first graphics card, as only its driver has OpenGL and Vulkan that
/// share pictures.
fn on_a_real_card() -> TestRuntime {
    TestRuntime::with(TestOptions { adapter: AdapterChoice::First, ..Default::default() })
}

#[test]
fn programs_draw_with_opengl() {
    let test = on_a_real_card();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    // SAFETY: calls of OpenGL on the thread that has the context.
    unsafe {
        let class = w!("STATIC");
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), class, None, WINDOW_STYLE(0), 0, 0, 32, 32, None, None, None, None).expect("a window");
        let wanted = PIXELFORMATDESCRIPTOR {
            nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            ..Default::default()
        };
        let surface = GetDC(window);
        SetPixelFormat(surface, ChoosePixelFormat(surface, &wanted), &wanted).expect("pixels");
        let context = wglCreateContext(surface).expect("a context");
        wglMakeCurrent(surface, context).unwrap();
        if wglGetProcAddress(windows::core::s!("glImportMemoryWin32HandleEXT")).is_none() {
            eprintln!("skipped: this PC's OpenGL can't share pictures");
        } else {
            let mut name = 0u32;
            glGenTextures(1, &mut name);
            glBindTexture(GL_TEXTURE_2D, name);
            // The first rows are the lower ones in OpenGL.
            let pixels = halves(BOTTOM, TOP);
            let [width, height] = [WIDTH, HEIGHT].map(|side| side as i32);
            glTexImage2D(GL_TEXTURE_2D, 0, 0x8058, width, height, 0, GL_RGBA, GL_UNSIGNED_BYTE, pixels.as_ptr().cast());
            let given = Texture { handle: name as usize as *mut c_void, kind: 1, color_space: 0 };
            show(&test, &Overlays::of(&game), "opengl", &given);
            assert_eq!(glGetError(), 0, "the program has no error of ours");
            glDeleteTextures(1, &name);
        }
        drop(game);
        wglMakeCurrent(None, None).unwrap();
        wglDeleteContext(context).unwrap();
        DestroyWindow(window).unwrap();
    }
}

#[test]
fn programs_draw_with_vulkan() {
    std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
    // SAFETY: the loader of the system.
    let Ok(entry) = (unsafe { ash::Entry::load() }) else {
        eprintln!("skipped: this PC has no Vulkan");
        return;
    };
    let test = on_a_real_card();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let names = |names: &[&'static std::ffi::CStr]| names.iter().map(|name| name.as_ptr()).collect::<Vec<_>>();
    // SAFETY: calls of Vulkan with live objects, which are destroyed when
    // the GPU is done with them.
    unsafe {
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let extensions = names(Vulkan::instance_extensions());
        let info = vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&extensions);
        let instance = entry.create_instance(&info, None).expect("an instance");
        let physical = vk::PhysicalDevice::from_raw(card(&game, 2, instance.handle().as_raw()));
        assert_ne!(physical.as_raw(), 0, "OpenVR tells which graphics card it is");
        let families = instance.get_physical_device_queue_family_properties(physical);
        let family = families.iter().position(|family| family.queue_flags.contains(vk::QueueFlags::GRAPHICS)).unwrap() as u32;
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&[1.0])];
        let extensions = names(Vulkan::device_extensions());
        let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&extensions);
        let device = instance.create_device(physical, &info, None).expect("a device");
        let queue = device.get_device_queue(family, 0);
        let kinds = instance.get_physical_device_memory_properties(physical);
        let allocate = |needed: vk::MemoryRequirements, wanted: vk::MemoryPropertyFlags| {
            let fits = |kind: &u32| needed.memory_type_bits & 1 << kind != 0 && kinds.memory_types[*kind as usize].property_flags.contains(wanted);
            let kind = (0..kinds.memory_type_count).find(fits).expect("a kind of memory");
            let info = vk::MemoryAllocateInfo::default().allocation_size(needed.size).memory_type_index(kind);
            device.allocate_memory(&info, None).expect("memory")
        };
        let pixels = halves(TOP, BOTTOM);
        let info = vk::BufferCreateInfo::default().size(pixels.len() as u64).usage(vk::BufferUsageFlags::TRANSFER_SRC);
        let buffer = device.create_buffer(&info, None).unwrap();
        let visible = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let buffer_memory = allocate(device.get_buffer_memory_requirements(buffer), visible);
        device.bind_buffer_memory(buffer, buffer_memory, 0).unwrap();
        let mapped = device.map_memory(buffer_memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap();
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), mapped.cast(), pixels.len());
        let extent = vk::Extent3D { width: WIDTH, height: HEIGHT, depth: 1 };
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(extent)
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST);
        let image = device.create_image(&info, None).unwrap();
        let image_memory = allocate(device.get_image_memory_requirements(image), vk::MemoryPropertyFlags::DEVICE_LOCAL);
        device.bind_image_memory(image, image_memory, 0).unwrap();
        let pool = device.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family), None).unwrap();
        let info = vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1);
        let commands = device.allocate_command_buffers(&info).unwrap()[0];
        device.begin_command_buffer(commands, &vk::CommandBufferBeginInfo::default()).unwrap();
        let color = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
        let turn = |from: vk::ImageLayout, to: vk::ImageLayout| {
            let barrier = vk::ImageMemoryBarrier::default()
                .image(image)
                .subresource_range(color)
                .old_layout(from)
                .new_layout(to)
                .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
                .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
            let all = vk::PipelineStageFlags::ALL_COMMANDS;
            device.cmd_pipeline_barrier(commands, all, all, vk::DependencyFlags::empty(), &[], &[], &[barrier]);
        };
        turn(vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
        let layer = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
        let copy = vk::BufferImageCopy::default().image_subresource(layer).image_extent(extent);
        device.cmd_copy_buffer_to_image(commands, buffer, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[copy]);
        // The layout OpenVR wants it in.
        turn(vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        device.end_command_buffer(commands).unwrap();
        device.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&[commands])], vk::Fence::null()).unwrap();
        let data = VulkanTexture {
            image: image.as_raw(),
            device: device.handle().as_raw() as *mut c_void,
            physical_device: physical.as_raw() as *mut c_void,
            instance: instance.handle().as_raw() as *mut c_void,
            queue: queue.as_raw() as *mut c_void,
            queue_family: family,
            width: WIDTH,
            height: HEIGHT,
            format: vk::Format::R8G8B8A8_UNORM.as_raw() as u32,
            samples: 1,
        };
        let given = Texture { handle: std::ptr::from_ref(&data).cast_mut().cast(), kind: 2, color_space: 0 };
        show(&test, &Overlays::of(&game), "vulkan", &given);
        // VR ends before the program's device does.
        drop(game);
        device.device_wait_idle().unwrap();
        device.destroy_command_pool(pool, None);
        device.destroy_image(image, None);
        device.destroy_buffer(buffer, None);
        device.free_memory(image_memory, None);
        device.free_memory(buffer_memory, None);
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
}
