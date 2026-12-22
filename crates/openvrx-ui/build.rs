//! Embeds the OpenVRX icon, version information and application manifest
//! into the desktop app's own executable (Windows/MSVC).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !(windows && msvc) {
        return;
    }
    let num = |key: &str| std::env::var(key).ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(0);
    let version = [num("CARGO_PKG_VERSION_MAJOR"), num("CARGO_PKG_VERSION_MINOR"), num("CARGO_PKG_VERSION_PATCH"), 0];
    let info = openvrx_brand::winres::VersionInfo::openvrx("OpenVRX", "openvrx-app.exe", version);
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let res = openvrx_brand::winres::write_app_res(&out, "openvrx-app", &info).expect("write Windows resources");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}
