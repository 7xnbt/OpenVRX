//! `IVRSettings`: the settings of the runtime and its drivers, by section and
//! name.
//!
//! Programs also keep settings of their own there.

use std::ffi::c_char;

use openvrx_client::ClientError;
use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse, SettingValue};

use crate::abi::{error_codes, method, Method, Name, Out, Text};
use crate::names;
use crate::program::Program;

/// The methods.  Those of version 1 that read a setting also get what to
/// answer when it has no value.
pub const METHODS: &[Method] = &[
    method("GetSettingsErrorNameFromEnum", get_settings_error_name_from_enum),
    method("Sync", sync),
    method("GetBool", get_bool_until_1).until(1),
    method("GetBool", get_bool),
    method("SetBool", set_bool),
    method("GetInt32", get_int32_until_1).until(1),
    method("GetInt32", get_int32),
    method("SetInt32", set_int32),
    method("GetFloat", get_float_until_1).until(1),
    method("GetFloat", get_float),
    method("SetFloat", set_float),
    method("GetString", get_string_until_1).until(1),
    method("GetString", get_string),
    method("SetString", set_string),
    method("RemoveSection", remove_section),
    method("RemoveKeyInSection", remove_key_in_section),
];

error_codes! {
    /// Why a setting can't be read or changed (`EVRSettingsError`).
    pub struct SettingsError, failed = IPC_FAILED {
        /// It can.
        NONE = 0,
        /// The runtime can't be reached.
        IPC_FAILED = 1,
        /// It can't be changed.
        WRITE_FAILED = 2,
        /// It can't be read.
        READ_FAILED = 3,
        /// It has no value, and no default either.
        UNSET = 5,
        /// The program may not change it.
        ACCESS_DENIED = 6,
    }
}

impl SettingsError {
    fn of(error: &ClientError, otherwise: Self) -> Self {
        match error.code() {
            None => Self::IPC_FAILED,
            Some(AppErrorCode::NotAllowed) => Self::ACCESS_DENIED,
            Some(_) => otherwise,
        }
    }
}

/// The value of a setting.
fn get(program: &Program, section: &str, key: &str) -> Result<SettingValue, SettingsError> {
    let request = AppRequest::GetSetting { section: section.to_owned(), key: key.to_owned() };
    match program.link().app(request) {
        Ok(AppResponse::Setting { value }) => value.ok_or(SettingsError::UNSET),
        Ok(other) => {
            tracing::error!(?other, section, key, "that is no setting");
            Err(SettingsError::READ_FAILED)
        }
        Err(error) => {
            tracing::debug!(section, key, "the setting can't be read: {error}");
            // A runtime without settings is one where nothing is set.
            Err(match error.code() {
                Some(AppErrorCode::NotImplemented | AppErrorCode::NotFound) => SettingsError::UNSET,
                _ => SettingsError::of(&error, SettingsError::READ_FAILED),
            })
        }
    }
}

/// A setting that is a number, if it is one.
pub(super) fn number(program: &Program, section: &str, key: &str) -> Option<f32> {
    get(program, section, key).ok().and_then(|value| as_float(&value))
}

fn set(program: &Program, section: &Text, key: &Text, value: SettingValue, error: Out<i32>) {
    let request = AppRequest::SetSetting { section: section.or_empty().to_owned(), key: key.or_empty().to_owned(), value };
    change(program, request, error);
}

fn change(program: &Program, request: AppRequest, error: Out<i32>) {
    let code = match program.link().tell(request) {
        Ok(()) => SettingsError::NONE,
        Err(failure) => {
            tracing::warn!("a setting can't be changed: {failure}");
            SettingsError::of(&failure, SettingsError::WRITE_FAILED)
        }
    };
    error.write(code.0);
}

// ------------------------------------------------------------------ Conversions
//
// Programs don't always ask for the type a setting has.  SteamVR converts
// between numbers, and so do these.

fn as_bool(value: &SettingValue) -> Option<bool> {
    match value {
        SettingValue::Bool(value) => Some(*value),
        SettingValue::Int(value) => Some(*value != 0),
        SettingValue::Float(value) => Some(*value != 0.0),
        SettingValue::Text(_) => None,
    }
}

fn as_int32(value: &SettingValue) -> Option<i32> {
    match value {
        SettingValue::Bool(value) => Some((*value).into()),
        SettingValue::Int(value) => Some(*value),
        SettingValue::Float(value) => Some(*value as i32),
        SettingValue::Text(_) => None,
    }
}

fn as_float(value: &SettingValue) -> Option<f32> {
    match value {
        SettingValue::Bool(value) => Some(f32::from(u8::from(*value))),
        SettingValue::Int(value) => Some(*value as f32),
        SettingValue::Float(value) => Some(*value),
        SettingValue::Text(_) => None,
    }
}

fn as_text(value: &SettingValue) -> String {
    match value {
        SettingValue::Bool(value) => u8::from(*value).to_string(),
        SettingValue::Int(value) => value.to_string(),
        SettingValue::Float(value) => format!("{value:.6}"),
        SettingValue::Text(value) => value.clone(),
    }
}

/// Text where a number should be is as good as nothing.
fn read<T>(program: &Program, section: &Text, key: &Text, error: Out<i32>, default: T, convert: fn(&SettingValue) -> Option<T>) -> T {
    let value = get(program, section.or_empty(), key.or_empty()).and_then(|value| convert(&value).ok_or(SettingsError::UNSET));
    error.write(value.as_ref().err().unwrap_or(&SettingsError::NONE).0);
    value.unwrap_or(default)
}

// ------------------------------------------------------------------ The methods

fn get_settings_error_name_from_enum(_: &Program, error: i32) -> Name {
    names::of("EVRSettingsError", error)
}

/// Write everything to the disk.  The runtime does that by itself.
fn sync(_: &Program, force: bool, error: Out<i32>) -> bool {
    error.write(SettingsError::NONE.0);
    force
}

fn get_bool(program: &Program, section: Text, key: Text, error: Out<i32>) -> bool {
    read(program, &section, &key, error, false, as_bool)
}

fn get_bool_until_1(program: &Program, section: Text, key: Text, default: bool, error: Out<i32>) -> bool {
    read(program, &section, &key, error, default, as_bool)
}

fn get_int32(program: &Program, section: Text, key: Text, error: Out<i32>) -> i32 {
    read(program, &section, &key, error, 0, as_int32)
}

fn get_int32_until_1(program: &Program, section: Text, key: Text, default: i32, error: Out<i32>) -> i32 {
    read(program, &section, &key, error, default, as_int32)
}

fn get_float(program: &Program, section: Text, key: Text, error: Out<i32>) -> f32 {
    read(program, &section, &key, error, 0.0, as_float)
}

fn get_float_until_1(program: &Program, section: Text, key: Text, default: f32, error: Out<i32>) -> f32 {
    read(program, &section, &key, error, default, as_float)
}

fn get_string(program: &Program, section: Text, key: Text, out: Out<c_char>, room: u32, error: Out<i32>) {
    write_string(get(program, section.or_empty(), key.or_empty()), out, room, "", error);
}

fn get_string_until_1(program: &Program, section: Text, key: Text, out: Out<c_char>, room: u32, default: Text, error: Out<i32>) {
    write_string(get(program, section.or_empty(), key.or_empty()), out, room, default.or_empty(), error);
}

fn write_string(value: Result<SettingValue, SettingsError>, out: Out<c_char>, room: u32, default: &str, error: Out<i32>) {
    let text = value.as_ref().map_or_else(|_| default.to_owned(), as_text);
    let needed = out.write_text(&text, room);
    // SteamVR has no other error for a buffer that is too small.
    let code = value.err().unwrap_or(if needed > room { SettingsError::UNSET } else { SettingsError::NONE });
    error.write(code.0);
}

fn set_bool(program: &Program, section: Text, key: Text, value: bool, error: Out<i32>) {
    set(program, &section, &key, SettingValue::Bool(value), error);
}

fn set_int32(program: &Program, section: Text, key: Text, value: i32, error: Out<i32>) {
    set(program, &section, &key, SettingValue::Int(value), error);
}

fn set_float(program: &Program, section: Text, key: Text, value: f32, error: Out<i32>) {
    set(program, &section, &key, SettingValue::Float(value), error);
}

fn set_string(program: &Program, section: Text, key: Text, value: Text, error: Out<i32>) {
    set(program, &section, &key, SettingValue::Text(value.or_empty().to_owned()), error);
}

fn remove_section(program: &Program, section: Text, error: Out<i32>) {
    change(program, AppRequest::RemoveSetting { section: section.or_empty().to_owned(), key: None }, error);
}

fn remove_key_in_section(program: &Program, section: Text, key: Text, error: Out<i32>) {
    change(program, AppRequest::RemoveSetting { section: section.or_empty().to_owned(), key: Some(key.or_empty().to_owned()) }, error);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As SteamVR answers.
    #[test]
    fn numbers_become_each_other() {
        let all = |value: SettingValue| (as_bool(&value), as_int32(&value), as_float(&value), as_text(&value));
        assert_eq!(all(SettingValue::Float(1.5)), (Some(true), Some(1), Some(1.5), "1.500000".into()));
        assert_eq!(all(SettingValue::Float(0.0)), (Some(false), Some(0), Some(0.0), "0.000000".into()));
        assert_eq!(all(SettingValue::Bool(true)), (Some(true), Some(1), Some(1.0), "1".into()));
        assert_eq!(all(SettingValue::Bool(false)), (Some(false), Some(0), Some(0.0), "0".into()));
        assert_eq!(all(SettingValue::Int(-3)), (Some(true), Some(-3), Some(-3.0), "-3".into()));
        assert_eq!(all(SettingValue::Text("x".into())), (None, None, None, "x".into()));
    }
}
