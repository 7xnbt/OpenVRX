//! The OpenVRX desktop app: the status window with its menus, the settings,
//! VR View, the performance graph and the debug console.
//!
//! It starts and supervises the runtime, shows devices and tracking live, and
//! edits every setting the runtime exposes.  All data comes from the runtime
//! through its pipe; nothing here is simulated.
//!
//! The library has one entry, [`main`], so that the app can be a program of
//! its own (`openvrx-app`) or a part of `openvrx.exe`.

mod announce;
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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

pub use announce::Announcements;
use app::{App, Args, LastThread, Page, WindowKind};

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
    /// The runtime; `None` runs the `openvrxd` beside this program.
    pub runtime: Option<Program>,
    /// A file that holds a pack of device art, such as this program itself.
    pub art: Option<PathBuf>,
    /// What the program wants to tell the user.
    pub announcements: Announcements,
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
            "--start-runtime" => args.start_runtime = true,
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
                     --start-runtime      start the runtime, whatever the settings say\n\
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

/// Become the one OpenVRX of this user session with `acquire`, and only then
/// begin its log in `folder`: a second launch brings the first one to the
/// front instead, and must leave that one's log and the one before it alone.
/// `None` when there is another one already.
///
/// The tour runs beside another OpenVRX, without an instance and with a log of
/// its own.
fn begin<T>(folder: &Path, tour: bool, acquire: impl FnOnce() -> Option<T>, begin_log: impl FnOnce(&Path)) -> Option<Option<T>> {
    if tour {
        begin_log(&folder.join("openvrx-ui-tour.log"));
        return Some(None);
    }
    let (instance, said) = openvrx_core::logging::overhear(acquire);
    let instance = instance?;
    begin_log(&folder.join("openvrx-ui.log"));
    for line in said {
        tracing::warn!("{line}");
    }
    Some(Some(instance))
}

/// Run the app until its window closes, and the runtime has ended if it is to
/// end with it; the windows are gone before that.  `arguments` don't include
/// the program's name.  Returns the process's exit code.
///
/// Return from the program soon: once the windows are gone, the process is
/// ended after 70 s in any case.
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

    let begin_log = |log_path: &Path| {
        if let Err(e) = openvrx_core::logging::init_tracing_with_file("info,wgpu=warn,eframe=warn,egui_glow=warn", log_path) {
            eprintln!("openvrx: logging to {} unavailable: {e}", log_path.display());
        }
        tracing::info!(version = env!("CARGO_PKG_VERSION"), "OpenVRX starting");
    };
    let folder = openvrx_core::logging::log_dir();
    let Some(instance) = begin(&folder, args.tour.is_some(), platform::SingleInstance::acquire, begin_log) else {
        eprintln!("openvrx: already running; asked the open window to come forward");
        return 0;
    };
    let instance = Arc::new(Mutex::new(instance));

    let loaded = prefs::Prefs::load();
    let prefs = &loaded.prefs;
    // After an update there is something to say.
    let updated = openvrx_update::handover::result_path().exists();
    let minimized = !updated && (args.background || (prefs.start_minimized && args.tour.is_none()));
    let icon = openvrx_brand::mark::window_icon(256, &openvrx_brand::color::IconColors::from_swatches(&prefs.look.swatches));

    // The status window is the main window: small, borderless and
    // transparent around its rounded panel.  It sizes itself to its content.
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(status::TITLE)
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

    let last_thread = LastThread::default();
    // Multisampling smooths the VR View; some drivers offer no transparent
    // multisampled configuration, so fall back to none.
    let mut result = Ok(());
    // Bits of the depth buffer, for the VR View.
    const DEPTH: u8 = 24;
    #[cfg(target_os = "linux")]
    let x11 = platform::can_use_x11();
    #[cfg(target_os = "linux")]
    let (samples_to_try, transparent) = match kinds_of_windows(x11, DEPTH) {
        Ok(kinds) => kinds,
        Err(why) => {
            tracing::error!("no window can be opened: {why}");
            eprintln!("openvrx: no window can be opened: {why}");
            return EXIT_FAILED;
        }
    };
    #[cfg(not(target_os = "linux"))]
    let (samples_to_try, transparent) = ([4u16, 0], true);
    viewport = viewport.with_transparent(transparent);
    for samples in samples_to_try {
        let options = eframe::NativeOptions {
            viewport: viewport.clone(),
            renderer: eframe::Renderer::Glow,
            centered: saved.is_none(),
            multisampling: samples,
            depth_buffer: DEPTH,
            #[cfg(target_os = "linux")]
            event_loop_builder: event_loop(x11),
            ..Default::default()
        };
        let created = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (args, programs, loaded, instance, flag) = (args.clone(), programs.clone(), loaded.clone(), instance.clone(), created.clone());
        let ending = last_thread.clone();
        result = eframe::run_native(
            "OpenVRX",
            options,
            Box::new(move |cc| {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                let instance = instance.lock().ok().and_then(|mut i| i.take());
                Ok(Box::new(App::new(cc, args, programs, loaded, instance, minimized, ending)))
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
    platform::finish_windows();
    let ending = last_thread.lock().unwrap_or_else(PoisonError::into_inner).take();
    if ending.is_some_and(|thread| thread.join().is_err()) {
        tracing::error!("stopping the runtime failed");
    }
    if let Err(e) = result {
        tracing::error!(error = %e, "the window could not be created");
        eprintln!("openvrx: {e}");
        return EXIT_FAILED;
    }
    tracing::info!("OpenVRX closed");
    0
}

/// How many samples to try, and whether windows can be transparent.
#[cfg(target_os = "linux")]
fn kinds_of_windows(x11: bool, depth: u8) -> Result<([u16; 2], bool), String> {
    if !x11 {
        if std::env::var_os("WAYLAND_DISPLAY").or_else(|| std::env::var_os("WAYLAND_SOCKET")).is_none_or(|name| name.is_empty()) {
            return Err("there is no desktop here (neither DISPLAY nor WAYLAND_DISPLAY leads to one)".to_owned());
        }
        return Ok(([4, 0], true));
    }
    let kind = platform::best_kind(depth)?;
    tracing::debug!(?kind, "the best windows for OpenGL here");
    if !kind.transparent {
        tracing::warn!("this X server has no transparent windows for OpenGL; the corners of the windows are black");
    }
    Ok(([kind.samples, 0], kind.transparent))
}

/// Open the windows through X11 where that is possible, also on desktops that
/// use Wayland: only there can the app put its menus and notifications where
/// they belong.
#[cfg(target_os = "linux")]
fn event_loop(x11: bool) -> Option<eframe::EventLoopBuilderHook> {
    if !x11 {
        tracing::warn!("no windows through X11 here; menus and notifications may turn up in odd places");
        return None;
    }
    Some(Box::new(|builder| {
        winit::platform::x11::EventLoopBuilderExtX11::with_x11(builder);
    }))
}

/// End this process at once with an exit code.  Unlike the usual way it runs
/// no code of the graphics driver's libraries any more, which could hang.
pub fn end_process(code: i32) -> ! {
    use std::io::Write;
    // The process ends without them, too.
    let _ = std::io::stdout().flush();
    platform::end_process(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<CommandLine, String> {
        parse_args(&arguments.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_second_launch_leaves_the_logs_of_the_first_alone() {
        let folder = std::env::temp_dir().join(format!("openvrx-second-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("openvrx-ui.log"), "yesterday").unwrap();
        let taken = std::cell::Cell::new(false);
        // The first to come gets it, as with the real one.
        let launch = |says: &str, tour: bool| {
            let begun = begin(&folder, tour, || (!taken.replace(true)).then_some("the one"), |path| {
                let mut file = openvrx_core::logging::begin_log(path).unwrap();
                std::io::Write::write_all(&mut file, says.as_bytes()).unwrap();
            });
            let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
            (begun, read("openvrx-ui.log"), read("openvrx-ui.previous.log"))
        };
        let logs = ("the first".to_owned(), "yesterday".to_owned());
        assert_eq!(launch("the first", false), (Some(Some("the one")), logs.0.clone(), logs.1.clone()));
        assert_eq!(launch("the second", false), (None, logs.0.clone(), logs.1.clone()));
        assert_eq!(launch("the third", false), (None, logs.0.clone(), logs.1.clone()));
        assert_eq!(launch("the tour", true), (Some(None), logs.0, logs.1));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_command_line_is_read_without_ending_the_program() {
        let Ok(CommandLine::Run(args)) = parse(&["--background", "--no-runtime", "--settings", "video", "--open", "vr-view"]) else {
            panic!("these are the app's own arguments");
        };
        assert!(args.background && args.no_runtime && !args.start_runtime && args.tour.is_none());
        assert!(matches!(parse(&["--start-runtime"]), Ok(CommandLine::Run(args)) if args.start_runtime));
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
