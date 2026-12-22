//! Fixed foveated rendering for programs that draw with Direct3D 11, with
//! NVIDIA's variable rate shading ([`super::nvapi`]).
//!
//! A shading rate image covers one render target, and the program binds
//! many: shadow maps, reflections, the eyes' pictures, the window on the
//! desktop.  So OpenVRX has to see which one it binds, the way tools like
//! vrperfkit do: it puts its own functions in place of the immediate
//! context's `OMSetRenderTargets`, `OMSetRenderTargetsAndUnorderedAccessViews`
//! and `ClearState`.  Each calls the original first, and then, for a target
//! with the size of an eye's texture, has the edges shaded coarser; for any
//! other, every pixel again.
//!
//! Nothing of this happens before the user switches foveation on, and the
//! driver says that the card can shade at variable rates.  Then:
//!
//! * the library that holds these functions is pinned, so it stays loaded
//!   until the program ends, also after the OpenVR or OpenXR loader lets
//!   go of it: a call that is under way, or a table that someone else
//!   copied, never runs into code that is gone;
//! * the device's immediate context's table of functions (every device has
//!   its own) gets the new functions;
//! * when foveation is switched off, OpenVRX lets go of the device (its
//!   session ends) or something fails, the driver is told to shade every
//!   pixel at the next bind on the thread that draws, and then the original
//!   functions go back into the table.  If the driver shades every pixel
//!   already, they go back at once;
//! * calls on other contexts (deferred ones, other devices') and from other
//!   threads only pass through;
//! * what fails turns foveation off for the rest of the program's run and
//!   says why once in the log.  A replaced function never panics into the
//!   program.  It waits for OpenVRX's state at most as long as another
//!   thread takes to change it, which never involves Direct3D.
//!
//! Only the device's immediate context is foveated, and one device at a
//! time.  Deferred contexts call the originals.

use std::ffi::c_void;
use std::mem::{offset_of, size_of, transmute};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11DeviceContext_Vtbl, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_UNORDERED_ACCESS, D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RTV_DIMENSION, D3D11_RTV_DIMENSION_TEXTURE2D,
    D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_RTV_DIMENSION_TEXTURE2DMS, D3D11_RTV_DIMENSION_TEXTURE2DMSARRAY,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UINT, DXGI_SAMPLE_DESC};
use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN};
use windows::Win32::System::Memory::{
    VirtualProtect, VirtualQuery, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY,
    PAGE_PROTECTION_FLAGS, PAGE_READWRITE,
};

use super::nvapi::{self, RateView, Vrs, TILE};
use super::{choose, rate_map, sizes, tiles, Bound, Drawn, EyeArea, Foveated, Zones};
use crate::connection::lock;

type SetTargets = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void, *mut c_void);
type SetTargetsAndViews = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void, *mut c_void, u32, u32, *const *mut c_void, *const u32);
type ClearState = unsafe extern "system" fn(*mut c_void);

/// `D3D11_KEEP_RENDER_TARGETS_AND_DEPTH_STENCIL`: the targets stay.
const KEEP_TARGETS: u32 = u32::MAX;
/// `D3D11_SIMULTANEOUS_RENDER_TARGET_COUNT`.
const MOST_TARGETS: u32 = 8;

/// Which of the replaced functions.
const SET_TARGETS: usize = 0;
const SET_TARGETS_AND_VIEWS: usize = 1;
const CLEAR_STATE: usize = 2;
/// Tables of functions that can be changed.  Each device's immediate
/// context has a table of its own (seen with NVIDIA's driver), and a
/// program rarely makes more than one or two devices.
const MOST_TABLES: usize = 16;

/// A table of functions that was changed, and the functions that were in
/// it.  The originals are there before the table is.
struct Changed {
    table: AtomicUsize,
    originals: [AtomicUsize; 3],
}

impl Changed {
    const fn new() -> Self {
        Self { table: AtomicUsize::new(0), originals: [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)] }
    }
}

static CHANGED: [Changed; MOST_TABLES] = [const { Changed::new() }; MOST_TABLES];
/// Taken while a table is changed.
static CHANGING: Mutex<()> = Mutex::new(());
/// Why foveation stopped working in this program; it isn't tried again.
static GAVE_UP: Mutex<Option<String>> = Mutex::new(None);

/// The original of one of the replaced functions, for `context`.
///
/// A table that someone else copied from a changed one isn't known; its
/// entry came from a table of the same Direct3D, so the first known
/// original is used then.  There always is one: the replacements are only
/// in tables after an original was noted.
fn original_of(context: *mut c_void, which: usize) -> Option<usize> {
    // SAFETY: the replacements are only called with live contexts.
    let table = unsafe { table_of(context) } as usize;
    let known = || CHANGED.iter().filter(|changed| changed.table.load(Ordering::Acquire) != 0);
    let mine = known().find(|changed| changed.table.load(Ordering::Acquire) == table);
    mine.or_else(|| known().next()).map(|changed| changed.originals[which].load(Ordering::Acquire)).filter(|original| *original != 0)
}

/// The foveated context's state.  Nobody calls Direct3D while holding it,
/// except the replaced functions on the thread the program draws on.
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

/// What the driver was last told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applied {
    /// Nothing that can still be relied on.
    Unknown,
    /// This map, or none.
    Known(Option<usize>),
}

/// The foveated context.
struct Active {
    context: ID3D11DeviceContext,
    vrs: &'static Vrs,
    /// Sizes of the eyes' textures, and the map for each.
    sizes: Vec<[u32; 2]>,
    maps: Vec<RateView>,
    /// Maps the driver may still use, until it is told something new.
    retired: Vec<RateView>,
    applied: Applied,
    /// What the program has drawn into since the textures have these sizes.
    drawn: Drawn,
    /// Why it stopped working.
    broken: Option<String>,
    /// Its device is gone from OpenVRX: turn foveation off at the next bind
    /// and forget it.
    leaving: bool,
}

// SAFETY: COM objects of a free-threaded Direct3D 11 device; the context is
// only used by the replaced functions, on the thread the program draws on.
unsafe impl Send for Active {}

impl Active {
    /// Nothing is foveated any more, or ever again.
    fn is_idle(&self) -> bool {
        self.leaving || self.sizes.is_empty() || self.broken.is_some()
    }

    /// Tell the driver what to use for the target that was bound.  Called
    /// where the program draws.
    fn apply(&mut self, wanted: Option<usize>) {
        if self.applied == Applied::Known(wanted) || self.broken.is_some() {
            return;
        }
        if let Some(map) = wanted.and_then(|index| self.maps.get_mut(index)) {
            // SAFETY: the program is in the middle of a call on this
            // context, so nobody else uses it.
            unsafe { map.upload(&self.context) };
        }
        let map = wanted.and_then(|index| self.maps.get(index));
        // SAFETY: as above.
        match unsafe { self.vrs.enable(&self.context, map) } {
            Ok(()) => {
                self.applied = Applied::Known(wanted);
                self.retired.clear();
            }
            Err(why) => {
                tracing::error!("fixed foveated rendering stops: {why}");
                // SAFETY: as above.
                if map.is_some() && unsafe { self.vrs.enable(&self.context, None) }.is_ok() {
                    self.applied = Applied::Known(None);
                }
                self.broken = Some(why);
            }
        }
    }
}

/// Foveation for one Direct3D 11 device.  Making one changes nothing yet.
pub struct Foveation {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    wanted: Mutex<Wanted>,
}

#[derive(Default)]
struct Wanted {
    strength: f32,
    /// The areas the maps in use were made for.
    eyes: [Option<EyeArea>; 2],
    /// What came of making them; `On` if they are in use.
    outcome: Option<Foveated>,
    /// The log says that only a part is foveated.
    told_partial: bool,
}

// SAFETY: COM objects of a free-threaded device; the context is not used
// from here.
unsafe impl Send for Foveation {}
// SAFETY: as above.
unsafe impl Sync for Foveation {}

impl Foveation {
    /// For a device and its immediate context.
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Self {
        Self { device: device.clone(), context: context.clone(), wanted: Mutex::default() }
    }

    /// The user's strength (0 is off) and where an eye's picture is.  Call
    /// it for each eye whenever the program hands over its pictures; it only
    /// changes something when either has changed.
    pub fn update(&self, strength: f32, eye: EyeArea) -> Foveated {
        let mut wanted = lock(&self.wanted);
        let index = eye.eye.min(1);
        let broken = self.broken();
        let unchanged = wanted.strength == strength && wanted.eyes[index].is_some_and(|used| used.same_tiles(&eye, TILE));
        let made = match (&wanted.outcome, broken) {
            (Some(outcome), None) if unchanged => outcome.clone(),
            (_, broken) => self.change(&mut wanted, strength, eye, broken),
        };
        if made != Foveated::On {
            return made;
        }
        // Whether it does anything depends on what the program draws into.
        let active = lock(&ACTIVE);
        let Some(drawn) = active.as_ref().filter(|active| active.context == self.context).map(|active| active.drawn) else {
            return Foveated::Waiting;
        };
        drop(active);
        if drawn.is_partial() && !wanted.told_partial {
            wanted.told_partial = true;
            tracing::info!("the program draws a part of its pictures for both eyes at once; that part keeps every pixel");
        }
        drawn.outcome(Instant::now())
    }

    /// Have maps used for another strength or area.
    fn change(&self, wanted: &mut Wanted, strength: f32, eye: EyeArea, broken: Option<String>) -> Foveated {
        wanted.strength = strength;
        wanted.eyes[eye.eye.min(1)] = Some(eye);
        let outcome = match (Zones::for_strength(strength), broken) {
            (None, _) => {
                self.stop();
                Foveated::Off
            }
            (Some(_), Some(why)) => Foveated::Unavailable(why),
            (Some(zones), None) => {
                let eyes: Vec<EyeArea> = wanted.eyes.iter().flatten().copied().collect();
                let made = if self.refill(&zones, &eyes) { Ok(()) } else { self.start(&zones, &eyes) };
                match made {
                    Ok(()) => Foveated::On,
                    Err(why) => {
                        self.stop();
                        Foveated::Unavailable(why)
                    }
                }
            }
        };
        wanted.outcome = Some(outcome.clone());
        outcome
    }

    /// Why foveation stopped working for this device, if it did.
    fn broken(&self) -> Option<String> {
        if let Some(why) = lock(&GAVE_UP).clone() {
            return Some(why);
        }
        let active = ACTIVE.try_lock().ok()?;
        active.as_ref().filter(|active| active.context == self.context).and_then(|active| active.broken.clone())
    }

    /// Put other rates into the maps in use, from the next bind on.  `false`
    /// when there are none, or `eyes` need maps of other sizes.
    fn refill(&self, zones: &Zones, eyes: &[EyeArea]) -> bool {
        let sizes = sizes(eyes);
        let rates: Vec<_> = sizes.iter().map(|size| rates(*size, eyes, zones)).collect();
        let mut active = lock(&ACTIVE);
        let Some(active) = active.as_mut().filter(|active| active.context == self.context && !active.is_idle() && active.sizes == sizes) else {
            return false;
        };
        for (map, (bytes, pitch)) in active.maps.iter_mut().zip(rates) {
            map.change(bytes, pitch);
        }
        // The map the driver uses is told again, with its new rates.
        if active.applied != Applied::Known(None) {
            active.applied = Applied::Unknown;
        }
        true
    }

    /// Make maps for `eyes` and have them used.
    fn start(&self, zones: &Zones, eyes: &[EyeArea]) -> Result<(), String> {
        if let Some(why) = lock(&GAVE_UP).clone() {
            return Err(why);
        }
        let vrs = nvapi::vrs()?;
        vrs.supports(&self.device)?;
        install(&self.context)?;
        let sizes = sizes(eyes);
        let maps = sizes.iter().map(|size| self.map(vrs, *size, eyes, zones)).collect::<Result<Vec<_>, _>>()?;
        let mut active = lock(&ACTIVE);
        if active.as_ref().is_some_and(|other| other.leaving && other.context != self.context) {
            // A device OpenVRX let go of, which hasn't bound a target since,
            // and may never again.  Its driver may still use the maps, so
            // they are never freed: a few bytes for each tile.
            if let Some(Active { maps, retired, context, .. }) = active.take() {
                std::mem::forget(maps);
                std::mem::forget(retired);
                restore(&context);
            }
        }
        match active.as_mut() {
            Some(other) if other.context != self.context => {
                Err("the program draws with a second Direct3D 11 device; only the first one is foveated".into())
            }
            Some(active) => {
                let old = std::mem::replace(&mut active.maps, maps);
                active.retired.extend(old);
                active.sizes = sizes;
                active.applied = Applied::Unknown;
                active.drawn = Drawn::new(Instant::now());
                active.leaving = false;
                Ok(())
            }
            None => {
                *active = Some(Active {
                    context: self.context.clone(),
                    vrs,
                    sizes,
                    maps,
                    retired: Vec::new(),
                    applied: Applied::Unknown,
                    drawn: Drawn::new(Instant::now()),
                    broken: None,
                    leaving: false,
                });
                Ok(())
            }
        }
    }

    /// Shade every pixel again, from the next bind on.
    fn stop(&self) {
        let mut active = lock(&ACTIVE);
        if let Some(mine) = active.as_mut().filter(|active| active.context == self.context) {
            let old = std::mem::take(&mut mine.maps);
            mine.retired.extend(old);
            mine.sizes.clear();
            if mine.broken.is_none() {
                finish_if_off(&mut active);
            }
        }
    }

    /// The rate map for targets of `size`, ready for the driver.
    fn map(&self, vrs: &Vrs, size: [u32; 2], eyes: &[EyeArea], zones: &Zones) -> Result<RateView, String> {
        let [width, height] = tiles(size, TILE);
        let (bytes, pitch) = rates(size, eyes, zones);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8_UINT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: plain call whose result is checked.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|error| format!("Direct3D 11 can't make a shading rate texture of {width}×{height}: {error}"))?;
        let texture = texture.ok_or("Direct3D 11 made no shading rate texture")?;
        vrs.view(&self.device, texture, bytes, pitch)
    }
}

/// The bytes of the rate map for targets of `size`, and how many are in a row.
fn rates(size: [u32; 2], eyes: &[EyeArea], zones: &Zones) -> (Vec<u8>, u32) {
    (rate_map(size, TILE, eyes, zones).into_iter().map(|rate| rate as u8).collect(), tiles(size, TILE)[0])
}

impl Drop for Foveation {
    fn drop(&mut self) {
        let mut active = lock(&ACTIVE);
        let Some(mine) = active.as_mut().filter(|active| active.context == self.context) else { return };
        let old = std::mem::take(&mut mine.maps);
        mine.retired.extend(old);
        mine.sizes.clear();
        mine.leaving = true;
        finish_if_off(&mut active);
    }
}

/// Forget the foveated context and put the originals back, if the driver
/// shades every pixel already.  Otherwise only the thread that draws may
/// tell it so; its next bind does, and then finishes.
fn finish_if_off(active: &mut Option<Active>) {
    if active.as_ref().is_some_and(|state| state.applied == Applied::Known(None)) {
        finish(active);
    }
}

/// Forget the foveated context and put the originals back.
fn finish(active: &mut Option<Active>) {
    if let Some(state) = active.take() {
        if let Some(why) = &state.broken {
            *lock(&GAVE_UP) = Some(why.clone());
        }
        if state.applied != Applied::Known(None) {
            tracing::warn!("NVIDIA's driver may still shade some pixels coarser until the program binds other targets");
        }
        restore(&state.context);
    }
}

/// Number of a function in the table of `ID3D11DeviceContext`.
const fn slot(offset: usize) -> usize {
    offset / size_of::<usize>()
}

/// Where the functions are replaced: the number of the entry in the table
/// and the replacement.
fn replacements() -> [(usize, usize); 3] {
    [
        (slot(offset_of!(ID3D11DeviceContext_Vtbl, OMSetRenderTargets)), set_targets as SetTargets as usize),
        (slot(offset_of!(ID3D11DeviceContext_Vtbl, OMSetRenderTargetsAndUnorderedAccessViews)), set_targets_and_views as SetTargetsAndViews as usize),
        (slot(offset_of!(ID3D11DeviceContext_Vtbl, ClearState)), clear_state as ClearState as usize),
    ]
}

/// The table of functions of a COM object.
///
/// # Safety
/// `object` must be a live COM object.
unsafe fn table_of(object: *mut c_void) -> *mut usize {
    // SAFETY: a COM object begins with the address of its table.
    unsafe { *(object as *const *mut usize) }
}

/// An entry of a table of `ID3D11DeviceContext`.
///
/// # Safety
/// `table` must be such a table; its entries are aligned.
unsafe fn entry<'a>(table: *mut usize, index: usize) -> &'a AtomicUsize {
    // SAFETY: passed on to the caller.
    unsafe { AtomicUsize::from_ptr(table.add(index)) }
}

/// Put the new functions in the table of `context`.  Says whether any wasn't
/// there already.
fn install(context: &ID3D11DeviceContext) -> Result<bool, String> {
    let _changing = lock(&CHANGING);
    // SAFETY: the context is live.
    let table = unsafe { table_of(context.as_raw()) };
    let known = CHANGED.iter().find(|changed| changed.table.load(Ordering::Acquire) == table as usize);
    let changed = known.or_else(|| CHANGED.iter().find(|changed| changed.table.load(Ordering::Acquire) == 0));
    let changed = changed.ok_or("the program has made too many Direct3D 11 devices")?;
    pin_library()?;
    // Note the originals before any replacement can be called.
    for (which, (index, replacement)) in replacements().iter().enumerate() {
        // SAFETY: it is the table of an `ID3D11DeviceContext`.
        let current = unsafe { entry(table, *index) }.load(Ordering::Acquire);
        let original = if current == *replacement { original_of(context.as_raw(), which) } else { Some(current) };
        let original = original.ok_or("the table of Direct3D 11's functions has OpenVRX's in it already, without the originals")?;
        changed.originals[which].store(original, Ordering::Release);
    }
    changed.table.store(table as usize, Ordering::Release);
    let mut replaced = false;
    for (index, replacement) in replacements() {
        // SAFETY: as above.
        let entry = unsafe { entry(table, index) };
        if entry.load(Ordering::Acquire) != replacement {
            // SAFETY: as above.
            unsafe { replace(entry.as_ptr(), replacement) }?;
            replaced = true;
        }
    }
    if replaced {
        tracing::info!("OpenVRX watches which render targets the program binds, for fixed foveated rendering");
    }
    Ok(replaced)
}

/// Put the original functions back into the table of `context`.
///
/// Only entries that still hold OpenVRX's functions are changed: one that
/// another program put in place since stays, and calls OpenVRX's, which only
/// pass the call on.  The originals stay noted for calls that are under way,
/// and the library stays loaded, so those finish as well.
fn restore(context: &ID3D11DeviceContext) {
    let _changing = lock(&CHANGING);
    // SAFETY: the context is live.
    let table = unsafe { table_of(context.as_raw()) };
    let Some(changed) = CHANGED.iter().find(|changed| changed.table.load(Ordering::Acquire) == table as usize) else { return };
    let mut all = true;
    for (which, (index, replacement)) in replacements().into_iter().enumerate() {
        // SAFETY: it is the table of an `ID3D11DeviceContext`.
        let entry = unsafe { entry(table, index) };
        let original = changed.originals[which].load(Ordering::Acquire);
        if entry.load(Ordering::Acquire) == replacement && original != 0 {
            // SAFETY: as above.
            if let Err(why) = unsafe { replace(entry.as_ptr(), original) } {
                tracing::warn!("a function of Direct3D 11 stays replaced, and only passes calls on: {why}");
                all = false;
            }
        }
    }
    if all {
        tracing::info!("OpenVRX no longer watches the program's render targets");
    }
}

/// Keep the library with the replacements loaded until the program ends.
fn pin_library() -> Result<(), String> {
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
    // SAFETY: with FROM_ADDRESS the name is an address in the library.
    unsafe { GetModuleHandleExW(flags, PCWSTR(set_targets as SetTargets as usize as *const u16), &mut module) }
        .map_err(|error| format!("OpenVRX's library can't be kept loaded: {error}"))
}

/// Write `value` into a read-only table entry.
///
/// # Safety
/// `entry` must be an aligned entry of a table of functions.
unsafe fn replace(entry: *mut usize, value: usize) -> Result<(), String> {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: plain call that fills the structure.
    if unsafe { VirtualQuery(Some(entry as *const c_void), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        return Err("the table of Direct3D 11's functions can't be looked at".into());
    }
    // Code on the same page must stay executable meanwhile.
    let executable = [PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY].iter().any(|flag| info.Protect.0 & flag.0 != 0);
    let writable = if executable { PAGE_EXECUTE_READWRITE } else { PAGE_READWRITE };
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: changes the protection of one entry's page.
    unsafe { VirtualProtect(entry as *const c_void, size_of::<usize>(), writable, &mut old) }
        .map_err(|error| format!("the table of Direct3D 11's functions can't be changed: {error}"))?;
    // SAFETY: the entry is aligned and writable now.  Other threads read
    // either the old or the new value.
    unsafe { AtomicUsize::from_ptr(entry) }.store(value, Ordering::Release);
    let mut ignored = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: as above.
    if let Err(error) = unsafe { VirtualProtect(entry as *const c_void, size_of::<usize>(), old, &mut ignored) } {
        tracing::warn!(%error, "the table of Direct3D 11's functions stays writable");
    }
    Ok(())
}

/// Where a view of `dimension` draws: its mip level and how many slices.
/// `None` for anything but 2D textures.
fn reach(dimension: D3D11_RTV_DIMENSION, desc: &D3D11_RENDER_TARGET_VIEW_DESC) -> Option<(u32, u32)> {
    // SAFETY: the dimension says which member of the union is valid.
    unsafe {
        match dimension {
            D3D11_RTV_DIMENSION_TEXTURE2D => Some((desc.Anonymous.Texture2D.MipSlice, 1)),
            D3D11_RTV_DIMENSION_TEXTURE2DMS => Some((0, 1)),
            D3D11_RTV_DIMENSION_TEXTURE2DARRAY => Some((desc.Anonymous.Texture2DArray.MipSlice, desc.Anonymous.Texture2DArray.ArraySize)),
            D3D11_RTV_DIMENSION_TEXTURE2DMSARRAY => Some((0, desc.Anonymous.Texture2DMSArray.ArraySize)),
            _ => None,
        }
    }
}

/// The size of a mip level of a texture.
fn mip_size(size: [u32; 2], mip: u32) -> [u32; 2] {
    size.map(|side| side.checked_shr(mip).unwrap_or(0).max(1))
}

/// What the first of the targets that were bound is.
///
/// # Safety
/// `views` must point to `count` render target views or nulls.
unsafe fn bound(count: u32, views: *const *mut c_void) -> Option<Bound> {
    if views.is_null() || count == 0 {
        return None;
    }
    // SAFETY: passed on to the caller.
    let views = unsafe { std::slice::from_raw_parts(views, count.min(MOST_TARGETS) as usize) };
    let first = views.iter().find(|view| !view.is_null())?;
    // SAFETY: it is a live view; plain COM calls.
    unsafe {
        let view = ID3D11RenderTargetView::from_raw_borrowed(first)?;
        let mut desc = D3D11_RENDER_TARGET_VIEW_DESC::default();
        view.GetDesc(&mut desc);
        let (mip, layers) = reach(desc.ViewDimension, &desc)?;
        let texture: ID3D11Texture2D = view.GetResource().ok()?.cast().ok()?;
        let mut texture_desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut texture_desc);
        Some(Bound { size: mip_size([texture_desc.Width, texture_desc.Height], mip), layers })
    }
}

/// After the program bound render targets on `context`.
///
/// # Safety
/// As for [`bound`].
unsafe fn after_binding(context: *mut c_void, count: u32, views: *const *mut c_void) {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut active) = ACTIVE.lock() else { return };
        let Some(state) = active.as_mut().filter(|state| state.context.as_raw() == context) else { return };
        if state.is_idle() {
            // Off: tell the driver, then put the originals back.
            state.apply(None);
            finish(&mut active);
            return;
        }
        // SAFETY: passed on to the caller.
        let bound = unsafe { bound(count, views) };
        state.apply(choose(&state.sizes, bound));
        state.drawn.note(&state.sizes, bound, matches!(state.applied, Applied::Known(Some(_))));
    }));
    if result.is_err() {
        // Not again: the state may be anything now.  Every pixel is shaded
        // from here on, as far as the driver still listens.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let mut active = lock(&ACTIVE);
            ACTIVE.clear_poison();
            if let Some(state) = active.as_mut() {
                let why = "OpenVRX made a mistake while looking at a render target";
                tracing::error!("fixed foveated rendering stops: {why}");
                if state.context.as_raw() == context {
                    // SAFETY: the program is in the middle of a call on this
                    // context.
                    let _ = unsafe { state.vrs.enable(&state.context, None) };
                    state.applied = Applied::Known(None);
                }
                state.broken = Some(why.into());
                restore(&state.context);
            }
        }));
    }
}

/// Replaces `ID3D11DeviceContext::OMSetRenderTargets`.
unsafe extern "system" fn set_targets(context: *mut c_void, count: u32, views: *const *mut c_void, depth: *mut c_void) {
    let Some(original) = original_of(context, SET_TARGETS) else { return };
    // SAFETY: noted before this function was put in the table.
    let original = unsafe { transmute::<usize, SetTargets>(original) };
    // SAFETY: the program's own call, passed on unchanged; then the views
    // are those it passed.
    unsafe {
        original(context, count, views, depth);
        after_binding(context, count, views);
    }
}

/// Replaces `ID3D11DeviceContext::OMSetRenderTargetsAndUnorderedAccessViews`.
unsafe extern "system" fn set_targets_and_views(
    context: *mut c_void,
    count: u32,
    views: *const *mut c_void,
    depth: *mut c_void,
    first_slot: u32,
    unordered_count: u32,
    unordered: *const *mut c_void,
    initial_counts: *const u32,
) {
    let Some(original) = original_of(context, SET_TARGETS_AND_VIEWS) else { return };
    // SAFETY: as in `set_targets`.
    let original = unsafe { transmute::<usize, SetTargetsAndViews>(original) };
    // SAFETY: as in `set_targets`.
    unsafe {
        original(context, count, views, depth, first_slot, unordered_count, unordered, initial_counts);
        if count != KEEP_TARGETS {
            after_binding(context, count, views);
        }
    }
}

/// Replaces `ID3D11DeviceContext::ClearState`.
unsafe extern "system" fn clear_state(context: *mut c_void) {
    let Some(original) = original_of(context, CLEAR_STATE) else { return };
    // SAFETY: as in `set_targets`.
    let original = unsafe { transmute::<usize, ClearState>(original) };
    // SAFETY: the program's own call, passed on unchanged.
    unsafe { original(context) };
    // Whatever the driver does with its shading rates here, they are told
    // again at the next bind.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Ok(mut active) = ACTIVE.lock() {
            if let Some(state) = active.as_mut().filter(|state| state.context.as_raw() == context) {
                state.applied = Applied::Unknown;
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, D3D11_CREATE_DEVICE_FLAG, D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE3D, D3D11_SDK_VERSION,
        D3D11_TEX2D_ARRAY_RTV, D3D11_TEX2D_RTV,
    };

    fn desc(dimension: D3D11_RTV_DIMENSION, anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0) -> D3D11_RENDER_TARGET_VIEW_DESC {
        D3D11_RENDER_TARGET_VIEW_DESC { ViewDimension: dimension, Anonymous: anonymous, ..Default::default() }
    }

    #[test]
    fn views_of_one_slice_count_and_others_dont() {
        let plain = desc(D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 1 } });
        assert_eq!(reach(plain.ViewDimension, &plain), Some((1, 1)));
        let both = D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: 0, ArraySize: 2 };
        let both = desc(D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: both });
        assert_eq!(reach(both.ViewDimension, &both), Some((0, 2)));
        let one = D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: 1, ArraySize: 1 };
        let one = desc(D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: one });
        let bound = reach(one.ViewDimension, &one).map(|(mip, layers)| Bound { size: mip_size([2016, 2240], mip), layers });
        assert_eq!(choose(&[[2016, 2240]], bound), Some(0), "one slice of an array");
        let volume = desc(D3D11_RTV_DIMENSION_TEXTURE3D, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } });
        assert_eq!(reach(volume.ViewDimension, &volume), None);
    }

    #[test]
    fn smaller_mip_levels_are_other_targets() {
        assert_eq!(mip_size([2016, 2240], 0), [2016, 2240]);
        assert_eq!(mip_size([2016, 2240], 1), [1008, 1120]);
        assert_eq!(mip_size([3, 1], 5), [1, 1]);
        assert_eq!(mip_size([3, 1], 40), [1, 1]);
    }

    #[test]
    fn the_functions_are_replaced_once_and_the_originals_come_back() {
        // Direct3D's own software device: no graphics card is needed.
        let mut device = None;
        // SAFETY: plain call whose result is checked.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        }
        .expect("a software device");
        // SAFETY: as above.
        let context = unsafe { device.expect("a device").GetImmediateContext() }.expect("its context");
        // SAFETY: the context is live, and nobody else uses it.
        let entries = || replacements().map(|(index, _)| unsafe { entry(table_of(context.as_raw()), index) }.load(Ordering::Acquire));
        let originals = entries();
        assert_eq!(install(&context), Ok(true));
        assert_eq!(entries(), replacements().map(|(_, replacement)| replacement));
        assert_eq!(install(&context), Ok(false), "nothing to do, and nothing for the log");
        restore(&context);
        assert_eq!(entries(), originals);
        assert_eq!(install(&context), Ok(true));
        restore(&context);
    }

    #[test]
    fn the_replaced_functions_are_where_direct3d_has_them() {
        // The order of `ID3D11DeviceContext`'s methods in d3d11.h.
        assert_eq!(slot(offset_of!(ID3D11DeviceContext_Vtbl, OMSetRenderTargets)), 33);
        assert_eq!(slot(offset_of!(ID3D11DeviceContext_Vtbl, OMSetRenderTargetsAndUnorderedAccessViews)), 34);
        assert_eq!(slot(offset_of!(ID3D11DeviceContext_Vtbl, ClearState)), 110);
    }
}
