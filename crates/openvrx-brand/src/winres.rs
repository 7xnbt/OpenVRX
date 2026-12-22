//! Writer for Windows `.res` files, used by build scripts to give every
//! OpenVRX executable its icon, version information and manifest.
//!
//! `link.exe` accepts `.res` files as ordinary inputs, so a build script can
//! emit `cargo:rustc-link-arg-bins=<file>.res` without needing `rc.exe`.

use std::io;
use std::path::{Path, PathBuf};

use crate::color::IconColors;
use crate::ico::{app_icon_images, IconImage};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const CODEPAGE_UNICODE: u16 = 0x04B0;

/// Version resource contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// Product name shown in Explorer ("OpenVRX").
    pub product_name: String,
    /// What this executable is (shown in Task Manager).
    pub file_description: String,
    /// File name the binary ships as.
    pub original_filename: String,
    /// Internal name.
    pub internal_name: String,
    /// Publisher.
    pub company_name: String,
    /// Copyright line.
    pub legal_copyright: String,
    /// Numeric version, major.minor.patch.build.
    pub version: [u16; 4],
}

impl VersionInfo {
    /// Version info for an OpenVRX binary, with the version taken from the
    /// calling crate's `CARGO_PKG_VERSION_*` (read them in the build script).
    pub fn openvrx(file_description: &str, file_name: &str, version: [u16; 4]) -> Self {
        VersionInfo {
            product_name: "OpenVRX".into(),
            file_description: file_description.into(),
            original_filename: file_name.into(),
            internal_name: file_name.trim_end_matches(".exe").into(),
            company_name: "OpenVRX contributors".into(),
            legal_copyright: "OpenVRX contributors. MIT OR Apache-2.0.".into(),
            version,
        }
    }

    fn version_string(&self) -> String {
        let [a, b, c, d] = self.version;
        format!("{a}.{b}.{c}.{d}")
    }
}

/// Application manifest: run as the invoking user (no elevation prompt, and
/// no "installer detection" for setup programs), per-monitor DPI awareness,
/// UTF-8 code page and themed common controls for native dialogs.
pub const APP_MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </asmv3:windowsSettings>
  </asmv3:application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

/// Build the bytes of a `.res` file.
pub fn build_res(icons: &[IconImage], version: &VersionInfo, manifest: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    entry(&mut out, 0, 0, 0, 0, &[]);
    for (i, icon) in icons.iter().enumerate() {
        entry(&mut out, RT_ICON, (i + 1) as u16, 0x1010, LANG_EN_US, &icon.data);
    }
    if !icons.is_empty() {
        let mut group = Vec::new();
        group.extend_from_slice(&0u16.to_le_bytes());
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&(icons.len() as u16).to_le_bytes());
        for (i, icon) in icons.iter().enumerate() {
            let dim = if icon.size >= 256 { 0 } else { icon.size as u8 };
            group.extend_from_slice(&[dim, dim, 0, 0]);
            group.extend_from_slice(&1u16.to_le_bytes());
            group.extend_from_slice(&32u16.to_le_bytes());
            group.extend_from_slice(&(icon.data.len() as u32).to_le_bytes());
            group.extend_from_slice(&((i + 1) as u16).to_le_bytes());
        }
        entry(&mut out, RT_GROUP_ICON, 1, 0x1030, LANG_EN_US, &group);
    }
    entry(&mut out, RT_VERSION, 1, 0x0030, LANG_EN_US, &version_resource(version));
    if let Some(manifest) = manifest {
        entry(&mut out, RT_MANIFEST, 1, 0x0030, LANG_EN_US, manifest.as_bytes());
    }
    out
}

/// Render the app icon, write `<out_dir>/<stem>.res` and return its path.
/// Call from a build script, then pass the path to the linker with
/// `cargo:rustc-link-arg-bins=`.
pub fn write_app_res(out_dir: &Path, stem: &str, version: &VersionInfo) -> io::Result<PathBuf> {
    let icons = app_icon_images(&IconColors::default())?;
    let bytes = build_res(&icons, version, Some(APP_MANIFEST));
    let path = out_dir.join(format!("{stem}.res"));
    std::fs::write(&path, bytes)?;
    Ok(path)
}

fn entry(out: &mut Vec<u8>, type_id: u16, name_id: u16, flags: u16, lang: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&lang.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    pad4(out);
}

fn pad4(out: &mut Vec<u8>) {
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect()
}

/// One node of a `VS_VERSIONINFO` tree.
fn node(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0u8; 6];
    out.extend_from_slice(&utf16z(key));
    pad4(&mut out);
    out.extend_from_slice(value);
    for child in children {
        pad4(&mut out);
        out.extend_from_slice(child);
    }
    let len = out.len() as u16;
    out[0..2].copy_from_slice(&len.to_le_bytes());
    out[2..4].copy_from_slice(&value_len.to_le_bytes());
    out[4..6].copy_from_slice(&(text as u16).to_le_bytes());
    out
}

fn string_node(key: &str, value: &str) -> Vec<u8> {
    let v = utf16z(value);
    node(key, &v, (v.len() / 2) as u16, true, &[])
}

fn version_resource(info: &VersionInfo) -> Vec<u8> {
    let [a, b, c, d] = info.version;
    let ms = ((a as u32) << 16) | b as u32;
    let ls = ((c as u32) << 16) | d as u32;
    let mut fixed = Vec::with_capacity(52);
    for v in [
        0xFEEF04BDu32, // signature
        0x0001_0000,   // structure version
        ms,
        ls,
        ms,
        ls,
        0x3F,        // flags mask
        0,           // flags
        0x0004_0004, // VOS_NT_WINDOWS32
        1,           // VFT_APP
        0,
        0,
        0,
    ] {
        fixed.extend_from_slice(&v.to_le_bytes());
    }
    let version = info.version_string();
    let strings = [
        ("CompanyName", info.company_name.as_str()),
        ("FileDescription", info.file_description.as_str()),
        ("FileVersion", version.as_str()),
        ("InternalName", info.internal_name.as_str()),
        ("LegalCopyright", info.legal_copyright.as_str()),
        ("OriginalFilename", info.original_filename.as_str()),
        ("ProductName", info.product_name.as_str()),
        ("ProductVersion", version.as_str()),
    ]
    .iter()
    .map(|(k, v)| string_node(k, v))
    .collect::<Vec<_>>();
    let table = node(&format!("{LANG_EN_US:04X}{CODEPAGE_UNICODE:04X}"), &[], 0, true, &strings);
    let string_info = node("StringFileInfo", &[], 0, true, &[table]);
    let mut translation = Vec::new();
    translation.extend_from_slice(&LANG_EN_US.to_le_bytes());
    translation.extend_from_slice(&CODEPAGE_UNICODE.to_le_bytes());
    let var = node("Translation", &translation, 4, false, &[]);
    let var_info = node("VarFileInfo", &[], 0, true, &[var]);
    node("VS_VERSION_INFO", &fixed, 52, false, &[string_info, var_info])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u32(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn res_file_is_a_well_formed_sequence_of_entries() {
        let icons = app_icon_images(&IconColors::default()).unwrap();
        let info = VersionInfo::openvrx("OpenVRX", "openvrx.exe", [0, 1, 0, 0]);
        let res = build_res(&icons, &info, Some(APP_MANIFEST));
        let mut at = 0;
        let mut types = Vec::new();
        while at < res.len() {
            let data = read_u32(&res, at) as usize;
            let header = read_u32(&res, at + 4) as usize;
            assert_eq!(header, 32);
            types.push(u16::from_le_bytes([res[at + 10], res[at + 11]]));
            at += header + data;
            at = at.div_ceil(4) * 4;
        }
        assert_eq!(at, res.len());
        assert_eq!(types[0], 0);
        assert_eq!(types.iter().filter(|&&t| t == RT_ICON).count(), icons.len());
        for t in [RT_GROUP_ICON, RT_VERSION, RT_MANIFEST] {
            assert!(types.contains(&t), "missing resource type {t}");
        }
    }

    #[test]
    fn version_resource_lengths_are_consistent() {
        let info = VersionInfo::openvrx("OpenVRX daemon", "openvrxd.exe", [1, 2, 3, 4]);
        let v = version_resource(&info);
        assert_eq!(u16::from_le_bytes([v[0], v[1]]) as usize, v.len());
        assert_eq!(u16::from_le_bytes([v[2], v[3]]), 52);
        // VS_FIXEDFILEINFO follows the padded key.
        let key_end = 6 + utf16z("VS_VERSION_INFO").len();
        let fixed = key_end.div_ceil(4) * 4;
        assert_eq!(read_u32(&v, fixed), 0xFEEF04BD);
        assert_eq!(read_u32(&v, fixed + 8), (1 << 16) | 2);
        assert_eq!(read_u32(&v, fixed + 12), (3 << 16) | 4);
    }
}
