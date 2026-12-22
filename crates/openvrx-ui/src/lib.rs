//! The OpenVRX desktop app: the status window with its menus, the settings,
//! VR View, the performance graph and the debug console.
//!
//! It starts and supervises the runtime, shows devices and tracking live, and
//! edits every setting the runtime exposes.  All data comes from the runtime
//! through its pipe; nothing here is simulated.
//!
//! The library has one entry, [`main`], so that the app can be a program of
//! its own (`openvrx-app`) or a part of `openvrx.exe`.

mod app;
mod art;
mod backend;
mod config_edit;
mod daemon;
mod devicon;
mod lenient;
mod live;
mod menu;
mod model;
mod page;
mod pages;
mod platform;
mod prefs;
mod render;
mod skin;
mod sound;
mod space;
mod status;
mod themes;
mod toasts;
mod tour;
mod windows;
mod zoom;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use app::{App, Args, Page, WindowKind};

/// Exit code when the window can't be opened.
pub const EXIT_FAILED: i32 = 1;
/// Exit code for a command line that makes no sense.
pub const EXIT_USAGE: i32 = 2;

/// How to start one of OpenVRX's programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The file to run.
    pub file: PathBuf,
    /// What comes before the arguments the app adds itself.
    pub arguments: Vec<String>,
}

/// What the app needs from the program it is part of.
#[derive(Debug, Clone, Default)]
pub struct Programs {
    /// The runtime; `None` runs the `openvrxd.exe` beside this program.
    pub runtime: Option<Program>,
    /// A file that holds a pack of device art, such as this program itself.
    pub art: Option<PathBuf>,
}

/// What a command line asks for.
#[derive(Debug)]
enum CommandLine {
    Run(Args),
    Print(String),
}

fn parse_args(arguments: &[String]) -> Result<CommandLine, String> {
    let mut args = Args::default();
    let mut it = arguments.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--background" => args.background = true,
            "--no-runtime" => args.no_runtime = true,
            "--settings" | "--page" => {
                let key = it.next().ok_or("--settings needs a category")?;
                args.settings = Some(Page::from_key(key).ok_or_else(|| format!("unknown settings category '{key}'"))?);
            }
            "--open" => {
                let key = it.next().ok_or("--open needs a window name")?;
                args.open.push(WindowKind::from_key(key).ok_or_else(|| format!("unknown window '{key}'"))?);
            }
            "--tour" => args.tour = Some(PathBuf::from(it.next().ok_or("--tour needs a directory")?)),
            "--shots" => args.shots = it.next().ok_or("--shots needs the beginnings of names")?.split(',').map(str::to_owned).collect(),
            "--version" | "-V" => {
                return Ok(CommandLine::Print(format!("openvrx {}", env!("CARGO_PKG_VERSION"))));
            }
            "--help" | "-h" => {
                return Ok(CommandLine::Print(format!(
                    "openvrx {} - OpenVRX\n\n\
                     --background         start minimized (used by launch at login)\n\
                     --no-runtime         don't start the runtime automatically\n\
                     --settings <name>    open Settings at a category: general, video, audio,\n\
                     \x20                    devices, tracking, room, drivers, apps, personalize,\n\
                     \x20                    developer, startup, about\n\
                     --open <window>      open a window: vr-view, performance, console,\n\
                     \x20                    report, room-setup, guide, settings\n\
                     --tour <dir>         save screenshots of every window into <dir>, then exit\n\
                     --shots <a,b>        with --tour: only those whose names start like this",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            other => return Err(format!("unknown argument '{other}' (see --help)")),
        }
    }
    Ok(CommandLine::Run(args))
}

/// Run the app until its window closes.  `arguments` don't include the
/// program's name.  Returns the process's exit code.
pub fn main(arguments: &[String], programs: Programs) -> i32 {
    let args = match parse_args(arguments) {
        Ok(CommandLine::Run(args)) => args,
        Ok(CommandLine::Print(text)) => {
            println!("{text}");
            return 0;
        }
        Err(e) => {
            eprintln!("openvrx: {e}");
            return EXIT_USAGE;
        }
    };

    let log_path = openvrx_core::logging::log_dir().join("openvrx-ui.log");
    if let Err(e) = openvrx_core::logging::init_tracing_with_file("info,wgpu=warn,eframe=warn,egui_glow=warn", &log_path) {
        eprintln!("openvrx: logging to {} unavailable: {e}", log_path.display());
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "OpenVRX starting");

    // One OpenVRX per user session; a second launch brings the first one to
    // the front instead.
    let instance = if args.tour.is_some() {
        None
    } else {
        match platform::SingleInstance::acquire() {
            Some(i) => Some(i),
            None => {
                tracing::info!("already running; asked the open window to come forward");
                return 0;
            }
        }
    };
    let instance = Arc::new(Mutex::new(instance));

    let loaded = prefs::Prefs::load();
    let prefs = &loaded.prefs;
    let minimized = args.background || (prefs.start_minimized && args.tour.is_none());
    let icon = openvrx_brand::mark::window_icon(256, &openvrx_brand::color::IconColors::from_swatches(&prefs.look.swatches));

    // The status window is the main window: small, borderless and
    // transparent around its rounded panel.  It sizes itself to its content.
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("OpenVRX")
        .with_app_id("openvrx")
        .with_inner_size([325.0, 178.0])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_icon(icon);
    if prefs.skin.always_on_top {
        viewport = viewport.with_always_on_top();
    }
    let saved = prefs.status_pos.filter(|p| p[0].is_finite() && p[1].is_finite() && p[0] > -4000.0 && p[1] > -4000.0);
    if let Some(pos) = saved {
        viewport = viewport.with_position(egui::pos2(pos[0], pos[1]));
    }

    // Multisampling smooths the VR View; some drivers offer no transparent
    // multisampled configuration, so fall back to none.
    let mut result = Ok(());
    for samples in [4u16, 0] {
        let options = eframe::NativeOptions {
            viewport: viewport.clone(),
            renderer: eframe::Renderer::Glow,
            centered: saved.is_none(),
            multisampling: samples,
            depth_buffer: 24,
            ..Default::default()
        };
        let created = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (args, programs, loaded, instance, flag) = (args.clone(), programs.clone(), loaded.clone(), instance.clone(), created.clone());
        result = eframe::run_native(
            "OpenVRX",
            options,
            Box::new(move |cc| {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                let instance = instance.lock().ok().and_then(|mut i| i.take());
                Ok(Box::new(App::new(cc, args, programs, loaded, instance, minimized)))
            }),
        );
        match &result {
            // Only a failure before the app started is a window-creation
            // problem worth retrying.
            Err(e) if samples > 0 && !created.load(std::sync::atomic::Ordering::SeqCst) => {
                tracing::warn!(error = %e, "couldn't open the window with multisampling; retrying without");
            }
            _ => break,
        }
    }
    if let Err(e) = result {
        tracing::error!(error = %e, "the window could not be created");
        eprintln!("openvrx: {e}");
        return EXIT_FAILED;
    }
    tracing::info!("OpenVRX closed");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<CommandLine, String> {
        parse_args(&arguments.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_command_line_is_read_without_ending_the_program() {
        let Ok(CommandLine::Run(args)) = parse(&["--background", "--no-runtime", "--settings", "video", "--open", "vr-view"]) else {
            panic!("these are the app's own arguments");
        };
        assert!(args.background && args.no_runtime && args.tour.is_none());
        assert_eq!((args.settings, args.open), (Some(Page::Video), vec![WindowKind::VrView]));
        assert!(matches!(parse(&["--help"]), Ok(CommandLine::Print(text)) if text.contains("--settings <name>")));
        assert!(matches!(parse(&["--version"]), Ok(CommandLine::Print(text)) if text.contains(env!("CARGO_PKG_VERSION"))));
        for wrong in [&["--nonsense"][..], &["--open"], &["--open", "nowhere"], &["--settings", "nothing"]] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }
}

/// The made-up runtime of the example, for tests.
#[cfg(test)]
#[path = "../examples/sample_runtime/service.rs"]
mod sample;

#[cfg(all(test, windows))]
mod page_pictures;
