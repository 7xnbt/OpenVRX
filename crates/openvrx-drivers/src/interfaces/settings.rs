//! `IVRSettings`, in two versions; see [`crate::settings`] for what is in
//! them.

use std::ffi::c_char;

use super::{give, give_text, serve, text, Call};
use crate::driver::Driver;
use crate::openvr::host_side::{Settings002Vtable, Settings003Vtable, This};
use crate::openvr::numbers::{settings_error, settings_error_name};
use crate::settings::{SettingValue, SettingsError};

pub(super) static TABLE_003: Settings003Vtable = Settings003Vtable {
    get_settings_error_name_from_enum: error_name::<3>,
    set_bool: set_bool::<3>,
    set_int32: set_int32::<3>,
    set_float: set_float::<3>,
    set_string: set_string::<3>,
    get_bool: get_bool::<3>,
    get_int32: get_int32::<3>,
    get_float: get_float::<3>,
    get_string: get_string::<3>,
    remove_section: remove_section::<3>,
    remove_key_in_section: remove_key::<3>,
};

pub(super) static TABLE_002: Settings002Vtable = Settings002Vtable {
    get_settings_error_name_from_enum: error_name::<2>,
    sync,
    set_bool: set_bool::<2>,
    set_int32: set_int32::<2>,
    set_float: set_float::<2>,
    set_string: set_string::<2>,
    get_bool: get_bool::<2>,
    get_int32: get_int32::<2>,
    get_float: get_float::<2>,
    get_string: get_string::<2>,
    remove_section: remove_section::<2>,
    remove_key_in_section: remove_key::<2>,
};

/// A function's name with its version, which keeps the versions apart; see
/// [`serve`].
macro_rules! name {
    ($version:ident, $function:literal) => {
        if $version == 2 {
            concat!("IVRSettings_002::", $function)
        } else {
            concat!("IVRSettings_003::", $function)
        }
    };
}

/// Settings that decide how large applications draw.  They are the user's,
/// and SteamVR keeps drivers from changing them too.
fn belongs_to_the_user(section: &str, key: &str) -> bool {
    section.eq_ignore_ascii_case("steamvr")
        && ["maxRecommendedResolution", "supersampleScale", "allowSupersampleFiltering"].iter().any(|name| name.eq_ignore_ascii_case(key))
}

fn code(call: &Call, result: Result<(), SettingsError>) -> i32 {
    match result {
        Ok(()) => settings_error::NONE,
        Err(error) => {
            call.complain(|| error.to_string());
            settings_error::WRITE_FAILED
        }
    }
}

/// Set a setting, or forget it.
///
/// # Safety
/// `section` and `key` must be texts or null, `error` a place or null.
unsafe fn change(call: &Call, section: *const c_char, key: *const c_char, value: Option<SettingValue>, error: *mut i32) {
    let (section, key) = (text(section).unwrap_or_default(), text(key).unwrap_or_default());
    if belongs_to_the_user(&section, &key) {
        call.complain(|| format!("it wants to change `{section}/{key}`, which is up to the user"));
        give(error, settings_error::ACCESS_DENIED);
        return;
    }
    give(error, code(call, call.shared.change_setting(&section, &key, value)));
}

/// Read a setting; `default` with an error when it isn't set.
///
/// # Safety
/// As for [`change`].
unsafe fn get<T>(section: *const c_char, key: *const c_char, error: *mut i32, default: T, find: impl FnOnce(&str, &str) -> Option<T>) -> T {
    let (section, key) = (text(section).unwrap_or_default(), text(key).unwrap_or_default());
    let found = find(&section, &key);
    give(error, if found.is_some() { settings_error::NONE } else { settings_error::UNSET_SETTING_HAS_NO_DEFAULT });
    found.unwrap_or(default)
}

/// A setting that is on or off.  Some drivers read whether they are enabled
/// themselves, and do nothing if SteamVR's settings say they aren't.
fn on_or_off(call: &Call, section: &str, key: &str) -> Option<bool> {
    let its_section = |driver: &&Driver| driver.installed.settings_section().eq_ignore_ascii_case(section);
    if key.eq_ignore_ascii_case("enable") {
        if let Some(driver) = call.shared.drivers.iter().find(its_section) {
            return Some(call.shared.is_enabled(driver));
        }
    }
    call.shared.settings.bool(section, key)
}

// SAFETY, for all functions below: drivers pass texts or null for names, and
// a place or null for the error.

unsafe extern "system" fn error_name<const VERSION: u32>(this: This, error: i32) -> *const c_char {
    serve(this, name!(VERSION, "GetSettingsErrorNameFromEnum"), std::ptr::null(), |_| settings_error_name(error).as_ptr())
}

/// Version 2 has drivers ask for what happens by itself now.
unsafe extern "system" fn sync(this: This, force: u8, error: *mut i32) -> bool {
    give(error, settings_error::NONE);
    serve(this, "IVRSettings_002::Sync", false, |_| force != 0)
}

unsafe extern "system" fn set_bool<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, value: u8, error: *mut i32) {
    serve(this, name!(VERSION, "SetBool"), (), |call| change(call, section, key, Some(SettingValue::Bool(value != 0)), error));
}

unsafe extern "system" fn set_int32<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, value: i32, error: *mut i32) {
    serve(this, name!(VERSION, "SetInt32"), (), |call| change(call, section, key, Some(SettingValue::Int32(value)), error));
}

unsafe extern "system" fn set_float<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, value: f32, error: *mut i32) {
    serve(this, name!(VERSION, "SetFloat"), (), |call| change(call, section, key, Some(SettingValue::Float(value)), error));
}

unsafe extern "system" fn set_string<const VERSION: u32>(
    this: This,
    section: *const c_char,
    key: *const c_char,
    value: *const c_char,
    error: *mut i32,
) {
    serve(this, name!(VERSION, "SetString"), (), |call| {
        let value = text(value).unwrap_or_default().into_owned();
        change(call, section, key, Some(SettingValue::String(value)), error);
    });
}

unsafe extern "system" fn get_bool<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, error: *mut i32) -> bool {
    serve(this, name!(VERSION, "GetBool"), false, |call| {
        get(section, key, error, false, |section, key| on_or_off(call, section, key))
    })
}

unsafe extern "system" fn get_int32<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, error: *mut i32) -> i32 {
    serve(this, name!(VERSION, "GetInt32"), 0, |call| {
        get(section, key, error, 0, |section, key| call.shared.settings.int32(section, key))
    })
}

unsafe extern "system" fn get_float<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, error: *mut i32) -> f32 {
    serve(this, name!(VERSION, "GetFloat"), 0.0, |call| {
        get(section, key, error, 0.0, |section, key| call.shared.settings.float(section, key))
    })
}

unsafe extern "system" fn get_string<const VERSION: u32>(
    this: This,
    section: *const c_char,
    key: *const c_char,
    buffer: *mut c_char,
    size: u32,
    error: *mut i32,
) {
    serve(this, name!(VERSION, "GetString"), (), |call| {
        let value = get(section, key, error, String::new(), |section, key| call.shared.settings.string(section, key));
        if give_text(&value, buffer, size) > size {
            call.complain(|| format!("its buffer of {size} bytes is too small for a setting of {} bytes", value.len()));
            give(error, settings_error::READ_FAILED);
        }
    });
}

unsafe extern "system" fn remove_section<const VERSION: u32>(this: This, section: *const c_char, error: *mut i32) {
    serve(this, name!(VERSION, "RemoveSection"), (), |call| {
        let section = text(section).unwrap_or_default();
        if section.eq_ignore_ascii_case("steamvr") {
            call.complain(|| "it wants to reset all of SteamVR's settings, which is up to the user".into());
            give(error, settings_error::ACCESS_DENIED);
            return;
        }
        give(error, code(call, call.shared.remove_section(&section)));
    });
}

unsafe extern "system" fn remove_key<const VERSION: u32>(this: This, section: *const c_char, key: *const c_char, error: *mut i32) {
    serve(this, name!(VERSION, "RemoveKeyInSection"), (), |call| change(call, section, key, None, error));
}
