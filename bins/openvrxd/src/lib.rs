//! The OpenVRX runtime: one process that owns everything VR.
//!
//! ```text
//!  devices       Runtime (openvrx-core), fed by SteamVR's drivers for the
//!                hardware that is plugged in, or by made-up hardware
//!  programs      SessionManager (openvrx-sessions): shared memory, limits, overlays
//!  compositor    draws what the headset shows (openvrx-compositor)
//!  housekeeping  a thread for everything regular
//!  dashboard     a program of its own, kept running
//!  pipe          the server of openvrx-ipc, answering with `Daemon`
//! ```
//!
//! The desktop app, the command line tool, the dashboard and the libraries
//! that VR applications load all talk to it through the pipe.  What has to be
//! fast, poses and frames, goes through shared memory.
//!
//! It logs to `logs/openvrxd.log` in the runtime's folder; the log of the run
//! before is kept as `openvrxd.previous.log`.  Where it crashed is written to
//! `logs/openvrxd.crash.txt`.

pub mod daemon;
pub mod dashboard;
pub mod options;

mod apps;
mod awake;
mod base_stations;
mod camera_view;
mod client_files;
mod comfort;
mod compat;
mod compositor;
mod console;
mod crash;
mod devices;
mod firmware;
#[cfg(target_os = "linux")]
pub mod headset_picture;
mod headset_tracker;
mod host;
mod housekeeping;
mod instance;
mod locked;
mod names;
mod pairing;
mod room;
mod service;
mod settings;
mod simulation;
mod system;
mod timing;

use std::sync::{mpsc, Arc, Weak};
use std::time::Duration;

use openvrx_core::crash_report::CrashReport;
use openvrx_core::logging;
use openvrx_core::runtime::Runtime;
use openvrx_drivers::DriverHost;
use openvrx_ipc::launch::RuntimeProgram;
use openvrx_ipc::server::Subscribers;
use openvrx_ipc::{serve, ServerHub, Service};
use tokio::sync::{broadcast, watch};

use crate::daemon::Daemon;
pub use crate::client_files::ClientLibraries;
use crate::dashboard::Program;
use crate::instance::OnlyRuntime;
use crate::options::{CommandLine, Options};
pub use crate::system::end_process;
use crate::system::{raise_priority, FineTimer, Told};

/// Exit code when something went wrong.
pub const EXIT_FAILED: i32 = 1;
/// Exit code for a command line that makes no sense.
pub const EXIT_USAGE: i32 = 2;
/// Exit code when there is a runtime already.
pub const EXIT_ALREADY_RUNNING: i32 = 3;

/// Longest time for stopping everything.  After that the process ends with
/// whatever hangs in it.
const LONGEST_END: Duration = Duration::from_secs(20);

/// How to start the parts of OpenVRX that have a process of their own.
#[derive(Debug, Clone, Default)]
pub struct Programs {
    /// The dashboard.  Without it there is none.
    pub dashboard: Option<Program>,
    /// Arguments that make this program the runtime, when it can be something
    /// else too.
    pub mode: Vec<String>,
    /// The libraries for VR programs.  Without them the ones that are there
    /// already stay.
    pub client: Option<ClientLibraries>,
}

/// Run the runtime until it is told to end.  Returns the process's exit
/// code.
pub fn main(arguments: &[String], programs: Programs) -> i32 {
    let (options, unknown) = match options::parse(arguments) {
        CommandLine::Run(options, unknown) => (options, unknown),
        CommandLine::Print(text) => {
            println!("{text}");
            return 0;
        }
        CommandLine::Refuse(text) => {
            eprintln!("openvrxd: {text}");
            return EXIT_USAGE;
        }
    };
    for argument in &unknown {
        eprintln!("openvrxd: {argument} means nothing here");
    }
    if options.dry_run {
        logging::init_tracing("warn");
        return dry_run(&options);
    }
    let threads = tokio::runtime::Builder::new_multi_thread().worker_threads(4).thread_name("requests").enable_all().build();
    let threads = match threads {
        Ok(threads) => threads,
        Err(error) => {
            eprintln!("openvrxd: cannot start threads: {error}");
            return EXIT_FAILED;
        }
    };
    let code = threads.block_on(async {
        let _only = match OnlyRuntime::claim().await {
            Ok(claim) => claim,
            Err(reason) => {
                eprintln!("openvrxd: {reason}");
                return EXIT_ALREADY_RUNNING;
            }
        };
        if let Err(error) = logging::init_tracing_with_file("info", &logging::daemon_log_path()) {
            logging::init_tracing("info");
            tracing::warn!(%error, "the log file can't be opened");
        }
        log_panics();
        tracing::info!(build = %logging::build_id(), pid = std::process::id(), ?arguments, "the runtime starts");
        if let Err(error) = crash::install(&CrashReport::path()) {
            tracing::warn!(%error, "a crash won't be written down");
        }
        for argument in &unknown {
            tracing::warn!(argument, "an argument that means nothing");
        }
        match run(&options, programs, arguments).await {
            Ok(()) => {
                tracing::info!("the runtime has ended");
                0
            }
            Err(error) => {
                tracing::error!(error, "the runtime failed");
                eprintln!("openvrxd: {error}");
                EXIT_FAILED
            }
        }
    });
    // A request that still runs must not keep the process.
    threads.shutdown_timeout(Duration::from_millis(500));
    code
}

async fn run(options: &Options, programs: Programs, arguments: &[String]) -> Result<(), String> {
    let _timer = FineTimer::new();
    let mut told = Told::listen();
    raise_priority();
    #[cfg(target_os = "linux")]
    {
        system::notice_ended_children();
        system::remove_left_behind();
    }
    let daemon = Daemon::new(options)?;
    note_how_to_start(&programs.mode, arguments);
    if let Some(libraries) = &programs.client {
        if let Err(error) = libraries.write() {
            tracing::error!(%error, "the libraries for VR programs can't be written, so programs may not find OpenVRX");
        }
    }
    let hub = ServerHub::default();
    // After the libraries: programs are led to them.
    let compat = compat::start(&daemon, hub.clients.clone());

    tokio::spawn(forward_events(daemon.runtime.events().subscribe(), hub.subscribers.clone()));
    tokio::spawn(apps::help_loading(Arc::clone(&daemon), daemon.runtime.events().subscribe()));
    tokio::spawn(save_room(Arc::clone(&daemon)));
    let housekeeping = daemon.start_housekeeping()?;
    let comfort = comfort::Comfort::start(&daemon, options.simulation.is_none())
        .inspect_err(|error| tracing::warn!(%error, "the sound devices, the idle devices and the leaving warning are left alone"))
        .ok();
    let camera_view = camera_view::CameraView::start(Arc::clone(daemon.runtime.registry().camera()))
        .inspect_err(|error| tracing::warn!(%error, "no window on the desktop can show the headset's camera"))
        .ok();
    let (close, closing) = watch::channel(false);
    let mut server = tokio::spawn(serve(Arc::clone(&daemon) as Arc<dyn Service>, hub, closing));
    let starting = {
        let daemon = Arc::clone(&daemon);
        tokio::task::spawn_blocking(move || {
            daemon.start_compositor();
            daemon.start_devices();
            if let Some(dashboard) = programs.dashboard {
                daemon.start_dashboard(dashboard);
            }
            daemon.start_applications();
            tidy_logs();
        })
    };

    let mut served = None;
    tokio::select! {
        () = daemon.stopped() => {}
        () = told.wait(&daemon) => {}
        result = &mut server => served = Some(result),
    }

    crash::note_ending();
    daemon.devices.host.note_ending();
    end_by_force_after(LONGEST_END, Arc::downgrade(&daemon.devices.host));
    daemon.say_goodbye().await;
    // Programs started from now on find what was there before OpenVRX.
    drop(compat);
    if let Err(error) = starting.await {
        tracing::error!(%error, "starting the devices failed");
    }
    // The system gets its sound devices back, and nothing is turned off any
    // more while the drivers end.
    drop(comfort);
    // The camera goes off before its driver ends.
    drop(camera_view);
    let ended = {
        let daemon = Arc::clone(&daemon);
        tokio::task::spawn_blocking(move || daemon.end()).await
    };
    drop(housekeeping);
    if let Err(error) = ended {
        tracing::error!(%error, "stopping failed");
    }
    // The server answers what it has already been asked.
    close.send_replace(true);
    let served = match served {
        Some(result) => Some(result),
        None => tokio::time::timeout(Duration::from_millis(500), server).await.ok(),
    };
    match served {
        None | Some(Ok(Ok(()))) => Ok(()),
        Some(Ok(Err(error))) => Err(format!("the pipe for programs failed: {error}")),
        Some(Err(error)) => Err(format!("the pipe for programs failed: {error}")),
    }
}

/// Say what would be started.
fn dry_run(options: &Options) -> i32 {
    let config = match openvrx_config::load(&options.config_path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("openvrxd: {}: {error}", options.config_path.display());
            return EXIT_FAILED;
        }
    };
    println!("settings   {} (version {})", options.config_path.display(), config.schema_version);
    let runtime = Runtime::new();
    let devices = match options.simulation {
        Some(profile) => {
            simulation::Simulation::new(profile, &config.tracking).add_to(&runtime);
            format!("simulated: {}", profile.spec().label)
        }
        None => "real hardware".into(),
    };
    println!("devices    {devices}");
    println!("providers  {}", runtime.providers().iter().map(|p| p.display_name().to_owned()).collect::<Vec<_>>().join(", "));
    0
}

/// Tell the libraries in VR applications how to start the runtime.
fn note_how_to_start(mode: &[String], arguments: &[String]) {
    let arguments = [mode, arguments].concat();
    let noted = std::env::current_exe().and_then(|program| RuntimeProgram { program, arguments }.save());
    if let Err(error) = noted {
        tracing::warn!(%error, "applications won't be able to start the runtime by themselves");
    }
}

/// Every program that uses VR gets a log of its own, and nobody else ever
/// removes one.  Not for a second runtime, which may share the folder.
fn tidy_logs() {
    if !openvrx_ipc::protocol::instance_suffix().is_empty() {
        return;
    }
    let removed = logging::tidy_app_logs(&logging::app_log_dir(), std::time::SystemTime::now());
    if removed > 0 {
        tracing::info!(removed, "removed old logs of programs");
    }
}

/// Pass events on to everybody who wants to hear them.
async fn forward_events(mut events: broadcast::Receiver<openvrx_core::events::RuntimeEvent>, subscribers: Subscribers) {
    loop {
        match events.recv().await {
            Ok(event) => subscribers.publish(event).await,
            Err(broadcast::error::RecvError::Lagged(missed)) => tracing::debug!(missed, "events were lost"),
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// Save the room a moment after programs changed it.
async fn save_room(daemon: Arc<Daemon>) {
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    loop {
        interval.tick().await;
        daemon.room.forget_the_silent(std::time::Instant::now());
        if daemon.room.wants_saving() {
            let daemon = Arc::clone(&daemon);
            if let Err(error) = tokio::task::spawn_blocking(move || daemon.save_room()).await {
                tracing::error!(%error, "saving the room failed");
            }
        }
    }
}

/// Drivers are other people's code: one that never returns must not leave a
/// process behind that blocks the next start.
fn end_by_force_after(time: Duration, drivers: Weak<DriverHost>) {
    let watchdog = std::thread::Builder::new().name("watchdog".into()).spawn(move || {
        std::thread::sleep(time);
        tracing::error!("something doesn't stop; the process ends without it");
        // A driver that hangs at every start is left out in the end.  Not
        // even noting that may keep the process.
        let (noted, is_noted) = mpsc::channel();
        let note = move || {
            if let Some(drivers) = drivers.upgrade() {
                drivers.note_forced_end();
            }
            // Fails when that took too long.
            let _ = noted.send(());
        };
        if std::thread::Builder::new().name("last note".into()).spawn(note).is_ok() {
            // It ends either way.
            let _ = is_noted.recv_timeout(Duration::from_secs(1));
        }
        end_process(EXIT_FAILED);
    });
    if let Err(error) = watchdog {
        tracing::warn!(%error, "nothing will end the process if it hangs");
    }
}

fn log_panics() {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        tracing::error!(thread = thread.name().unwrap_or("?"), backtrace = %std::backtrace::Backtrace::force_capture(), "{info}");
        print(info);
    }));
}
