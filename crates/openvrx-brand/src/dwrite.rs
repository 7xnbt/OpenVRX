//! Windows' fonts by name, through DirectWrite.
//!
//! GDI splits a family into groups of four styles ("Segoe UI", "Segoe UI
//! Light", "Segoe UI Semibold", …).  DirectWrite knows the family with all
//! its weights, which is what an interface needs, and which file each of them
//! is in.

use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt as _;
use std::path::PathBuf;

use windows::core::{w, Error, Interface as _, Result as WinResult, PCWSTR};
use windows::Win32::Foundation::{BOOL, E_FAIL};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFont, IDWriteFontCollection, IDWriteFontFile, IDWriteLocalFontFileLoader, IDWriteLocalizedStrings,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
};

/// Where one weight of a family is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FaceFile {
    pub path: PathBuf,
    /// Position in a file that holds several fonts.
    pub index: u32,
}

/// The installed fonts.  With `refresh`, also those installed since this
/// program started, which takes longer.
fn collection(refresh: bool) -> WinResult<IDWriteFontCollection> {
    let mut collection = None;
    // SAFETY: plain COM calls; `collection` outlives the call that fills it.
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        factory.GetSystemFontCollection(&mut collection, BOOL::from(refresh))?;
    }
    collection.ok_or_else(|| Error::from(E_FAIL))
}

/// The English text of a name, or its first one.
fn text(strings: &IDWriteLocalizedStrings) -> WinResult<String> {
    // SAFETY: the buffer has room for the string and its terminator, which is
    // what `GetString` writes.
    unsafe {
        let (mut index, mut exists) = (0, BOOL(0));
        strings.FindLocaleName(w!("en-us"), &mut index, &mut exists)?;
        let index = if exists.as_bool() { index } else { 0 };
        let len = strings.GetStringLength(index)? as usize;
        let mut buffer = vec![0u16; len + 1];
        strings.GetString(index, &mut buffer)?;
        Ok(String::from_utf16_lossy(&buffer[..len]))
    }
}

/// The families that can write Latin text, sorted by name.  A family Windows
/// itself can't open is left out.
pub(crate) fn families() -> Result<Vec<String>, String> {
    let collection = collection(true).map_err(|e| format!("Windows didn't give its list of fonts: {}", e.message()))?;
    let latin = |index: u32| -> WinResult<Option<String>> {
        // SAFETY: plain COM calls on interfaces this thread holds.
        unsafe {
            let family = collection.GetFontFamily(index)?;
            let font = family.GetFirstMatchingFont(DWRITE_FONT_WEIGHT(400), DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            if font.IsSymbolFont().as_bool() {
                return Ok(None);
            }
            for letter in "AZaz09".chars() {
                if !font.HasCharacter(u32::from(letter))?.as_bool() {
                    return Ok(None);
                }
            }
            text(&family.GetFamilyNames()?).map(Some)
        }
    };
    // SAFETY: no preconditions.
    let count = unsafe { collection.GetFontFamilyCount() };
    let mut names: Vec<String> = (0..count).filter_map(|i| latin(i).ok().flatten()).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    Ok(names)
}

/// The files of a family's upright faces nearest to `weights` (400 is
/// regular, 700 bold), in the same order.
pub(crate) fn faces(family: &str, weights: &[u16]) -> Result<Vec<FaceFile>, String> {
    let name: Vec<u16> = family.encode_utf16().chain([0]).collect();
    let find = || -> WinResult<Option<Vec<FaceFile>>> {
        let collection = collection(false)?;
        // SAFETY: plain COM calls; `name` is terminated and outlives them.
        unsafe {
            let (mut index, mut exists) = (0, BOOL(0));
            collection.FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists)?;
            if !exists.as_bool() {
                return Ok(None);
            }
            let family = collection.GetFontFamily(index)?;
            let face = |weight: &u16| {
                let weight = DWRITE_FONT_WEIGHT(i32::from(*weight));
                file_of(&family.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?)
            };
            weights.iter().map(face).collect::<WinResult<Vec<_>>>().map(Some)
        }
    };
    match find() {
        Ok(Some(faces)) => Ok(faces),
        Ok(None) => Err(format!("The font “{family}” isn't installed on this computer.")),
        Err(e) => Err(format!("Windows couldn't open the font “{family}”: {}", e.message())),
    }
}

/// The file a font is in.  Fails for a font that is in no file of this
/// computer, such as one another program made in memory.
fn file_of(font: &IDWriteFont) -> WinResult<FaceFile> {
    // SAFETY: the key belongs to `file`, which lives until the path has been
    // read; the buffer has room for the path and its terminator.
    unsafe {
        let face = font.CreateFontFace()?;
        let (mut count, mut file) = (1, None::<IDWriteFontFile>);
        face.GetFiles(&mut count, Some(&mut file))?;
        let file = file.ok_or_else(|| Error::from(E_FAIL))?;
        let (mut key, mut key_size) = (std::ptr::null_mut::<c_void>(), 0);
        file.GetReferenceKey(&mut key, &mut key_size)?;
        let loader: IDWriteLocalFontFileLoader = file.GetLoader()?.cast()?;
        let len = loader.GetFilePathLengthFromKey(key, key_size)? as usize;
        let mut path = vec![0u16; len + 1];
        loader.GetFilePathFromKey(key, key_size, &mut path)?;
        Ok(FaceFile { path: PathBuf::from(OsString::from_wide(&path[..len])), index: face.GetIndex() })
    }
}
