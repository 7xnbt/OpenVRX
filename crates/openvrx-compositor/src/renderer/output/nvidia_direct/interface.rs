//! What OpenVRX uses of the direct mode of NVIDIA's graphics driver.
//!
//! NVIDIA doesn't document this interface. The numbers of the functions and
//! the layouts below are facts found out by looking at which calls programs
//! for headsets make and which arguments the driver (version 610.88) accepts.
//! Another version may behave differently, so every answer is checked, and a
//! function that isn't there means that the driver doesn't offer it.
//!
//! The functions that switch direct mode on or off aren't here on purpose:
//! which displays Windows shows is up to the user and the headset's driver.

use std::ffi::{c_char, c_void, CStr};
use std::mem::{size_of, transmute, transmute_copy};

use openvrx_core::display::StreamCompression;
use windows::core::{s, w, Interface as _, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

type Status = i32;
const OK: Status = 0;
/// The array was too short; the number says how long it has to be.
const TOO_SHORT: Status = -174;
/// The display can't protect films. Pictures appear all the same.
const NO_COPY_PROTECTION: Status = -208;
/// Nothing sensible has more displays or modes.
const MOST: u32 = 1024;
/// Red, green, blue and alpha with 8 bits each (`D3DFMT_A8B8G8R8`).
const RGBA8: u32 = 32;
/// The first bit of every display number the driver accepts.
const DISPLAY_BIT: u32 = 1 << 31;

/// A display in direct mode.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Display {
    id: u32,
    _padding: u32,
    /// The driver's own data, from taking the display until giving it back.
    data: *mut c_void,
}

/// A way to run a display.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mode {
    version: u32,
    /// Pixels in a line.
    pub width: u32,
    /// Lines.
    pub height: u32,
    rate: u32,
    rate_divisor: u32,
    format: u32,
    scan: u32,
    scaling: u32,
    /// How the picture is compressed on the cable.
    compression: [u32; 4],
}

impl Mode {
    const VERSION: u32 = 2 << 16 | size_of::<Self>() as u32;

    /// Refreshes per second.
    pub fn hz(&self) -> f64 {
        f64::from(self.rate) / f64::from(self.rate_divisor.max(1))
    }

    /// The images have the pixels OpenVRX draws.
    pub fn is_rgba8(&self) -> bool {
        self.format == RGBA8
    }

    /// The same mode with the picture compressed on the cable the way the
    /// headset's driver asks for. SteamVR's compositor fills these numbers in
    /// before it makes the display's images and switches the display on; the
    /// first one switches compression on.
    pub fn compressed(mut self, dsc: StreamCompression) -> Self {
        self.compression = [1, dsc.version, dsc.slices, dsc.bits_per_pixel_x16];
        self
    }

    #[cfg(test)]
    pub fn example(size: [u32; 2], rate: u32, rate_divisor: u32, rgba8: bool) -> Self {
        let format = if rgba8 { RGBA8 } else { 21 };
        Self { version: Self::VERSION, width: size[0], height: size[1], rate, rate_divisor, format, ..Self::default() }
    }
}

/// What the driver has counted.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Refreshes {
    version: u32,
    rate: u32,
    rate_divisor: u32,
    /// Number of the last refresh.
    pub number: u32,
    /// When it was, as a value of the performance counter.
    pub time: i64,
}

impl Refreshes {
    const VERSION: u32 = 2 << 16 | size_of::<Self>() as u32;
}

/// Show a picture that is finished at the next refresh.
///
/// There is also a kind 2, for pictures the graphics card is still working
/// on. Don't use it: when it was tried, the card hung until Windows reported
/// an error of the driver.
const AT_NEXT_REFRESH: u32 = 1;

type Query = unsafe extern "C" fn(u32) -> *mut c_void;
type Plain = unsafe extern "C" fn() -> Status;
type Message = unsafe extern "C" fn(Status, *mut c_char) -> Status;
type Enumerate = unsafe extern "C" fn(u32, *mut u32, *mut Display, u32) -> Status;
type ReadModes = unsafe extern "C" fn(*mut Display, *mut u32, *mut Mode, u32) -> Status;
type Take = unsafe extern "C" fn(u32, *mut c_void, *mut Display) -> Status;
type GiveBack = unsafe extern "C" fn(u32, *mut Display) -> Status;
type Create = unsafe extern "C" fn(*mut Display, *mut Mode, *mut u32, *mut HANDLE) -> Status;
type Destroy = unsafe extern "C" fn(*mut Display, u32) -> Status;
type SetMode = unsafe extern "C" fn(*mut Display, *mut Mode) -> Status;
type Present = unsafe extern "C" fn(*mut Display, u32, u32, *mut c_void) -> Status;
type Count = unsafe extern "C" fn(*mut Display, *mut Refreshes) -> Status;
type Event = unsafe extern "C" fn(*mut Display, *mut HANDLE) -> Status;

/// The driver refused, in its own words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{what}: {text}")]
pub struct Failed {
    what: &'static str,
    text: String,
}

/// Why there is no direct mode here. That is normal on most PCs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Missing {
    #[error("there is no graphics driver of NVIDIA's")]
    Driver,
    #[error("NVIDIA's driver found no graphics card of its own")]
    Card,
    #[error("this version of NVIDIA's driver doesn't offer its direct mode (function {0:#010x} is missing)")]
    Function(u32),
}

/// NVIDIA's functions, ready for use.
///
/// Their library stays loaded until the process ends.  A Direct3D device that
/// has taken a display still calls it when the device itself goes, long after
/// the display has been given back.
pub struct Interface {
    message: Message,
    enumerate: Enumerate,
    read_modes: ReadModes,
    take: Take,
    give_back: GiveBack,
    create: Create,
    destroy: Destroy,
    set_mode: SetMode,
    present: Present,
    count: Count,
    event: Event,
}

// SAFETY: the library may be called from any thread, and the handle of a
// module is valid in the whole process.
unsafe impl Send for Interface {}

impl Interface {
    /// Look whether the driver offers direct mode.
    pub fn load() -> Result<Self, Missing> {
        Self::load_from(w!("nvapi64.dll"))
    }

    /// The same with a library of this name, for a test of a PC without
    /// NVIDIA's driver.
    pub(super) fn load_from(name: PCWSTR) -> Result<Self, Missing> {
        // SAFETY: only Windows' own folder is searched, so nobody can slip
        // in a library of theirs.
        let library = unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
        let library = library.map_err(|_| Missing::Driver)?;
        // SAFETY: the library is loaded; its only public function has this
        // signature in every version.
        let query: Query = unsafe { transmute(GetProcAddress(library, s!("nvapi_QueryInterface")).ok_or(Missing::Driver)?) };

        /// # Safety
        /// `F` must be the type of the function with this number.
        unsafe fn find<F>(query: Query, number: u32) -> Result<F, Missing> {
            const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
            // SAFETY: unknown numbers give a null pointer, and `F` is right
            // as the caller promises.
            unsafe {
                let function = query(number);
                if function.is_null() { Err(Missing::Function(number)) } else { Ok(transmute_copy(&function)) }
            }
        }
        // SAFETY: the numbers belong to functions of these types: see the
        // head of this file. NVIDIA counts the calls of the first one.
        unsafe {
            let initialize: Plain = find(query, 0x0150_e828)?;
            let this = Self {
                message: find(query, 0x6c2d_048c)?,
                enumerate: find(query, 0x602f_60d8)?,
                read_modes: find(query, 0x79c3_fe22)?,
                take: find(query, 0xc4e4_efda)?,
                give_back: find(query, 0x2523_cab6)?,
                create: find(query, 0x86bd_b518)?,
                destroy: find(query, 0xc708_c006)?,
                set_mode: find(query, 0x56df_9d51)?,
                present: find(query, 0x8c84_a92a)?,
                count: find(query, 0xace1_16bc)?,
                event: find(query, 0xf64d_320f)?,
            };
            if initialize() == OK { Ok(this) } else { Err(Missing::Card) }
        }
    }

    fn check(&self, what: &'static str, status: Status) -> Result<(), Failed> {
        if status == OK {
            return Ok(());
        }
        let mut text = [0 as c_char; 64];
        // SAFETY: the text has the length the function asks for
        // (`NvAPI_ShortString`), and the last byte stays zero for one that
        // isn't terminated.
        let text = unsafe {
            (self.message)(status, text.as_mut_ptr());
            text[63] = 0;
            CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
        };
        Err(Failed { what, text: if text.is_empty() { format!("error {status}") } else { format!("{text} ({status})") } })
    }

    /// The displays of a maker that are in direct mode.
    pub fn displays(&self, maker: u16) -> Result<Vec<u32>, Failed> {
        const WHAT: &str = "listing the displays in direct mode";
        let mut room = 8;
        loop {
            let mut found = vec![Display { id: 0, _padding: 0, data: std::ptr::null_mut() }; room as usize];
            let mut count = room;
            // SAFETY: the array has `count` elements. 1 asks for those that
            // are in direct mode now.
            let status = unsafe { (self.enumerate)(u32::from(maker), &mut count, found.as_mut_ptr(), 1) };
            if status == TOO_SHORT && (room + 1..=MOST).contains(&count) {
                room = count;
                continue;
            }
            self.check(WHAT, status)?;
            found.truncate(count as usize);
            // It refuses every call for one without this bit.
            return Ok(found.iter().map(|d| d.id).filter(|id| id & DISPLAY_BIT != 0).collect());
        }
    }

    /// The ways a display can be run. Doesn't need the display.
    pub fn modes(&self, display: u32) -> Result<Vec<Mode>, Failed> {
        const WHAT: &str = "listing the modes of the display";
        let mut display = Display { id: display, _padding: 0, data: std::ptr::null_mut() };
        let mut count = 0;
        // SAFETY: without an array it only counts. 0 asks for every mode.
        self.check(WHAT, unsafe { (self.read_modes)(&mut display, &mut count, std::ptr::null_mut(), 0) })?;
        let mut modes = vec![Mode { version: Mode::VERSION, ..Mode::default() }; count.clamp(1, MOST) as usize];
        count = modes.len() as u32;
        // SAFETY: the array has `count` elements, and each says which version
        // it is.
        self.check(WHAT, unsafe { (self.read_modes)(&mut display, &mut count, modes.as_mut_ptr(), 0) })?;
        modes.truncate(count as usize);
        Ok(modes)
    }
}

/// A display that belongs to OpenVRX until this is dropped.
///
/// Its calls use the immediate context of `device`, so they have to be made
/// on the thread that has it.
pub struct Taken {
    maker: u16,
    display: Display,
    surfaces: Vec<u32>,
    device: ID3D11Device,
    interface: Interface,
}

// SAFETY: `Interface` may move to another thread, and the driver's data isn't
// bound to the thread that took the display. Whoever moves this has to move
// the device's context along.
unsafe impl Send for Taken {}

impl Taken {
    /// Take the display. Fails while another program has it.
    pub fn take(interface: Interface, maker: u16, display: u32, device: ID3D11Device) -> Result<Self, Failed> {
        const WHAT: &str = "taking the display";
        // This function is known to take the device's DXGI side, `present`
        // its Direct3D side.
        let dxgi: IDXGIDevice = device.cast().map_err(|error| Failed { what: WHAT, text: error.to_string() })?;
        let mut display = Display { id: display, _padding: 0, data: std::ptr::null_mut() };
        // SAFETY: `device` is a Direct3D device, and the display is one the
        // driver has listed.
        let status = unsafe { (interface.take)(u32::from(maker), dxgi.as_raw(), &mut display) };
        if status != NO_COPY_PROTECTION {
            interface.check(WHAT, status)?;
        }
        let this = Self { maker, display, surfaces: Vec::new(), device, interface };
        if this.display.data.is_null() {
            return Err(this.odd(WHAT));
        }
        Ok(this)
    }

    /// Something isn't as this file describes it.
    fn odd(&self, what: &'static str) -> Failed {
        Failed { what, text: "the answer makes no sense to OpenVRX; this version of the driver may work differently".into() }
    }

    /// Make an image the display can show: its number, and a handle to open
    /// it with. The handle isn't one that has to be closed.
    pub fn create_surface(&mut self, mode: &Mode) -> Result<(u32, HANDLE), Failed> {
        const WHAT: &str = "making an image for the display";
        let (mut mode, mut surface, mut shared) = (*mode, 0, HANDLE::default());
        // SAFETY: the display is taken, and the mode is one of its own.
        self.interface.check(WHAT, unsafe { (self.interface.create)(&mut self.display, &mut mode, &mut surface, &mut shared) })?;
        self.surfaces.push(surface);
        if shared.0.is_null() {
            return Err(self.odd(WHAT));
        }
        Ok((surface, shared))
    }

    /// Run the display in this mode. It needs an image first.
    pub fn set_mode(&mut self, mode: &Mode) -> Result<(), Failed> {
        let mut mode = *mode;
        // SAFETY: as above.
        let status = unsafe { (self.interface.set_mode)(&mut self.display, &mut mode) };
        if status == NO_COPY_PROTECTION {
            return Ok(());
        }
        self.interface.check("switching the display on", status)
    }

    /// How the display is run now.
    pub fn mode(&mut self) -> Result<Mode, Failed> {
        let (mut mode, mut count) = (Mode { version: Mode::VERSION, ..Mode::default() }, 1);
        // SAFETY: there is room for one mode. 1 asks for the present one.
        let status = unsafe { (self.interface.read_modes)(&mut self.display, &mut count, &mut mode, 1) };
        self.interface.check("asking for the mode of the display", status)?;
        Ok(mode)
    }

    /// An event that Windows signals once at every refresh. It belongs to
    /// the driver and is valid until the display is given back.
    pub fn refresh_event(&mut self) -> Result<HANDLE, Failed> {
        const WHAT: &str = "asking for the refreshes of the display";
        let mut event = HANDLE::default();
        // SAFETY: as above.
        self.interface.check(WHAT, unsafe { (self.interface.event)(&mut self.display, &mut event) })?;
        if event.is_invalid() {
            return Err(self.odd(WHAT));
        }
        Ok(event)
    }

    /// The refreshes so far.
    pub fn refreshes(&mut self) -> Result<Refreshes, Failed> {
        let mut refreshes = Refreshes { version: Refreshes::VERSION, ..Refreshes::default() };
        // SAFETY: the struct says which version it is.
        self.interface.check("counting the refreshes of the display", unsafe { (self.interface.count)(&mut self.display, &mut refreshes) })?;
        Ok(refreshes)
    }

    /// Show an image from the next refresh on. The graphics card has to be
    /// done with it.
    pub fn present(&mut self, surface: u32) -> Result<(), Failed> {
        // SAFETY: the device is the one the display was taken with, and this
        // is the thread that has its context.
        let status = unsafe { (self.interface.present)(&mut self.display, surface, AT_NEXT_REFRESH, self.device.as_raw()) };
        self.interface.check("showing a picture", status)
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        if self.display.data.is_null() {
            return;
        }
        for surface in std::mem::take(&mut self.surfaces) {
            // SAFETY: the number comes from `create_surface`.
            let status = unsafe { (self.interface.destroy)(&mut self.display, surface) };
            if let Err(error) = self.interface.check("giving back an image", status) {
                tracing::warn!("{error}");
            }
        }
        // SAFETY: the display is ours, and nothing uses it any more.
        let status = unsafe { (self.interface.give_back)(u32::from(self.maker), &mut self.display) };
        if let Err(error) = self.interface.check("giving back the display", status) {
            tracing::warn!("{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layouts_are_the_ones_the_driver_accepts() {
        assert_eq!(size_of::<Display>(), 16);
        assert_eq!((Mode::VERSION, Refreshes::VERSION), (0x0002_0030, 0x0002_0018));
    }

    /// Where SteamVR's compositor puts the numbers: 32 bytes into the mode.
    #[test]
    fn compression_goes_where_steamvr_puts_it() {
        let dsc = StreamCompression { version: 0x11, slices: 4, bits_per_pixel_x16: 160 };
        let mode = Mode::example([4000, 2040], 90, 1, true).compressed(dsc);
        // SAFETY: the mode is plain numbers without gaps.
        let words: [u32; 12] = unsafe { transmute(mode) };
        assert_eq!(words[8..], [1, 0x11, 4, 160]);
        assert_eq!(words[1..3], [4000, 2040], "the rest stays");
    }

    /// Only looks; takes nothing.
    #[test]
    fn a_maker_nobody_has_gives_no_displays() {
        let interface = match Interface::load() {
            Ok(interface) => interface,
            Err(missing) => return eprintln!("skipped: {missing}"),
        };
        assert_eq!(interface.displays(0x0104), Ok(Vec::new()));
    }
}
