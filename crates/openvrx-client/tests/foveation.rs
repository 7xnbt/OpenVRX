//! Fixed foveated rendering on a real graphics card: a program's device
//! draws a picture whose every pixel holds its own position, and the blocks
//! that were shaded together are counted.
//!
//! It needs one of NVIDIA's cards that can shade at variable rates (GeForce
//! GTX 16, RTX 20 and later); without one the test says so and does
//! nothing.  It runs in a process of its own, because it changes the table
//! of Direct3D 11's functions for good.

#![cfg(windows)]

use std::collections::HashSet;

use openvrx_client::foveation::{EyeArea, Foveated};
use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::GraphicsDevice;
use windows::core::{Interface, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, ID3DInclude, D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader,
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};

const NVIDIA: u32 = 0x10de;
const SHADERS: &str = "
struct Between { float4 position : SV_Position; float2 pixel : PIXEL; };
Between vs(uint id : SV_VertexID) {
    float2 uv = float2((id << 1) & 2, id & 2);
    Between o;
    o.position = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    o.pixel = uv * 512.0;
    return o;
}
float4 ps(Between i) : SV_Target {
    uint2 p = uint2(i.pixel);
    return float4((p.x & 255) / 255.0, (p.y & 255) / 255.0, (p.x >> 8) / 255.0, (p.y >> 8) / 255.0);
}
";

fn compile(entry: &str, profile: &str) -> Vec<u8> {
    let (entry, profile) = (format!("{entry}\0"), format!("{profile}\0"));
    let mut code: Option<ID3DBlob> = None;
    unsafe {
        D3DCompile(
            SHADERS.as_ptr().cast(),
            SHADERS.len(),
            PCSTR::null(),
            None,
            None::<&ID3DInclude>,
            PCSTR(entry.as_ptr()),
            PCSTR(profile.as_ptr()),
            0,
            0,
            &mut code,
            None,
        )
        .expect("the shaders compile");
        let code = code.expect("code");
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()).to_vec()
    }
}

/// A device on the first of NVIDIA's cards.
fn nvidia_device() -> Option<ID3D11Device> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find(|a: &IDXGIAdapter1| a.GetDesc1().is_ok_and(|d| d.VendorId == NVIDIA))?;
        let mut device = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .ok()?;
        device
    }
}

struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
}

impl Painter {
    fn new(device: &ID3D11Device) -> Self {
        unsafe {
            let (mut vertex, mut pixel) = (None, None);
            device.CreateVertexShader(&compile("vs", "vs_5_0"), None, Some(&mut vertex)).unwrap();
            device.CreatePixelShader(&compile("ps", "ps_5_0"), None, Some(&mut pixel)).unwrap();
            Self { device: device.clone(), context: device.GetImmediateContext().unwrap(), vertex: vertex.unwrap(), pixel: pixel.unwrap() }
        }
    }

    /// Draw into a new target of `size`; every pixel holds the position its
    /// shader ran for.
    fn paint(&self, size: [u32; 2]) -> Vec<u32> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        unsafe {
            let mut target: Option<ID3D11Texture2D> = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut target)).unwrap();
            let target = target.unwrap();
            let mut view: Option<ID3D11RenderTargetView> = None;
            self.device.CreateRenderTargetView(&target, None, Some(&mut view)).unwrap();
            // Through the table of functions, as a game does it.
            let viewport = D3D11_VIEWPORT { Width: size[0] as f32, Height: size[1] as f32, MaxDepth: 1.0, ..Default::default() };
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.OMSetRenderTargets(Some(&[view.clone()]), None);
            self.context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vertex, None);
            self.context.PSSetShader(&self.pixel, None);
            self.context.Draw(3, 0);
            self.context.OMSetRenderTargets(None, None);
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc
            };
            let mut staging: Option<ID3D11Texture2D> = None;
            self.device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            self.context.CopyResource(&staging, &target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            let mut pixels = Vec::with_capacity((size[0] * size[1]) as usize);
            for row in 0..size[1] {
                let line = mapped.pData.cast::<u8>().add((row * mapped.RowPitch) as usize).cast::<u32>();
                pixels.extend_from_slice(std::slice::from_raw_parts(line, size[0] as usize));
            }
            self.context.Unmap(&staging, 0);
            pixels
        }
    }
}

/// Bind a new target of `size` with a slice for each eye, as programs do that
/// draw both eyes at once.
fn bind_both_eyes(painter: &Painter, size: [u32; 2]) {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size[0],
        Height: size[1],
        MipLevels: 1,
        ArraySize: 2,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    unsafe {
        let mut target: Option<ID3D11Texture2D> = None;
        painter.device.CreateTexture2D(&desc, None, Some(&mut target)).unwrap();
        let mut view: Option<ID3D11RenderTargetView> = None;
        painter.device.CreateRenderTargetView(&target.unwrap(), None, Some(&mut view)).unwrap();
        painter.context.OMSetRenderTargets(Some(&[view]), None);
        painter.context.OMSetRenderTargets(None, None);
    }
}

/// How many shader runs there were for the block of 4×4 pixels at `at`.
fn runs(pixels: &[u32], width: u32, at: [u32; 2]) -> usize {
    let mut seen = HashSet::new();
    for y in at[1]..at[1] + 4 {
        for x in at[0]..at[0] + 4 {
            seen.insert(pixels[(y * width + x) as usize]);
        }
    }
    seen.len()
}

/// The function `OMSetRenderTargets` in the table of a context.
fn set_targets_entry(context: &ID3D11DeviceContext) -> usize {
    unsafe { *(*(context.as_raw() as *const *const usize)).add(33) }
}

/// How many blocks of 4×4 pixels had 1, 4 or 16 shader runs.
fn histogram(pixels: &[u32], width: u32) -> [usize; 3] {
    let mut counts = [0; 3];
    for y in (0..pixels.len() as u32 / width).step_by(4) {
        for x in (0..width).step_by(4) {
            match runs(pixels, width, [x, y]) {
                1 => counts[0] += 1,
                4 => counts[1] += 1,
                _ => counts[2] += 1,
            }
        }
    }
    counts
}

#[test]
fn the_edges_of_an_eyes_picture_are_shaded_coarser_on_nvidia_cards() {
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let Some(device) = nvidia_device() else {
        eprintln!("skipped: there is no graphics card of NVIDIA's");
        return;
    };
    let graphics = Direct3D11::new(&device).expect("a usable device");
    let painter = Painter::new(&device);
    let size = [512, 512];
    let eye = EyeArea { eye: 0, texture: size, rect: [0.0, 0.0, 1.0, 1.0], centre: [0.5, 0.5] };

    // Off changes nothing, not even the table of functions.
    let original = set_targets_entry(&painter.context);
    assert_eq!(graphics.foveate(0.0, eye), Foveated::Off);
    assert_eq!(histogram(&painter.paint(size), 512), [0, 0, 128 * 128]);
    assert_eq!(set_targets_entry(&painter.context), original);

    match graphics.foveate(1.0, eye) {
        Foveated::Waiting => {}
        Foveated::Unavailable(why) => {
            eprintln!("skipped: {why}");
            return;
        }
        other => panic!("nothing was drawn yet: {other:?}"),
    }
    assert_ne!(set_targets_entry(&painter.context), original);
    let foveated = painter.paint(size);
    assert_eq!(runs(&foveated, 512, [256, 256]), 16, "the middle keeps every pixel");
    assert_eq!(runs(&foveated, 512, [0, 0]), 1, "a corner is shaded once per 4×4 pixels");
    assert_eq!(runs(&foveated, 512, [508, 508]), 1);
    // Halfway out, at a distance of 0.6 of half the picture.
    assert_eq!(runs(&foveated, 512, [256 + 152, 256]), 4, "2×2 pixels at a time");
    let [quarter, half, full] = histogram(&foveated, 512);
    eprintln!("blocks shaded once: {quarter}, four times: {half}, every pixel: {full}");
    assert!(full > 0 && half > 0 && quarter > full, "{:?}", [quarter, half, full]);

    assert_eq!(graphics.foveate(1.0, eye), Foveated::On, "now something is");

    // Targets of another size are left alone.
    assert_eq!(histogram(&painter.paint([256, 256]), 256), [0, 0, 64 * 64]);

    // A weaker strength keeps more of the picture sharp.
    assert_eq!(graphics.foveate(0.3, eye), Foveated::On);
    let weaker = histogram(&painter.paint(size), 512);
    assert!(weaker[2] > full && weaker[0] < quarter, "{weaker:?}");

    // A picture in a part of the texture gets its rates there, also when it
    // was another part before; the map in use is changed.
    let part = |side: f32| EyeArea { rect: [0.0, 0.0, side, side], ..eye };
    for (side, middle, edge) in [(0.5, [128, 128], [252, 252]), (0.75, [192, 192], [380, 380])] {
        assert_eq!(graphics.foveate(1.0, part(side)), Foveated::On);
        let pixels = painter.paint(size);
        assert_eq!(runs(&pixels, 512, middle), 16, "the middle of {side} of the texture");
        assert_eq!((runs(&pixels, 512, [0, 0]), runs(&pixels, 512, edge)), (1, 1), "the corners of {side} of the texture");
        assert_eq!(runs(&pixels, 512, [500, 500]), 16, "outside of {side} of the texture");
    }

    // A program that draws both eyes at once isn't foveated, and doesn't
    // claim to be, until it draws for one eye.
    let tall = EyeArea { texture: [256, 512], ..eye };
    assert_eq!(graphics.foveate(1.0, tall), Foveated::Waiting);
    bind_both_eyes(&painter, tall.texture);
    assert!(matches!(graphics.foveate(1.0, tall), Foveated::Unavailable(why) if why.contains("both eyes at once")));
    assert_eq!(runs(&painter.paint(tall.texture), 256, [0, 0]), 1);
    assert_eq!(graphics.foveate(1.0, tall), Foveated::On);

    // And off again: the next bind tells the driver, and the table gets
    // its original back.
    assert_eq!(graphics.foveate(0.0, eye), Foveated::Off);
    assert_eq!(histogram(&painter.paint(size), 512), [0, 0, 128 * 128]);
    assert_eq!(set_targets_entry(&painter.context), original);

    // A device that goes while foveation is on gives it up at its next
    // bind, and the next device gets it.
    assert_eq!(graphics.foveate(1.0, eye), Foveated::Waiting);
    drop(graphics);
    assert_eq!(histogram(&painter.paint(size), 512), [0, 0, 128 * 128]);
    assert_eq!(set_targets_entry(&painter.context), original, "back once the session's device is gone");
    let second = nvidia_device().expect("a second device");
    let (graphics, painter) = (Direct3D11::new(&second).expect("a usable device"), Painter::new(&second));
    let original = set_targets_entry(&painter.context);
    assert_eq!(graphics.foveate(1.0, eye), Foveated::Waiting);
    assert_eq!(runs(&painter.paint(size), 512, [0, 0]), 1);
    assert_eq!(graphics.foveate(1.0, eye), Foveated::On);
    // The last bind was of no target, so the driver shades every pixel, and
    // the table gets its original back at once.
    drop(graphics);
    assert_eq!(set_targets_entry(&painter.context), original);
}
