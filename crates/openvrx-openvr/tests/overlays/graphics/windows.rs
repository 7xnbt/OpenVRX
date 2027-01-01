//! Overlays of programs that draw with Direct3D 12 and OpenGL.

use openvrx_compositor::gpu::luid_from_u64;
use openvrx_openvr::types::Direct3D12Texture;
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
