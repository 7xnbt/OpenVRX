//! A graphics device, a display with round numbers, and a way to read
//! pictures back.

use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_core::display::{DisplayGeometry, DistortionGrid, EyeGeometry, Fov, PixelRect};
use openvrx_ipc::shared::Placement;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11InfoQueue, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_MESSAGE, D3D11_MESSAGE_SEVERITY_WARNING, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_IMMUTABLE,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use crate::gpu::{AdapterChoice, Gpu};
use crate::renderer::paint::shaders::Compiled;
use crate::renderer::paint::tools::{slice_view, target_view, texture, TextureRequest};
use crate::renderer::paint::{Canvas, Painter};
use crate::renderer::picture::{Drawn, EyeView, Look, Picture, Sampled, Shape};

/// The environment variable that has the tests draw on the graphics card.
const ON_CARD: &str = "OPENVRX_TEST_ON_CARD";
/// Width and height of an eye image.
pub const SIDE: u32 = 200;
/// 45 degrees to every side: a pixel is a hundredth of the distance.
pub const FOV: Fov = Fov { left: -1.0, right: 1.0, up: 1.0, down: -1.0 };
/// Middle of an eye image.
pub const MIDDLE: f32 = SIDE as f32 / 2.0;

/// Picture read back from the graphics card.
pub struct Pixels {
    /// Width and height.
    pub size: [u32; 2],
    pub data: Vec<[u8; 4]>,
}

impl Pixels {
    /// Colour of a pixel.
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let [r, g, b, _] = self.data[(y * self.size[0] + x) as usize];
        [r, g, b]
    }

    /// All four bytes of a pixel.
    pub fn all(&self, x: u32, y: u32) -> [u8; 4] {
        self.data[(y * self.size[0] + x) as usize]
    }

    /// Middle of everything that isn't black, weighted by its light, in
    /// pixels.  `None` when everything is black.
    pub fn center(&self) -> Option<[f32; 2]> {
        let (mut sum, mut at) = (0.0f64, [0.0f64; 2]);
        for (i, c) in self.data.iter().enumerate() {
            let shine = f64::from(light(c[0]) + light(c[1]) + light(c[2]));
            let (x, y) = (i as u32 % self.size[0], i as u32 / self.size[0]);
            sum += shine;
            at = [at[0] + shine * (f64::from(x) + 0.5), at[1] + shine * (f64::from(y) + 0.5)];
        }
        (sum > 0.0).then(|| at.map(|v| (v / sum) as f32))
    }

    /// Number of pixels that aren't black.
    pub fn lit(&self) -> usize {
        self.data.iter().filter(|c| c[..3] != [0, 0, 0]).count()
    }

    /// First and last pixel of a row that can be told from black.
    pub fn row_span(&self, y: u32) -> Option<(u32, u32)> {
        let lit = |x: &u32| shows(self.at(*x, y));
        Some(((0..self.size[0]).find(lit)?, (0..self.size[0]).rev().find(lit)?))
    }

    /// First and last pixel of a column that can be told from black.
    pub fn column_span(&self, x: u32) -> Option<(u32, u32)> {
        let lit = |y: &u32| shows(self.at(x, *y));
        Some(((0..self.size[1]).find(lit)?, (0..self.size[1]).rev().find(lit)?))
    }
}

impl Pixels {
    /// How many pixels of a column are lit, counting a part of one as such.
    /// For white things on black.
    pub fn column_light(&self, x: u32) -> f32 {
        (0..self.size[1]).map(|y| light(self.at(x, y)[1])).sum()
    }
}

/// More than two percent of white in any part.
fn shows(color: [u8; 3]) -> bool {
    color.iter().any(|c| *c > 40)
}

/// Light of a gamma-encoded byte.
pub fn light(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The byte that stands for this light.
pub fn byte(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round() as u8
}

/// Fail when two colours differ by more than `off` in any part.
#[track_caller]
pub fn close(found: [u8; 3], expected: [u8; 3], off: u8) {
    let fits = found.iter().zip(expected).all(|(f, e)| f.abs_diff(e) <= off);
    assert!(fits, "found {found:?}, expected {expected:?}");
}

/// The display the tests draw for.
pub fn display() -> DisplayGeometry {
    let eye = |x| EyeGeometry {
        viewport: PixelRect { x, y: 0, width: SIDE, height: SIDE },
        fov: FOV,
        eye_to_head: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        distortion: DistortionGrid::identity(),
        hidden_area: Vec::new(),
    };
    DisplayGeometry {
        window: PixelRect { x: 0, y: 0, width: SIDE * 2, height: SIDE },
        on_desktop: true,
        real: false,
        recommended_size: [SIDE, SIDE],
        eyes: [eye(0), eye(SIDE as i32)],
        refresh_hz: 90.0,
        vsync_to_photons_secs: 0.011,
        edid: None,
        dsc: None,
        straight_cameras: false,
        wanted_hz: None,
    }
}

/// A pose that looks in a direction.  Angles in radians, positive to the
/// left and up.
pub fn facing(yaw: f32, pitch: f32) -> Placement {
    Placement::new(Vec3::ZERO, Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch))
}

/// Read a texture of a device with four bytes per texel.
pub fn read(gpu: &Gpu, texture: &ID3D11Texture2D) -> Pixels {
    // SAFETY: the copy has the same description as the texture but for its
    // use; the mapped rows are read within their length.
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut copy = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut copy)).expect("a staging texture");
        let copy = copy.expect("a staging texture");
        gpu.context.CopyResource(&copy, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).expect("mapping works");
        let data = (0..desc.Height)
            .flat_map(|y| {
                let row = mapped.pData.cast::<u8>().add((y * mapped.RowPitch) as usize).cast::<[u8; 4]>();
                std::slice::from_raw_parts(row, desc.Width as usize).iter().copied()
            })
            .collect();
        gpu.context.Unmap(&copy, 0);
        Pixels { size: [desc.Width, desc.Height], data }
    }
}

/// Everything a pixel test needs.
pub struct Bench {
    /// The device.
    pub gpu: Gpu,
    /// What is tested.
    pub painter: Painter,
    /// The display's images.
    pub canvas: Canvas,
    /// The picture to draw next: two eyes at the origin that look ahead, and
    /// nothing else.
    pub picture: Picture,
}

impl Bench {
    /// On the software renderer, which draws the same on every PC.  With
    /// [`ON_CARD`] in the environment, on the PC's graphics card: for whoever
    /// has one that nobody has tried yet.
    pub fn new() -> Self {
        Self::with(display())
    }

    /// The same with another display.
    pub fn with(display: DisplayGeometry) -> Self {
        let choice = if std::env::var_os(ON_CARD).is_some() { AdapterChoice::First } else { AdapterChoice::Software };
        Self::on(choice, display).unwrap_or_else(|e| panic!("no device for {choice:?}: {e}"))
    }

    /// On a chosen graphics card.
    pub fn on(choice: AdapterChoice, display: DisplayGeometry) -> windows::core::Result<Self> {
        let gpu = Gpu::new(choice, true)?;
        let painter = Painter::new(&gpu, &Compiled::get().expect("the shaders compile"))?;
        let canvas = Canvas::new(&gpu, &Arc::new(display))?;
        let mut bench = Self { gpu, painter, canvas, picture: Picture::default() };
        bench.look(Placement::default());
        bench.picture.world_weight = 1.0;
        Ok(bench)
    }

    /// Put both eyes at a pose.
    pub fn look(&mut self, pose: Placement) {
        let eye = |i: usize| EyeView { pose, fov: self.canvas.geometry.eyes[i].fov };
        self.picture.eyes = Some([eye(0), eye(1)]);
    }

    /// An image with a colour for every texel.
    pub fn image(&self, size: [u32; 2], format: DXGI_FORMAT, texel: impl Fn(u32, u32) -> [u8; 4]) -> Sampled {
        let data: Vec<[u8; 4]> = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (x, y))).map(|(x, y)| texel(x, y)).collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), SysMemPitch: size[0] * 4, SysMemSlicePitch: 0 };
        let mut made = None;
        // SAFETY: `data` has four bytes for every texel.
        unsafe { self.gpu.device.CreateTexture2D(&desc, Some(&initial), Some(&mut made)).expect("a texture") };
        let view = slice_view(&self.gpu, &made.expect("a texture"), format, 0, 1).expect("a view");
        Sampled { view, size, mips: 1, encoded: false }
    }

    /// An image with gamma-encoded bytes.
    pub fn encoded(&self, size: [u32; 2], texel: impl Fn(u32, u32) -> [u8; 4]) -> Sampled {
        self.image(size, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, texel)
    }

    /// An image of one colour.
    pub fn plain(&self, color: [u8; 4]) -> Sampled {
        self.encoded([4, 4], |_, _| color)
    }

    /// The same bytes, but the graphics card isn't told that they are
    /// gamma-encoded.
    pub fn untold(&self, size: [u32; 2], texel: impl Fn(u32, u32) -> [u8; 4]) -> Sampled {
        self.image(size, DXGI_FORMAT_R8G8B8A8_UNORM, texel)
    }

    /// An image that a program drew for this pose with the whole view.
    pub fn view(image: Sampled, drawn_for: Placement) -> Drawn {
        Drawn { eye: None, image, look: Look { opaque: true, ..Look::default() }, shape: Shape::View { fov: FOV, drawn_for } }
    }

    /// A flat panel that faces the viewer.
    pub fn panel(image: Sampled, position: [f32; 3], size: [f32; 2]) -> Drawn {
        let placement = Placement::new(Vec3::from_array(position), Quat::IDENTITY);
        Drawn { eye: None, image, look: Look::default(), shape: Shape::Panel { placement, size, bend: 0.0, tilt: 0.0 } }
    }

    /// Draw the picture and return what each eye sees.
    #[track_caller]
    pub fn draw(&self) -> [Pixels; 2] {
        self.painter.draw(&self.canvas, &self.picture).expect("drawing works");
        let eyes = [0, 1].map(|eye| self.read(&self.canvas.eye(eye).texture));
        self.complaints();
        eyes
    }

    /// Draw the picture and return what the panel shows.
    #[track_caller]
    pub fn show(&self, size: [u32; 2]) -> Pixels {
        self.painter.draw(&self.canvas, &self.picture).expect("drawing works");
        let format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
        let panel = texture(&self.gpu, TextureRequest { size, format, samples: 1, bind: D3D11_BIND_RENDER_TARGET.0 }).expect("a texture");
        let target = target_view(&self.gpu, &panel, format, 1).expect("a view");
        self.painter.show(&self.canvas, &target, size).expect("the lens pass works");
        let pixels = self.read(&panel);
        self.complaints();
        pixels
    }

    /// Read a texture with four bytes per texel.
    pub fn read(&self, texture: &ID3D11Texture2D) -> Pixels {
        read(&self.gpu, texture)
    }

    /// Fail when the Direct3D debug layer found something wrong.  Without
    /// the layer nothing is checked.
    #[track_caller]
    pub fn complaints(&self) {
        let Ok(queue) = self.gpu.device.cast::<ID3D11InfoQueue>() else { return };
        let mut found = Vec::new();
        // SAFETY: every message is asked for its size first, and the buffer
        // is aligned for the struct at its beginning.
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut length = 0usize;
                if queue.GetMessage(i, None, &mut length).is_err() || length == 0 {
                    continue;
                }
                let mut buffer = vec![0u64; length.div_ceil(8)];
                let message = buffer.as_mut_ptr().cast::<D3D11_MESSAGE>();
                if queue.GetMessage(i, Some(message), &mut length).is_ok() && (*message).Severity.0 <= D3D11_MESSAGE_SEVERITY_WARNING.0 {
                    let text = std::slice::from_raw_parts((*message).pDescription, (*message).DescriptionByteLength);
                    found.push(String::from_utf8_lossy(text).trim_end_matches('\0').to_owned());
                }
            }
            queue.ClearStoredMessages();
        }
        assert!(found.is_empty(), "Direct3D complains: {found:#?}");
    }
}
