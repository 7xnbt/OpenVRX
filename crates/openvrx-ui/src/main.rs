//! The desktop app as a program of its own, for development.  `openvrx.exe`
//! contains it too.

// Release builds are GUI-subsystem apps (no console window).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(openvrx_ui::main(&arguments, openvrx_ui::Programs::default()));
}
