//! The command line tool as a program of its own.  `openvrx.exe ctl` is the
//! same.

fn main() {
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(openvrxctl::main(&arguments));
}
