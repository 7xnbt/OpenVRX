//! Tells a graphics card from what Windows lists for the monitors that a
//! program makes up, such as those for streaming the desktop.
//!
//! Such an "indirect display" is an adapter of its own, with another LUID, but
//! it carries the name, the numbers and the memory of the card that draws for
//! it.  Only the graphics kernel says which of the two is the card.

use std::ffi::c_void;

use windows::core::{s, w, PCSTR};
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// `KMTQAITYPE_ADAPTERTYPE`
const ADAPTER_TYPE: i32 = 15;
/// `D3DKMT_ADAPTERTYPE::IndirectDisplayDevice`
const INDIRECT_DISPLAY: u32 = 1 << 6;

/// `D3DKMT_OPENADAPTERFROMLUID`
#[repr(C)]
struct Open {
    luid: LUID,
    adapter: u32,
}

/// `D3DKMT_QUERYADAPTERINFO`
#[repr(C)]
struct Query {
    adapter: u32,
    kind: i32,
    data: *mut c_void,
    size: u32,
}

/// `D3DKMT_CLOSEADAPTER`
#[repr(C)]
struct Close {
    adapter: u32,
}

/// Whether the adapter only stands for monitors a program makes up.  `false`
/// also when Windows doesn't say.
pub(super) fn stands_for_made_up_monitors(luid: LUID) -> bool {
    adapter_type(luid)
        .inspect_err(|why| tracing::debug!("Windows doesn't say what kind of graphics card this is: {why}"))
        .is_ok_and(|kind| kind & INDIRECT_DISPLAY != 0)
}

/// The flags of `D3DKMT_ADAPTERTYPE`.  The functions are documented for
/// drivers' headers only, so they are looked up by name.
fn adapter_type(luid: LUID) -> Result<u32, String> {
    let answered = |status: i32| if status == 0 { Ok(()) } else { Err(format!("status {:#010x}", status as u32)) };
    // SAFETY: gdi32 is part of every Windows and stays loaded; the functions
    // have had these signatures since Windows 8.  Each gets a structure of its
    // own that lives until it returns, and the adapter is closed again.
    unsafe {
        let gdi = LoadLibraryW(w!("gdi32.dll")).map_err(|e| e.to_string())?;
        let open: unsafe extern "system" fn(*mut Open) -> i32 = std::mem::transmute(find(gdi, s!("D3DKMTOpenAdapterFromLuid"))?);
        let query: unsafe extern "system" fn(*mut Query) -> i32 = std::mem::transmute(find(gdi, s!("D3DKMTQueryAdapterInfo"))?);
        let close: unsafe extern "system" fn(*const Close) -> i32 = std::mem::transmute(find(gdi, s!("D3DKMTCloseAdapter"))?);
        let mut opened = Open { luid, adapter: 0 };
        answered(open(&mut opened))?;
        let mut kind = 0u32;
        let asked = query(&mut Query { adapter: opened.adapter, kind: ADAPTER_TYPE, data: (&raw mut kind).cast(), size: size_of::<u32>() as u32 });
        let closed = close(&Close { adapter: opened.adapter });
        answered(asked)?;
        answered(closed)?;
        Ok(kind)
    }
}

/// A function of `gdi32.dll`.
///
/// # Safety
/// `gdi` must be a loaded library.
unsafe fn find(gdi: HMODULE, name: PCSTR) -> Result<unsafe extern "system" fn() -> isize, String> {
    GetProcAddress(gdi, name).ok_or_else(|| "this Windows is too old to tell".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::cards;

    /// Only looks.
    #[test]
    fn windows_says_what_kind_every_card_is() {
        for card in cards().expect("Windows lists its graphics cards") {
            let kind = adapter_type(crate::gpu::luid_from_u64(card.luid)).expect("Windows says it");
            assert_eq!(kind & INDIRECT_DISPLAY != 0, card.made_up, "{card:?}");
        }
        // An adapter that isn't there is no reason to stop.
        assert!(adapter_type(LUID { LowPart: 1, HighPart: -1 }).is_err());
        assert!(!stands_for_made_up_monitors(LUID { LowPart: 1, HighPart: -1 }));
    }
}
