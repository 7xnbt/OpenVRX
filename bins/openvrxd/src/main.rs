//! The runtime as a program of its own, for development.  `openvrx.exe`
//! contains it too.

fn main() {
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    openvrxd::end_process(openvrxd::main(&arguments, openvrxd::Programs::default()));
}
