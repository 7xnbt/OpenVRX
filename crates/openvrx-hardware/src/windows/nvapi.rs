//! The displays NVIDIA's driver knows.
//!
//! A headset in direct mode is hidden from Windows. NVIDIA's public interface,
//! NVAPI, still lists it. The library comes with the graphics driver and is
//! loaded while running; a PC without it simply has no such headsets.
//!
//! Only questions are asked here, nothing is changed. Names, numbers and
//! structures are those of NVIDIA's public `nvapi.h`; the library has one
//! exported function that gives out the others by number.

use std::ffi::c_void;
use std::mem::{size_of, transmute};
use std::ptr::{null_mut, NonNull};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use super::cfgmgr::wide;
use crate::edid::Edid;

/// Whose interface this is, for the user.
pub(super) const VENDOR: &str = "NVIDIA";

type Status = i32;
const OK: Status = 0;
/// There is no graphics card of NVIDIA's.
const NO_CARD: Status = -6;
/// The array has too few elements. The number has been set to what is needed.
const TOO_SMALL: Status = -174;
const MOST_CARDS: usize = 64;
/// More than a graphics card has connectors.
const MANY_CONNECTORS: u32 = 64;

/// `NvPhysicalGpuHandle`.
type Gpu = *mut c_void;

/// `NV_GPU_DISPLAYIDS`, version 3.
#[repr(C)]
#[derive(Clone, Copy)]
struct DisplayId {
    version: u32,
    /// The kind of connector. Not used, like the flags: whether something is
    /// connected shows when it's asked for its identification data.
    connector: i32,
    id: u32,
    flags: u32,
}

impl DisplayId {
    const VERSION: u32 = 3 << 16 | size_of::<Self>() as u32;
}

/// `NV_EDID`, version 3. One page of a display's identification data.
#[repr(C)]
struct EdidPage {
    version: u32,
    data: [u8; Self::SIZE],
    /// Length of all pages together.
    length: u32,
    /// Another number means that the data has been replaced since.
    edition: u32,
    /// Where this page starts.
    offset: u32,
}

impl EdidPage {
    const SIZE: usize = 256;
    const VERSION: u32 = 3 << 16 | size_of::<Self>() as u32;
}

type Query = unsafe extern "C" fn(u32) -> *mut c_void;
type Plain = unsafe extern "C" fn() -> Status;
type EnumGpus = unsafe extern "C" fn(*mut Gpu, *mut u32) -> Status;
type GetDisplayIds = unsafe extern "C" fn(Gpu, *mut DisplayId, *mut u32) -> Status;
type GetEdid = unsafe extern "C" fn(Gpu, u32, *mut EdidPage) -> Status;

/// An error number of NVAPI's, with what was asked.
#[derive(Debug, thiserror::Error)]
#[error("{what} failed with {status}")]
pub(super) struct NvError {
    what: &'static str,
    status: Status,
}

fn check(what: &'static str, status: Status) -> Result<(), NvError> {
    if status == OK {
        Ok(())
    } else {
        Err(NvError { what, status })
    }
}

/// The library, set up. Stays on the thread that loaded it.
pub(super) struct NvApi {
    library: HMODULE,
    unload: Plain,
    enum_gpus: EnumGpus,
    get_display_ids: GetDisplayIds,
    get_edid: GetEdid,
    /// Every connector of every card, as of the last search.
    connectors: Vec<(Gpu, u32)>,
}

impl NvApi {
    /// The error says why NVAPI can't be used, which is normal on many PCs.
    pub fn load() -> Result<Self, &'static str> {
        let name = wide("nvapi64.dll");
        // SAFETY: the name ends with a zero. Only Windows' own folder is searched,
        // so nobody can slip in a library of theirs.
        let library = unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if library.is_null() {
            return Err("NVIDIA's driver isn't installed");
        }
        // SAFETY: `library` was just loaded, and nothing of it is used after an error.
        unsafe { Self::set_up(library).inspect_err(|_| drop_library(library)) }
    }

    /// # Safety
    ///
    /// `library` must be a loaded `nvapi64.dll`.
    unsafe fn set_up(library: HMODULE) -> Result<Self, &'static str> {
        // SAFETY: the library is loaded, and the function has this signature in every version of NVAPI.
        let query: Query = unsafe {
            let address = GetProcAddress(library, c"nvapi_QueryInterface".as_ptr().cast()).ok_or("nvapi64.dll isn't NVAPI")?;
            transmute::<unsafe extern "system" fn() -> isize, Query>(address)
        };
        // SAFETY: an unknown number gives a null pointer.
        let find = |number: u32| NonNull::new(unsafe { query(number) }).ok_or("this version of NVAPI lacks a function");
        // SAFETY: the numbers belong to functions with these signatures.
        let (initialize, unload, enum_gpus, get_display_ids, get_edid) = unsafe {
            (
                transmute::<NonNull<c_void>, Plain>(find(0x0150_e828)?),
                transmute::<NonNull<c_void>, Plain>(find(0xd22b_dd7e)?),
                transmute::<NonNull<c_void>, EnumGpus>(find(0xe5ac_921f)?),
                transmute::<NonNull<c_void>, GetDisplayIds>(find(0x7852_10a2)?),
                transmute::<NonNull<c_void>, GetEdid>(find(0x37d3_2e69)?),
            )
        };
        // SAFETY: called once, and matched by `unload` when this is dropped.
        if unsafe { initialize() } != OK {
            return Err("NVAPI doesn't start");
        }
        Ok(Self { library, unload, enum_gpus, get_display_ids, get_edid, connectors: Vec::new() })
    }

    /// Find the connectors. The driver checks each for this, which mostly took 70 to
    /// 100 ms when measured, and 130 to 190 ms while three other programs did the same.
    /// Now and then it took much longer, up to 6 s, and it isn't known why. Other
    /// programs' pictures didn't have to wait for it.
    pub fn search(&mut self) -> Result<(), NvError> {
        self.connectors.clear();
        for gpu in self.gpus()? {
            let displays = self.display_ids(gpu, MANY_CONNECTORS)?;
            self.connectors.extend(displays.iter().map(|display| (gpu, display.id)));
        }
        Ok(())
    }

    /// What the displays at the connectors say about themselves. Takes about a
    /// third of a millisecond for each connector. Reading it from the display would
    /// take many times as long, so the driver has it at hand, and a headset that is
    /// in use isn't disturbed.
    pub fn displays(&self) -> Vec<Edid> {
        self.connectors.iter().filter_map(|&(gpu, id)| Edid::parse(&self.edid(gpu, id)?)).collect()
    }

    fn gpus(&self) -> Result<Vec<Gpu>, NvError> {
        let mut gpus = [null_mut(); MOST_CARDS];
        let mut count = 0;
        // SAFETY: the array has the length that NVAPI asks for (`NVAPI_MAX_PHYSICAL_GPUS`).
        let status = unsafe { (self.enum_gpus)(gpus.as_mut_ptr(), &mut count) };
        if status == NO_CARD {
            return Ok(Vec::new());
        }
        check("listing the graphics cards", status)?;
        Ok(gpus[..(count as usize).min(MOST_CARDS)].to_vec())
    }

    /// The connectors of a card. `room` is a guess how many there are at most.
    ///
    /// The number could be asked for first. But the driver goes through all the
    /// connectors for that too, so it would take twice as long.
    fn display_ids(&self, gpu: Gpu, room: u32) -> Result<Vec<DisplayId>, NvError> {
        let mut room = room;
        loop {
            let mut ids = vec![DisplayId { version: DisplayId::VERSION, connector: 0, id: 0, flags: 0 }; room as usize];
            let mut count = room;
            // SAFETY: the array has `count` elements, and each says which version it is.
            let status = unsafe { (self.get_display_ids)(gpu, ids.as_mut_ptr(), &mut count) };
            if status == TOO_SMALL && (room + 1..1 << 12).contains(&count) {
                room = count;
                continue;
            }
            check("listing the connectors", status)?;
            ids.truncate(count as usize);
            return Ok(ids);
        }
    }

    /// A display's identification data. `None` when nothing is connected.
    fn edid(&self, gpu: Gpu, id: u32) -> Option<Vec<u8>> {
        let first = self.edid_page(gpu, id, 0)?;
        let mut data = first.data.to_vec();
        // The block that names the housing can be on a later page. 32 KiB is the
        // most that the standard allows.
        let length = (first.length as usize).min(1 << 15);
        while data.len() < length {
            let page = self.edid_page(gpu, id, data.len() as u32).filter(|page| page.edition == first.edition)?;
            data.extend(page.data);
        }
        data.truncate(length);
        Some(data)
    }

    fn edid_page(&self, gpu: Gpu, id: u32, offset: u32) -> Option<EdidPage> {
        let mut page = EdidPage { version: EdidPage::VERSION, data: [0; EdidPage::SIZE], length: 0, edition: 0, offset };
        // SAFETY: the structure says which version it is, and with that how long.
        let status = unsafe { (self.get_edid)(gpu, id, &mut page) };
        (status == OK).then_some(page)
    }
}

impl Drop for NvApi {
    fn drop(&mut self) {
        // SAFETY: matches the start in `set_up`. Nothing of the library is used
        // after this. NVAPI counts its users, so others in this process keep it.
        unsafe {
            (self.unload)();
            drop_library(self.library);
        }
    }
}

/// # Safety
///
/// Nothing of the library may be used after this.
unsafe fn drop_library(library: HMODULE) {
    // SAFETY: as demanded. If it fails the library stays loaded, which harms nobody.
    unsafe { FreeLibrary(library) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_nvidias_sizes() {
        assert_eq!((size_of::<DisplayId>(), size_of::<EdidPage>()), (16, 272));
        assert_eq!((DisplayId::VERSION, EdidPage::VERSION), (0x0003_0010, 0x0003_0110));
    }

    #[test]
    fn nvidias_driver_lists_its_displays() {
        let mut api = match NvApi::load() {
            Ok(api) => api,
            Err(reason) => return eprintln!("skipped: {reason}"),
        };
        api.search().unwrap();
        let displays = api.displays();
        assert!(displays.len() <= api.connectors.len());
        assert_eq!(api.displays(), displays, "asked again, nothing has changed");
        // A bad guess only costs time.
        for gpu in api.gpus().unwrap() {
            let ids = |room| api.display_ids(gpu, room).unwrap().iter().map(|display| display.id).collect::<Vec<u32>>();
            assert_eq!(ids(1), ids(MANY_CONNECTORS));
        }
    }
}
