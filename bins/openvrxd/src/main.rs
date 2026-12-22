//! The runtime as a program of its own, for development.  `openvrx.exe`
//! contains it too.

#[cfg(windows)]
fn main() {
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(openvrxd::main(&arguments, openvrxd::Programs::default()));
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The OpenVRX runtime only runs on Windows so far.");
    std::process::exit(1);
}
