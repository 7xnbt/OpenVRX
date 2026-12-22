//! Variable rate shading for Direct3D 11, which only NVIDIA's driver offers,
//! through its NvAPI.
//!
//! The numbers of the functions and the layouts of the structures are those
//! of NVIDIA's published NvAPI headers (`nvapi.h`, `nvapi_interface.h`,
//! release 410 and later).  The library is loaded from System32 and stays
//! loaded: the program may use it as well.

use std::ffi::c_void;
use std::mem::{size_of, transmute};
use std::sync::OnceLock;

use windows::core::{s, w, Interface as _};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use super::Rate;

type Status = i32;
const OK: Status = 0;

/// `NV_PIXEL_SHADING_RATE` values that OpenVRX uses.
const ONE_PER_PIXEL: i32 = 5;
const ONE_PER_2X2: i32 = 8;
const ONE_PER_4X4: i32 = 11;
/// `NV_MAX_PIXEL_SHADING_RATES`.
const TABLE_SIZE: usize = 16;
/// `NV_MAX_NUM_VIEWPORTS`.
const VIEWPORTS: usize = 16;
/// `NV_VARIABLE_PIXEL_SHADING_TILE_WIDTH` and `_HEIGHT`.
pub const TILE: u32 = 16;
/// `NV_SRRV_DIMENSION_TEXTURE2D`.
const TEXTURE2D: i32 = 4;
/// `DXGI_FORMAT_R8_UINT`.
const R8_UINT: i32 = 62;

/// `NV_D3D1x_GRAPHICS_CAPS_V1`.
#[repr(C)]
#[derive(Default)]
struct Caps {
    /// Bit 0: exclusive scissor rectangles.  Bit 1: variable pixel shading
    /// rates.
    bits: u32,
    reserved: [u32; 7],
}

impl Caps {
    const VERSION: u32 = 1 << 16 | size_of::<Self>() as u32;
}

/// `NV_D3D11_VIEWPORT_SHADING_RATE_DESC_V1`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ViewportRates {
    enable: bool,
    table: [i32; TABLE_SIZE],
}

/// `NV_D3D11_VIEWPORTS_SHADING_RATE_DESC_V1`.
#[repr(C)]
struct ViewportsRates {
    version: u32,
    count: u32,
    viewports: *const ViewportRates,
}

impl ViewportsRates {
    const VERSION: u32 = 1 << 16 | size_of::<Self>() as u32;
}

/// `NV_D3D11_SHADING_RATE_RESOURCE_VIEW_DESC_V1`, for a 2D texture.
#[repr(C)]
struct ViewDesc {
    version: u32,
    format: i32,
    dimension: i32,
    /// The larger member of the union, `NV_TEX2D_ARRAY_SRRV`.
    union: [u32; 3],
}

impl ViewDesc {
    const VERSION: u32 = 1 << 16 | size_of::<Self>() as u32;
}

type Query = unsafe extern "C" fn(u32) -> *mut c_void;
type Initialize = unsafe extern "C" fn() -> Status;
type GetCaps = unsafe extern "C" fn(*mut c_void, u32, *mut Caps) -> Status;
type CreateView = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut ViewDesc, *mut *mut c_void) -> Status;
type SetView = unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status;
type SetRates = unsafe extern "C" fn(*mut c_void, *mut ViewportsRates) -> Status;

/// NVIDIA's functions for variable rate shading in Direct3D 11.
pub struct Vrs {
    get_caps: GetCaps,
    create_view: CreateView,
    set_view: SetView,
    set_rates: SetRates,
}

// SAFETY: plain function pointers into a library that stays loaded.
unsafe impl Send for Vrs {}
// SAFETY: as above.
unsafe impl Sync for Vrs {}

/// The functions, once.  An error says in words why there are none.
pub fn vrs() -> Result<&'static Vrs, String> {
    static VRS: OnceLock<Result<Vrs, String>> = OnceLock::new();
    VRS.get_or_init(load).as_ref().map_err(Clone::clone)
}

fn load() -> Result<Vrs, String> {
    // SAFETY: loading a system library and looking up its documented entry
    // point; every function pointer is checked before it is used.
    unsafe {
        let library = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|_| "it needs a graphics card of NVIDIA's for Direct3D 11 games (NVIDIA's driver isn't installed)".to_owned())?;
        let query = GetProcAddress(library, s!("nvapi_QueryInterface")).ok_or("NVIDIA's driver library has no NvAPI")?;
        let query: Query = transmute(query);
        let find = |id: u32| {
            let function = query(id);
            if function.is_null() {
                Err(format!("NVIDIA's driver is too old for variable rate shading (function {id:#010x} is missing); version 410 or newer is needed"))
            } else {
                Ok(function)
            }
        };
        let initialize: Initialize = transmute(find(0x0150_e828)?);
        let status = initialize();
        if status != OK {
            return Err(format!("NVIDIA's driver couldn't be started (NvAPI status {status}); is the graphics card one of NVIDIA's?"));
        }
        Ok(Vrs {
            get_caps: transmute::<*mut c_void, GetCaps>(find(0x52b1_499a)?),
            create_view: transmute::<*mut c_void, CreateView>(find(0x99ca_2dff)?),
            set_view: transmute::<*mut c_void, SetView>(find(0x1b0c_2f83)?),
            set_rates: transmute::<*mut c_void, SetRates>(find(0x34f7_938f)?),
        })
    }
}

/// A shading rate image of NVIDIA's: one byte per tile, which picks an
/// entry of the table [`Vrs::enable`] sets.
pub struct RateView {
    /// `ID3D11NvShadingRateResourceView`, which is a COM object.
    view: windows::core::IUnknown,
    /// The texture it looks at.
    texture: ID3D11Texture2D,
    /// What still has to go into the texture, and the bytes of a row.
    ///
    /// The driver doesn't see what a texture is made with: on a GeForce RTX
    /// 4060 (driver 610) such a map shaded every tile fully.  So the map is
    /// written with the context, the first time it is used.
    pending: Option<(Vec<u8>, u32)>,
}

impl RateView {
    /// The view, for [`Vrs::enable`].
    pub fn raw(&self) -> *mut c_void {
        self.view.as_raw()
    }

    /// Have [`RateView::upload`] write another map: `bytes`, with `pitch`
    /// bytes in a row, for as many tiles as before.
    pub fn change(&mut self, bytes: Vec<u8>, pitch: u32) {
        self.pending = Some((bytes, pitch));
    }

    /// Write the map into the texture, once.
    ///
    /// # Safety
    /// `context` must be live and used by nobody else meanwhile.
    pub unsafe fn upload(&mut self, context: &ID3D11DeviceContext) {
        let Some((bytes, pitch)) = self.pending.take() else { return };
        // SAFETY: the bytes are as many as the texture has; passed on to the
        // caller.
        unsafe { context.UpdateSubresource(&self.texture, 0, None, bytes.as_ptr().cast(), pitch, 0) };
    }
}

// SAFETY: COM objects of a Direct3D 11 device, which is free threaded.
unsafe impl Send for RateView {}

impl Vrs {
    /// Whether the device's graphics card can shade at variable rates:
    /// those since the GeForce GTX 16 and RTX 20 series can.
    pub fn supports(&self, device: &ID3D11Device) -> Result<(), String> {
        let mut caps = Caps::default();
        // SAFETY: a live device and a structure of the version given.
        let status = unsafe { (self.get_caps)(device.as_raw(), Caps::VERSION, &mut caps) };
        if status != OK {
            return Err(format!("NVIDIA's driver doesn't say whether this graphics card can do it (NvAPI status {status})"));
        }
        if caps.bits & 2 == 0 {
            return Err("this graphics card can't shade at variable rates; NVIDIA's cards can since the GeForce GTX 16 and RTX 20 series".into());
        }
        Ok(())
    }

    /// Make the view of a texture of `DXGI_FORMAT_R8_UINT` for a rate map:
    /// `bytes`, with `pitch` bytes in a row, which [`RateView::upload`]
    /// writes.
    pub fn view(&self, device: &ID3D11Device, texture: ID3D11Texture2D, bytes: Vec<u8>, pitch: u32) -> Result<RateView, String> {
        let mut desc = ViewDesc { version: ViewDesc::VERSION, format: R8_UINT, dimension: TEXTURE2D, union: [0; 3] };
        let mut view = std::ptr::null_mut();
        // SAFETY: live objects and a structure of the version given; the
        // view that comes back is owned from here on.
        unsafe {
            let status = (self.create_view)(device.as_raw(), texture.as_raw(), &mut desc, &mut view);
            if status != OK || view.is_null() {
                return Err(format!("NVIDIA's driver didn't make a shading rate view (NvAPI status {status})"));
            }
            Ok(RateView { view: windows::core::IUnknown::from_raw(view), texture, pending: Some((bytes, pitch)) })
        }
    }

    /// Shade what `context` draws from now on at the rates of `view`; with
    /// `None`, every pixel again.
    ///
    /// # Safety
    /// `context` must be live and used by nobody else meanwhile.
    pub unsafe fn enable(&self, context: &ID3D11DeviceContext, view: Option<&RateView>) -> Result<(), String> {
        let table = std::array::from_fn(|i| match i {
            i if i == Rate::Half as usize => ONE_PER_2X2,
            i if i == Rate::Quarter as usize => ONE_PER_4X4,
            _ => ONE_PER_PIXEL,
        });
        let viewports = [ViewportRates { enable: true, table }; VIEWPORTS];
        let count = if view.is_some() { VIEWPORTS as u32 } else { 0 };
        let mut rates = ViewportsRates { version: ViewportsRates::VERSION, count, viewports: viewports.as_ptr() };
        // SAFETY: passed on to the caller; the structures live during the
        // calls.
        let (first, second) = unsafe {
            match view {
                // The image first, so the rates never apply to an old one.
                Some(view) => ((self.set_view)(context.as_raw(), view.raw()), (self.set_rates)(context.as_raw(), &mut rates)),
                None => ((self.set_rates)(context.as_raw(), &mut rates), (self.set_view)(context.as_raw(), std::ptr::null_mut())),
            }
        };
        match (first, second) {
            (OK, OK) => Ok(()),
            (OK, status) | (status, _) => Err(format!("NVIDIA's driver refused the shading rates (NvAPI status {status})")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_are_as_large_as_nvidias() {
        // The versions say how large they are; the driver checks them.
        assert_eq!(Caps::VERSION, 0x0001_0020);
        assert_eq!(size_of::<ViewportRates>(), 68);
        assert_eq!(ViewportsRates::VERSION, 0x0001_0010);
        assert_eq!(ViewDesc::VERSION, 0x0001_0018);
    }
}
