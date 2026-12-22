//! Pictures of the monitors, with Direct3D's desktop duplication.

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_ACCESS_DENIED,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTPUT_DESC,
};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

use super::DesktopSource;
use crate::gpu::{create_device, Blend, Canvas, Gpu};
use crate::state::Monitor;

/// Kinds of mouse cursors.
const MONOCHROME: u32 = 1;
const MASKED: u32 = 4;
/// `MONITORINFOF_PRIMARY`.
const PRIMARY: u32 = 1;

/// What the user is told while Windows shows a page of its own.
const SECURE: &str = "Windows shows a page that can't be captured, such as the lock screen or a question of the administrator.";

/// Windows' mouse cursor.
struct Cursor {
    /// What covers the desktop, and what inverts it.
    over: Canvas,
    invert: Option<Canvas>,
    size: [u32; 2],
}

/// A monitor that is being captured.
struct Running {
    monitor: String,
    duplication: IDXGIOutputDuplication,
    rotation: DXGI_MODE_ROTATION,
    /// The device of the monitor's graphics card, when it isn't the
    /// headset's.  Pictures take the way through the CPU then.
    foreign: Option<(ID3D11Device, ID3D11DeviceContext)>,
    /// The last picture, as the monitor gets it: not turned.
    desktop: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    cursor: Option<Cursor>,
    /// Where the cursor is on the monitor, while it can be seen there.
    at: Option<[i32; 2]>,
}

/// Desktop duplication.
#[derive(Default)]
pub struct Duplication {
    running: Option<Running>,
}

fn outputs() -> windows::core::Result<Vec<(IDXGIAdapter1, IDXGIOutput1, DXGI_OUTPUT_DESC)>> {
    let mut found = Vec::new();
    // SAFETY: plain COM calls whose results are checked; counting ends at
    // the first number there is nothing for.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapters = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        for adapter in adapters {
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                let desc = output.GetDesc()?;
                if desc.AttachedToDesktop.as_bool() {
                    found.push((adapter.clone(), output.cast()?, desc));
                }
            }
        }
    }
    Ok(found)
}

fn name_of(desc: &DXGI_OUTPUT_DESC) -> String {
    let end = desc.DeviceName.iter().position(|c| *c == 0).unwrap_or(desc.DeviceName.len());
    String::from_utf16_lossy(&desc.DeviceName[..end])
}

/// Where the corners of the picture go (upper left, upper right, lower left,
/// lower right) on a monitor that is turned.
fn corners(rotation: DXGI_MODE_ROTATION) -> [[f32; 2]; 4] {
    match rotation {
        DXGI_MODE_ROTATION_ROTATE90 => [[1.0, 0.0], [1.0, 1.0], [0.0, 0.0], [0.0, 1.0]],
        DXGI_MODE_ROTATION_ROTATE180 => [[1.0, 1.0], [0.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        DXGI_MODE_ROTATION_ROTATE270 => [[0.0, 1.0], [0.0, 0.0], [1.0, 1.0], [1.0, 0.0]],
        _ => [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
    }
}

/// Pixels of a cursor: what covers the desktop (premultiplied), and what
/// inverts it.
#[derive(Debug, PartialEq)]
struct Shape {
    size: [u32; 2],
    over: Vec<u8>,
    invert: Option<Vec<u8>>,
}

/// Work out what a cursor of Windows looks like.  `None` for one that makes
/// no sense.
fn shape(kind: u32, width: u32, height: u32, pitch: u32, bytes: &[u8]) -> Option<Shape> {
    let height = if kind == MONOCHROME { height / 2 } else { height };
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return None;
    }
    let count = (width * height) as usize;
    let (mut over, mut invert) = (Vec::with_capacity(count * 4), Vec::with_capacity(count * 4));
    for y in 0..height {
        for x in 0..width {
            let (o, i) = if kind == MONOCHROME {
                let bit = |row: u32| Some(bytes.get((row * pitch + x / 8) as usize)? >> (7 - x % 8) & 1);
                match (bit(y)?, bit(y + height)?) {
                    (0, 0) => ([0, 0, 0, 255], [0; 4]),
                    (0, _) => ([255; 4], [0; 4]),
                    (_, 0) => ([0; 4], [0; 4]),
                    _ => ([0; 4], [255, 255, 255, 0]),
                }
            } else {
                let at = (y * pitch + x * 4) as usize;
                let [b, g, r, a]: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
                match (kind == MASKED, a) {
                    // The mask says whether it covers or inverts.
                    (true, 0) => ([r, g, b, 255], [0; 4]),
                    (true, _) => ([0; 4], [r, g, b, 0]),
                    _ => (
                        [r, g, b].map(|c| (u16::from(c) * u16::from(a) / 255) as u8).into_iter().chain([a]).collect::<Vec<_>>().try_into().ok()?,
                        [0; 4],
                    ),
                }
            };
            over.extend(o);
            invert.extend(i);
        }
    }
    let invert = invert.iter().any(|b| *b != 0).then_some(invert);
    Some(Shape { size: [width, height], over, invert })
}

fn failed(error: &windows::core::Error) -> String {
    if matches!(error.code(), DXGI_ERROR_ACCESS_DENIED | DXGI_ERROR_ACCESS_LOST) || error.code() == windows::Win32::Foundation::E_ACCESSDENIED {
        return SECURE.into();
    }
    format!("Windows doesn't hand out the desktop's picture: {}", error.message())
}

impl Running {
    fn start(gpu: &Gpu, monitor: &Monitor) -> Result<Self, String> {
        let outputs = outputs().map_err(|error| failed(&error))?;
        let found = outputs.into_iter().find(|(_, _, desc)| name_of(desc) == monitor.device);
        let (adapter, output, _) = found.ok_or("This monitor was switched off or unplugged.")?;
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let desc = adapter.GetDesc1().map_err(|error| failed(&error))?;
            let luid = (desc.AdapterLuid.HighPart as u32 as u64) << 32 | u64::from(desc.AdapterLuid.LowPart);
            let foreign = if luid == gpu.luid() { None } else { Some(create_device(&adapter).map_err(|error| error.to_string())?) };
            let device = foreign.as_ref().map_or(&gpu.device, |(device, _)| device);
            let duplication = output.DuplicateOutput(device).map_err(|error| failed(&error))?;
            let rotation = duplication.GetDesc().Rotation;
            Ok(Self { monitor: monitor.device.clone(), duplication, rotation, foreign, desktop: None, cursor: None, at: None })
        }
    }

    /// Take over what changed.  Returns whether something did.
    fn advance(&mut self, gpu: &Gpu) -> windows::core::Result<bool> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: the out-pointers live for the call; a frame that was
        // acquired is released below whatever happens in between.
        match unsafe { self.duplication.AcquireNextFrame(0, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(error) => return Err(error),
        }
        let result = self.take_over(gpu, &info, resource);
        // SAFETY: the frame was acquired above.
        unsafe { self.duplication.ReleaseFrame()? };
        result
    }

    fn take_over(&mut self, gpu: &Gpu, info: &DXGI_OUTDUPL_FRAME_INFO, resource: Option<IDXGIResource>) -> windows::core::Result<bool> {
        let mut changed = false;
        // The first frame may come without a time.
        if let Some(resource) = resource.filter(|_| info.LastPresentTime != 0 || self.desktop.is_none()) {
            self.copy(gpu, &resource.cast()?)?;
            changed = true;
        }
        if info.LastMouseUpdateTime != 0 {
            let position = info.PointerPosition;
            let at = position.Visible.as_bool().then_some([position.Position.x, position.Position.y]);
            changed |= at != self.at;
            self.at = at;
        }
        if info.PointerShapeBufferSize > 0 {
            let mut bytes = vec![0_u8; info.PointerShapeBufferSize as usize];
            let (mut needed, mut about) = (0, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
            // SAFETY: the buffer has the size that is passed.
            unsafe {
                self.duplication.GetFramePointerShape(info.PointerShapeBufferSize, bytes.as_mut_ptr().cast(), &mut needed, &mut about)?;
            }
            self.cursor = shape(about.Type, about.Width, about.Height, about.Pitch, &bytes).and_then(|shape| {
                let [width, height] = shape.size;
                let canvas = |pixels: &[u8]| Canvas::with_pixels(gpu, width, height, pixels);
                let invert = shape.invert.map(|pixels| canvas(&pixels)).transpose();
                let cursor = canvas(&shape.over).and_then(|over| Ok(Cursor { over, invert: invert?, size: shape.size }));
                cursor.inspect_err(|error| tracing::debug!(%error, "no mouse cursor")).ok()
            });
            changed = true;
        }
        Ok(changed)
    }

    fn copy(&mut self, gpu: &Gpu, frame: &ID3D11Texture2D) -> windows::core::Result<()> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: plain COM calls; the rows are read from within the mapped
        // memory, which Direct3D does while the call lasts.
        unsafe {
            frame.GetDesc(&mut desc);
            let own = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                ..desc
            };
            let fits = |texture: &ID3D11Texture2D| {
                let mut old = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut old);
                (old.Width, old.Height, old.Format) == (desc.Width, desc.Height, desc.Format)
            };
            if !self.desktop.as_ref().is_some_and(|(texture, _)| fits(texture)) {
                let mut texture = None;
                gpu.device.CreateTexture2D(&own, None, Some(&mut texture))?;
                let Some(texture) = texture else { return Err(windows::Win32::Foundation::E_POINTER.into()) };
                let mut view = None;
                gpu.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
                let Some(view) = view else { return Err(windows::Win32::Foundation::E_POINTER.into()) };
                self.desktop = Some((texture, view));
            }
            let Some((texture, _)) = &self.desktop else { return Ok(()) };
            let Some((device, context)) = &self.foreign else {
                gpu.context.CopyResource(texture, frame);
                return Ok(());
            };
            let staging = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..own };
            let mut readable = None;
            device.CreateTexture2D(&staging, None, Some(&mut readable))?;
            let Some(readable) = readable else { return Err(windows::Win32::Foundation::E_POINTER.into()) };
            context.CopyResource(&readable, frame);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&readable, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            gpu.context.UpdateSubresource(texture, 0, None, mapped.pData, mapped.RowPitch, 0);
            context.Unmap(&readable, 0);
            Ok(())
        }
    }

    fn paint(&self, gpu: &Gpu, canvas: &Canvas) {
        let Some((_, desktop)) = &self.desktop else { return };
        let [width, height] = canvas.size();
        gpu.begin(canvas.target(), width, height, Blend::Replace);
        gpu.draw_placed(desktop, corners(self.rotation));
        let (Some(cursor), Some([x, y])) = (&self.cursor, self.at) else { return };
        let [left, top] = [x as f32 / width as f32, y as f32 / height as f32];
        let [right, bottom] = [left + cursor.size[0] as f32 / width as f32, top + cursor.size[1] as f32 / height as f32];
        let place = [[left, top], [right, top], [left, bottom], [right, bottom]];
        gpu.begin(canvas.target(), width, height, Blend::Over);
        gpu.draw_placed(cursor.over.view(), place);
        if let Some(invert) = &cursor.invert {
            gpu.begin(canvas.target(), width, height, Blend::Invert);
            gpu.draw_placed(invert.view(), place);
        }
    }
}

impl Duplication {
    /// Nothing is captured until something is drawn.
    pub fn new() -> Self {
        Self::default()
    }
}

impl DesktopSource for Duplication {
    fn monitors(&mut self) -> Vec<Monitor> {
        // Otherwise Windows gives the sizes as if for programs that know
        // nothing of large pixels.  Only this thread is concerned.
        // SAFETY: plain call.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let outputs = outputs().inspect_err(|error| tracing::warn!(%error, "the monitors can't be listed")).unwrap_or_default();
        let mut monitors: Vec<Monitor> = outputs
            .iter()
            .map(|(_, _, desc)| {
                let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                // SAFETY: the structure's size is set.
                let known = unsafe { GetMonitorInfoW(desc.Monitor, &mut info) }.as_bool();
                let area = desc.DesktopCoordinates;
                Monitor { device: name_of(desc), area: [area.left, area.top, area.right, area.bottom], primary: known && info.dwFlags & PRIMARY != 0 }
            })
            .collect();
        monitors.sort_by_key(|m| (!m.primary, m.area[0], m.area[1]));
        monitors
    }

    fn draw(&mut self, gpu: &Gpu, monitor: &Monitor, canvas: &Canvas) -> Result<bool, String> {
        let fresh = self.running.as_ref().is_none_or(|r| r.monitor != monitor.device);
        if fresh {
            self.running = None;
            self.running = Some(Running::start(gpu, monitor)?);
        }
        let Some(running) = &mut self.running else { return Ok(false) };
        match running.advance(gpu) {
            Ok(changed) => {
                if changed {
                    running.paint(gpu, canvas);
                }
                Ok(changed)
            }
            Err(error) => {
                // It is started again next time: the resolution changed, or
                // Windows shows its secure desktop.
                self.running = None;
                if error.code() == DXGI_ERROR_ACCESS_LOST {
                    return Ok(false);
                }
                Err(failed(&error))
            }
        }
    }

    fn stop(&mut self) {
        self.running = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_of_all_kinds_are_understood() {
        // Two by one pixels, one bit each: a covering row, then a drawing one.
        let black_and_inverting = shape(MONOCHROME, 2, 2, 2, &[0b0100_0000, 0, 0b0100_0000, 0]).unwrap();
        assert_eq!(black_and_inverting.over, [0, 0, 0, 255, 0, 0, 0, 0]);
        assert_eq!(black_and_inverting.invert.unwrap(), [0, 0, 0, 0, 255, 255, 255, 0]);
        let colour = shape(2, 1, 1, 4, &[10, 20, 200, 127]).unwrap();
        assert_eq!((colour.over, colour.invert), (vec![99, 9, 4, 127], None));
        let masked = shape(MASKED, 2, 1, 8, &[10, 20, 30, 0, 255, 255, 255, 255]).unwrap();
        assert_eq!(masked.over, [30, 20, 10, 255, 0, 0, 0, 0]);
        assert_eq!(masked.invert.unwrap(), [0, 0, 0, 0, 255, 255, 255, 0]);
        assert!(shape(2, 4, 4, 16, &[0; 10]).is_none() && shape(2, 0, 4, 16, &[]).is_none());
    }
}
