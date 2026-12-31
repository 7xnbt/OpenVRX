//! A program for the tests to start.  It writes down how it was started, in a
//! file beside itself that is called like it, with `.json` at the end.
//!
//! * `--wait`: stay until there is a file `stop` beside it, but no longer
//!   than ten seconds.
//! * `--exit 7`: end with this code.
//! * `--start program.exe`: start a program beside it, and pass on what
//!   follows.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

#[cfg(windows)]
use openvrx_client::AppIdentity;

/// What OpenVRX's library in a program calls it.
#[cfg(windows)]
fn key() -> String {
    AppIdentity::current().app_key
}

/// The key that it was told.  The library isn't there for Linux yet.
#[cfg(not(windows))]
fn key() -> Option<String> {
    std::env::var("OPENVRX_APP_KEY").ok()
}

// Nobody waits for what `--start` starts: Steam doesn't either.
#[allow(clippy::zombie_processes)]
fn main() -> ExitCode {
    let program = std::env::current_exe().expect("the path of this program");
    let folder = program.parent().expect("a folder around this program");
    let arguments: Vec<String> = std::env::args_os().map(|argument| argument.to_string_lossy().into_owned()).collect();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let variables: BTreeMap<String, String> =
        std::env::vars_os().map(|(name, value)| (name.to_string_lossy().into_owned(), value.to_string_lossy().into_owned())).collect();
    let report = serde_json::json!({
        "pid": std::process::id(),
        "arguments": &arguments[1..],
        "folder": text(&std::env::current_dir().expect("a working folder")),
        "key": key(),
        "variables": variables,
    });
    // Nobody sees half of it this way.
    let unfinished = program.with_extension("new");
    std::fs::write(&unfinished, report.to_string()).expect("a file beside this program");
    std::fs::rename(&unfinished, program.with_extension("json")).expect("a file beside this program");

    let after = |name: &str| arguments.iter().position(|argument| argument == name).map(|at| &arguments[at + 1..]);
    if let Some([other, rest @ ..]) = after("--start") {
        Command::new(folder.join(other)).args(rest).spawn().expect("a program beside this one");
    }
    if after("--wait").is_some() {
        let end = Instant::now() + Duration::from_secs(10);
        while !folder.join("stop").exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let code = after("--exit").and_then(|rest| rest.first()?.parse().ok()).unwrap_or(0);
    ExitCode::from(code)
}
