//! A graphics device of the library's own, for pictures that are on none of
//! the program's: pixels, files, and textures that programs share by handle.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::core::{Error, Interface, Result};
use windows::Win32::Foundation::{BOOL, E_FAIL, E_INVALIDARG, HANDLE, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11Device1, ID3D11DeviceContext, ID3D11Multithread, ID3D11Query, ID3D11Texture2D,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_RESOURCE_MISC_SHARED, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory4, IDXGIResource};

use crate::program::lock;
use crate::types::texture_kind;

/// A texture of the workshop.
pub type Painting = ID3D11Texture2D;
/// What programs would say such a texture is.
pub const PAINTING: i32 = texture_kind::DIRECT3D;

/// The texture as programs hand theirs over.
pub fn address_of(painting: &Painting) -> *mut c_void {
    painting.as_raw()
}

/// How long work that takes a fraction of a millisecond may take.
const PATIENCE: Duration = Duration::from_millis(500);

/// The device, on the graphics card that the headset is connected to.
pub struct Workshop {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    busy: Mutex<()>,
}

/// Pixels that were read back: eight bits each of red, green, blue, alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    /// Width and height.
    pub size: [u32; 2],
    /// Row by row from the top.
    pub bytes: Vec<u8>,
}

/// A texture's size and format.
pub fn describe(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain call that fills the structure.
    unsafe { texture.GetDesc(&mut description) };
    description
}

fn shape(width: u32, height: u32, format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        ..Default::default()
    }
}

impl Workshop {
    /// Make one on the graphics card with this LUID, or the first one.
    pub fn new(adapter: Option<u64>) -> Result<Self> {
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let adapter = match adapter {
                Some(luid) => factory.EnumAdapterByLuid(LUID { LowPart: luid as u32, HighPart: (luid >> 32) as i32 })?,
                None => factory.EnumAdapters(0)?,
            };
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let nothing = || Error::from(E_FAIL);
            let (device, context) = (device.ok_or_else(nothing)?, context.ok_or_else(nothing)?);
            // Overlays may be changed on any thread.  It returns what was set before.
            let _: BOOL = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            Ok(Self { device, context, busy: Mutex::new(()) })
        }
    }

    /// Whoever does several things in a row holds this.
    pub fn reserve(&self) -> MutexGuard<'_, ()> {
        lock(&self.busy)
    }

    /// A texture is on this device.
    pub fn made(&self, texture: &ID3D11Texture2D) -> bool {
        // SAFETY: plain call.
        unsafe { texture.GetDevice() }.is_ok_and(|device| device.as_raw() == self.device.as_raw())
    }

    /// A texture with these pixels.
    pub fn paint(&self, width: u32, height: u32, pixels: &[u8]) -> Result<ID3D11Texture2D> {
        if pixels.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            return Err(E_INVALIDARG.into());
        }
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        self.texture(&shape(width, height, DXGI_FORMAT_R8G8B8A8_UNORM), Some(&data))
    }

    fn texture(&self, shape: &D3D11_TEXTURE2D_DESC, data: Option<&D3D11_SUBRESOURCE_DATA>) -> Result<ID3D11Texture2D> {
        let mut texture = None;
        // SAFETY: the data, if any, is as large as the description says.
        unsafe { self.device.CreateTexture2D(shape, data.map(std::ptr::from_ref), Some(&mut texture)) }?;
        texture.ok_or_else(|| E_FAIL.into())
    }

    /// A texture that other devices can open by [`handle_of`].
    pub fn shared_texture(&self, width: u32, height: u32, format: u32) -> Result<ID3D11Texture2D> {
        let shape = shape(width, height, DXGI_FORMAT(format as i32));
        self.texture(&D3D11_TEXTURE2D_DESC { MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32, ..shape }, None)
    }

    /// Open a texture by the handle its program has.
    pub fn open(&self, handle: *mut c_void) -> Result<ID3D11Texture2D> {
        open(&self.device, handle)
    }

    /// Open a texture of the runtime.
    pub fn open_from_runtime(&self, handle: &OwnedHandle) -> Result<ID3D11Texture2D> {
        // SAFETY: the handle is valid during the call.
        unsafe { self.device.cast::<ID3D11Device1>()?.OpenSharedResource1(HANDLE(handle.as_raw_handle())) }
    }

    /// Wait until the GPU has done everything it was asked to do.
    pub fn finish(&self) -> Result<()> {
        let question = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        let deadline = Instant::now() + PATIENCE;
        // SAFETY: plain COM calls; the answer is a `BOOL`.
        unsafe {
            let mut query: Option<ID3D11Query> = None;
            self.device.CreateQuery(&question, Some(&mut query))?;
            let query = query.ok_or_else(|| Error::from(E_FAIL))?;
            self.context.End(&query);
            self.context.Flush();
            loop {
                let mut done = BOOL(0);
                self.context.GetData(&query, Some((&mut done as *mut BOOL).cast()), size_of::<BOOL>() as u32, 0)?;
                if done.as_bool() {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(Error::new(E_FAIL, "the graphics card didn't finish in time"));
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        }
    }

    /// What is in a texture with eight bits per colour.
    pub fn read(&self, texture: &ID3D11Texture2D) -> Result<Pixels> {
        let description = describe(texture);
        // `DXGI_FORMAT_B8G8R8A8_*` and `B8G8R8X8_*`.
        let blue_first = matches!(description.Format.0, 87 | 88 | 90..=93);
        if !blue_first && !matches!(description.Format.0, 27..=29) {
            return Err(Error::new(E_INVALIDARG, "only pictures with eight bits per colour can be read"));
        }
        let shape = D3D11_TEXTURE2D_DESC {
            MipLevels: 1,
            ArraySize: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            MiscFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..description
        };
        let copy = self.texture(&shape, None)?;
        let row = description.Width as usize * 4;
        let mut bytes = vec![0; row * description.Height as usize];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures have the same size and format; every row of
        // the mapped one has at least `row` bytes until `Unmap`.
        unsafe {
            self.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, texture, 0, None);
            self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (index, line) in bytes.chunks_exact_mut(row).enumerate() {
                let from = mapped.pData.cast::<u8>().add(index * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(from, line.as_mut_ptr(), row);
            }
            self.context.Unmap(&copy, 0);
        }
        if blue_first {
            bytes.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
        }
        Ok(Pixels { size: [description.Width, description.Height], bytes })
    }
}

/// Open a texture on a device by the handle its program has.
pub fn open(device: &ID3D11Device, handle: *mut c_void) -> Result<ID3D11Texture2D> {
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: the calls check the handle.  There are two kinds of them, and
    // only trying tells which one it is.
    unsafe {
        match device.OpenSharedResource(HANDLE(handle), &mut texture) {
            Ok(()) => texture.ok_or_else(|| E_FAIL.into()),
            Err(error) => device.cast::<ID3D11Device1>()?.OpenSharedResource1(HANDLE(handle)).map_err(|_| error),
        }
    }
}

/// The handle of a texture made by [`Workshop::shared_texture`].  It is none
/// that has to be closed.
pub fn handle_of(texture: &ID3D11Texture2D) -> Result<*mut c_void> {
    // SAFETY: plain call.
    unsafe { Ok(texture.cast::<IDXGIResource>()?.GetSharedHandle()?.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::IDXGIFactory4;

    /// On the software renderer, which every PC has.
    fn workshop() -> Workshop {
        // SAFETY: plain COM calls.
        let luid = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let adapter: windows::Win32::Graphics::Dxgi::IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            adapter.GetDesc().unwrap().AdapterLuid
        };
        Workshop::new(Some(u64::from(luid.HighPart as u32) << 32 | u64::from(luid.LowPart))).unwrap()
    }

    #[test]
    fn pixels_come_back_as_they_were() {
        let workshop = workshop();
        let pixels: Vec<u8> = (0..5 * 3 * 4).collect();
        let texture = workshop.paint(5, 3, &pixels).unwrap();
        assert!(workshop.made(&texture));
        workshop.finish().unwrap();
        assert_eq!(workshop.read(&texture).unwrap(), Pixels { size: [5, 3], bytes: pixels.clone() });
        assert!(workshop.paint(5, 4, &pixels).is_err(), "there are too few");
    }

    #[test]
    fn textures_are_opened_by_their_handle() {
        let (one, other) = (workshop(), workshop());
        let texture = one.shared_texture(16, 8, 28).unwrap();
        let opened = other.open(handle_of(&texture).unwrap()).unwrap();
        let shape = describe(&opened);
        assert_eq!((shape.Width, shape.Height), (16, 8));
        assert!(other.made(&opened) && !one.made(&opened));
        assert!(other.open(0x1234_5678 as *mut c_void).is_err());
    }
}
