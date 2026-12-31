//! OpenVRX in one file.
//!
//! The first argument says which part of it runs, and every part runs in a
//! process of its own:
//!
//! ```text
//! openvrx                the app
//! openvrx daemon ...     the runtime
//! openvrx dashboard      the panel in the headset; the runtime starts it
//! openvrx ctl ...        the command line
//! openvrx setup ...      the installer, also /S, /uninstall and --update
//! openvrx compat ...     a change that needs administrator rights
//! ```
//!
//! A copy with "setup" in its file name is the installer.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod compat;
#[cfg(windows)]
mod console;
mod mode;

use mode::Mode;

fn main() {
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let me = std::env::current_exe().ok();
    let name = me.as_deref().and_then(|file| file.file_stem()).unwrap_or_default().to_string_lossy();
    let (mode, rest) = mode::of_program(&name, &arguments);
    std::process::exit(run(mode, rest));
}

fn run(mode: Mode, arguments: &[String]) -> i32 {
    // On Linux a program always writes to the terminal it was started from.
    #[cfg(windows)]
    if mode.talks(arguments) {
        console::attach();
    }
    match mode {
        Mode::App => {
            // While the app runs, programs started by Steam find OpenVRX.
            let programs = app_programs();
            let compat = compat::start(runtime_programs().client, programs.announcements.clone());
            let code = openvrx_ui::main(arguments, programs);
            // SteamVR's place and programs stay taken until the runtime has
            // ended, too.
            drop(compat);
            openvrx_ui::end_process(code)
        }
        Mode::Daemon => openvrxd::end_process(openvrxd::main(arguments, runtime_programs())),
        Mode::Dashboard => dashboard(),
        Mode::Ctl => openvrxctl::main(arguments),
        Mode::Setup => openvrx_setup::main(arguments),
        Mode::Compat => openvrx_compat::command(arguments),
    }
}

#[cfg(windows)]
fn dashboard() -> i32 {
    openvrx_dashboard::run(openvrx_dashboard::DashboardOptions::default())
}

#[cfg(not(windows))]
fn dashboard() -> i32 {
    eprintln!("The dashboard in the headset isn't available on {}.", if cfg!(target_os = "macos") { "macOS" } else { "Linux yet" });
    1
}

fn app_programs() -> openvrx_ui::Programs {
    // Without its own path the app looks for a runtime beside it.
    let me = std::env::current_exe().ok();
    openvrx_ui::Programs {
        runtime: me.clone().map(|file| openvrx_ui::Program { file, arguments: vec![mode::DAEMON.into()] }),
        art: me,
        announcements: Default::default(),
    }
}

fn runtime_programs() -> openvrxd::Programs {
    // macOS has none, and the runtime says already that it shows no picture.
    let panel = std::env::current_exe().ok().filter(|_| !cfg!(target_os = "macos"));
    openvrxd::Programs {
        dashboard: panel.map(|file| openvrxd::dashboard::Program { file, arguments: vec![mode::DASHBOARD.into()] }),
        mode: vec![mode::DAEMON.into()],
        client: include!(concat!(env!("OUT_DIR"), "/libraries.rs")),
    }
}
