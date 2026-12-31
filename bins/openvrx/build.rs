//! Gives the program its icon, version and manifest, says where Windows looks
//! for the libraries it needs, and puts the libraries for VR programs into it,
//! with the `vrpathreg.exe` that drivers' installers run.
//!
//! `OPENVRX_EMBED_DIR` names the folder the libraries are in; `cargo dist`
//! sets it.  Without it the program is built without them.

use std::path::{Path, PathBuf};

const LIBRARIES: [&str; 3] = ["openvrx_openvr.dll", "openvrx_openxr.dll", "vrpathreg.exe"];
const LIBRARIES_LINUX: [&str; 3] = ["libopenvrx_openvr.so", "libopenvrx_openxr.so", "vrpathreg"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OPENVRX_EMBED_DIR");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let target = |key: &str| std::env::var(key).unwrap_or_default();
    let names = if target("CARGO_CFG_TARGET_OS") == "linux" { LIBRARIES_LINUX } else { LIBRARIES };
    let libraries = std::env::var_os("OPENVRX_EMBED_DIR").map(|folder| names.map(|name| Path::new(&folder).join(name)));
    let code = match &libraries {
        Some([openvr, openxr, vrpathreg]) => {
            for file in [openvr, openxr, vrpathreg] {
                assert!(file.is_file(), "{} is missing", file.display());
                println!("cargo:rerun-if-changed={}", file.display());
            }
            format!(
                "Some(openvrxd::ClientLibraries {{ openvr: include_bytes!({openvr:?}), openxr: include_bytes!({openxr:?}), \
                 vrpathreg: include_bytes!({vrpathreg:?}) }})"
            )
        }
        None => "None".to_owned(),
    };
    std::fs::write(out.join("libraries.rs"), code).expect("write the list of libraries");

    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        let number = |key: &str| std::env::var(key).ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(0);
        let version = [number("CARGO_PKG_VERSION_MAJOR"), number("CARGO_PKG_VERSION_MINOR"), number("CARGO_PKG_VERSION_PATCH"), 0];
        let info = openvrx_brand::winres::VersionInfo::openvrx("OpenVRX", "openvrx.exe", version);
        let resources = openvrx_brand::winres::write_app_res(&out, "openvrx", &info).expect("write Windows resources");
        println!("cargo:rustc-link-arg-bins={}", resources.display());
        // The libraries that the program can't start without are all in
        // System32, and are looked for only there.  Windows would begin with
        // the program's own folder, and an installer lies among downloads.
        // What is loaded later, such as drivers, is looked for as before.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
