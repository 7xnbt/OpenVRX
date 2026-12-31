//! Installs OpenVRX for the current Windows user, without administrator
//! rights, and removes it again.  OpenVRX is one program and contains this; a
//! copy of it with "setup" in its file name opens it by itself:
//!
//! ```text
//! openvrx setup                          install or update, with a window
//! openvrx setup /S                       install silently
//! openvrx setup /uninstall [/S] [/purge] remove (/purge also deletes settings and logs)
//!
//! /D=<folder> or --dir <folder>          install folder (default %LOCALAPPDATA%\Programs\OpenVRX)
//! --desktop  --autostart  --no-start-menu   shortcut and sign-in options for /S
//! ```
//!
//! Silent runs report through the exit code (0 done, 1 failed, 2 wrong
//! arguments); every run logs to `%TEMP%\openvrx-setup.log`.
//!
//! An OpenVRX that updates itself starts the installer of the new version with
//! `--update` and arguments that people don't type, see `update.rs`.

// There is no installer for Linux yet, and none for macOS; its tests run there all the same.
#![cfg_attr(not(windows), allow(dead_code))]

mod setup;
#[cfg(windows)]
mod ui;
mod update;
#[cfg(windows)]
mod win;

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;

const USAGE: &str = "OpenVRX Setup\n\n\
    openvrx setup                          install or update\n\
    openvrx setup /S                       install silently\n\
    openvrx setup /uninstall [/S] [/purge] uninstall (/purge: also settings and logs)\n\n\
    /D=<folder>, --dir <folder>            install folder\n\
    --desktop, --autostart, --no-start-menu   options for silent installs";

#[derive(Debug, Default)]
struct Args {
    uninstall: bool,
    silent: bool,
    purge: bool,
    dir: Option<PathBuf>,
    desktop: bool,
    autostart: bool,
    no_start_menu: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let lower = arg.to_ascii_lowercase();
        match lower.as_str() {
            "/s" | "--silent" => a.silent = true,
            "/uninstall" | "--uninstall" => a.uninstall = true,
            "/purge" | "--purge" => a.purge = true,
            "--desktop" => a.desktop = true,
            "--autostart" => a.autostart = true,
            "--no-start-menu" => a.no_start_menu = true,
            "--dir" => a.dir = Some(PathBuf::from(it.next().ok_or("--dir needs a folder")?)),
            "/?" | "-h" | "--help" => return Err(USAGE.into()),
            _ if lower.starts_with("/d=") && arg.len() > 3 => a.dir = Some(PathBuf::from(&arg[3..])),
            _ => return Err(format!("Unknown option: {arg}\n\n{USAGE}")),
        }
    }
    if a.purge && !a.uninstall {
        return Err(format!("/purge only goes with /uninstall\n\n{USAGE}"));
    }
    Ok(a)
}

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Where every run logs.
fn log_path() -> PathBuf {
    std::env::temp_dir().join("openvrx-setup.log")
}

/// Where lines of the log go from now on.
#[cfg(windows)]
fn open_log(path: &std::path::Path) {
    if let Some(folder) = path.parent() {
        // The next line fails when this does.
        let _ = std::fs::create_dir_all(folder);
    }
    if let Ok(mut file) = LOG.lock() {
        *file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
    }
}

/// Append a line to the log (and print it in debug builds).
fn log(line: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let stamp = utc_stamp(secs);
    if let Ok(mut file) = LOG.lock() {
        if let Some(f) = file.as_mut() {
            let _ = writeln!(f, "{stamp} {line}");
        }
    }
    if cfg!(debug_assertions) {
        eprintln!("{line}");
    }
}

/// `YYYY-MM-DD HH:MM:SS` (UTC) for seconds since 1970.
fn utc_stamp(secs: u64) -> String {
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Run the installer.  Returns the exit code: 0 done, 1 failed, 2 wrong
/// arguments.
#[cfg(not(windows))]
pub fn main(_arguments: &[String]) -> i32 {
    eprintln!("OpenVRX has no installer for {}.", if cfg!(target_os = "macos") { "macOS" } else { "Linux yet" });
    1
}

/// Run the installer.  Returns the exit code: 0 done, 1 failed, 2 wrong
/// arguments.
#[cfg(windows)]
pub fn main(arguments: &[String]) -> i32 {
    if arguments.first().is_some_and(|first| first == openvrx_update::handover::UPDATE) {
        return update::main(arguments);
    }
    open_log(&log_path());
    win::only_windows_libraries();
    let args = match parse(arguments.iter().cloned()) {
        Ok(a) => a,
        Err(msg) => {
            log(&msg);
            if !arguments.iter().any(|a| a.eq_ignore_ascii_case("/s") || a == "--silent") {
                win::message_box(&msg, !msg.starts_with("OpenVRX Setup"));
            }
            return 2;
        }
    };
    log(&format!("OpenVRX Setup {} {args:?}", setup::VERSION));
    let done = if args.uninstall { uninstall(&args) } else { install(&args) };
    match done {
        Ok(()) => 0,
        Err(msg) => {
            log(&msg);
            if !args.silent {
                win::message_box(&msg, true);
            }
            1
        }
    }
}

#[cfg(windows)]
fn uninstall(args: &Args) -> Result<(), String> {
    use setup::System as _;

    // Only the registered install (or an explicit --dir) is removed, never
    // the folder this program happens to run from.
    let dir = args.dir.clone().or_else(|| win::Windows.installed().map(|i| i.dir));
    let dir = dir.ok_or("OpenVRX isn't installed for this Windows account (there is no Apps & features entry).")?;
    let data = openvrx_core::logging::runtime_dir();
    if !args.silent {
        return ui::run(ui::Start::Uninstall { dir, data }).map_err(no_window);
    }
    let report = setup::uninstall(&dir, &this_program()?, &data, args.purge, &win::Windows, &mut |s| log(s)).map_err(|e| format!("uninstall failed: {e}"))?;
    for path in &report.leftovers {
        log(&format!("{} couldn't be removed", path.display()));
    }
    if let Some(exe) = report.remove_self {
        setup::remove_after_exit(&exe)?;
    }
    log("uninstalled");
    Ok(())
}

#[cfg(windows)]
fn install(args: &Args) -> Result<(), String> {
    use setup::{Options, Place, System as _};

    let system = win::Windows;
    let existing = system.installed();
    let dir = match args.dir.clone().or_else(|| existing.as_ref().map(|i| i.dir.clone())) {
        Some(dir) => dir,
        None => win::default_dir()?,
    };
    let me = this_program()?;
    if args.silent {
        let options = Options { dir, start_menu: !args.no_start_menu, desktop: args.desktop, autostart: args.autostart };
        let report = setup::install(&options, &me, &system, &mut |s| log(s)).map_err(|e| format!("install failed: {e}"))?;
        log(&format!("installed into {}", report.dir.display()));
        return Ok(());
    }
    let start = match existing {
        // The installed copy, opened from its folder.
        Some(installed) if setup::same(&me, &installed.dir.join(setup::PROGRAM)) => ui::Start::Here { installed, data: openvrx_core::logging::runtime_dir() },
        existing => {
            let has = |place| system.shortcut_dir(place).is_ok_and(|d| d.join(setup::SHORTCUT).exists());
            let options = match &existing {
                // Updating: keep the choices the current install has.
                Some(_) => Options {
                    start_menu: has(Place::StartMenu),
                    desktop: has(Place::Desktop),
                    autostart: setup::starts_at_sign_in(&system, &dir),
                    dir,
                },
                // A copy that starts at sign-in without being installed gives
                // way to the installed one.
                None => Options { dir, start_menu: true, desktop: args.desktop, autostart: args.autostart || system.autostart().is_some() },
            };
            ui::Start::Install { options, existing }
        }
    };
    ui::run(start).map_err(no_window)
}

#[cfg(windows)]
fn no_window(error: String) -> String {
    format!("the setup window couldn't open: {error}")
}

#[cfg(windows)]
fn this_program() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("can't find this program's own file: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_installer_style_switches() {
        let a = args(&["/S", "/D=C:\\Apps\\OpenVRX"]).unwrap();
        assert!(a.silent && !a.uninstall);
        assert_eq!(a.dir, Some(PathBuf::from("C:\\Apps\\OpenVRX")));
        let a = args(&["/uninstall", "/s", "/purge"]).unwrap();
        assert!(a.uninstall && a.silent && a.purge);
        assert!(args(&["/purge"]).is_err());
        assert!(args(&["--dir"]).is_err());
        assert!(args(&["--frobnicate"]).unwrap_err().contains("Unknown option"));
    }

    #[test]
    fn log_stamps_are_calendar_dates() {
        assert_eq!(utc_stamp(0), "1970-01-01 00:00:00");
        assert_eq!(utc_stamp(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(utc_stamp(1_797_292_800 + 3_661), "2026-12-15 01:01:01");
    }
}
