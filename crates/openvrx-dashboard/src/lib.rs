//! The dashboard in the headset: the panel with the library, the running
//! application, the PC's desktop and the settings that opens with the system
//! button, the bar below it, the keyboard, and short messages.
//!
//! It is a program of its own.  The daemon starts it, and [`run`] is all of
//! it.
//!
//! ```text
//! app        waits, and does what is needed in a frame
//!   hands      reads the controllers from shared memory
//!   direct     who may use the desktop in the room without the dashboard
//!   taking     what the game doesn't get of them meanwhile
//!   pointer    turns them into one pointer, steady and smooth
//!   places     what that pointer meets: placement, geometry
//!   ui         the panels, functions of a State that answer with Actions
//!   easel      runs egui for them and paints with gpu
//!   stage      the session, its overlays and their textures
//!   cues       which click is heard, and as what
//! worker     a second connection for everything that may take a while
//! ```

pub mod aim;
mod app;
pub mod cues;
pub mod desktop;
pub mod direct;
pub mod easel;
pub mod fingers;
pub mod geometry;
pub mod gpu;
pub mod hands;
pub mod notices;
pub mod pictures;
pub mod placement;
pub mod places;
pub mod pointer;
pub mod remote;
pub mod screen;
#[doc(hidden)]
pub mod sample;
pub mod snap;
pub mod sound;
pub mod stage;
pub mod state;
pub mod taking;
pub mod ui;
pub mod worker;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[doc(hidden)]
pub use app::{Probe, Seen};

use desktop::{DesktopInput, DesktopSource};
use openvrx_audio::cues::{CuePlayer, Player};
use openvrx_client::{AppIdentity, ConnectOptions};
use openvrx_ipc::protocol::ClientKind;
use sound::SoundControl;

/// What the dashboard uses of the PC besides the headset.  Tests put
/// something else in its place.
pub trait Parts: Send + Sync {
    /// The loudness.  Called on the thread that uses it.
    fn sound(&self) -> Box<dyn SoundControl>;
    /// What plays the dashboard's own sounds.
    fn cues(&self) -> Box<dyn CuePlayer>;
    /// Pictures of the monitors.
    fn desktop(&self) -> Box<dyn DesktopSource>;
    /// The PC's mouse and keyboard.
    fn input(&self) -> Box<dyn DesktopInput>;
}

/// The PC itself.
#[derive(Debug, Default)]
pub struct ThisPc;

#[cfg(windows)]
impl Parts for ThisPc {
    fn sound(&self) -> Box<dyn SoundControl> {
        Box::new(sound::WindowsSound::new())
    }

    fn cues(&self) -> Box<dyn CuePlayer> {
        Box::new(Player::start())
    }

    fn desktop(&self) -> Box<dyn DesktopSource> {
        Box::new(desktop::capture::Duplication::new())
    }

    fn input(&self) -> Box<dyn DesktopInput> {
        Box::new(desktop::input::WindowsInput)
    }
}

#[cfg(target_os = "linux")]
impl Parts for ThisPc {
    fn sound(&self) -> Box<dyn SoundControl> {
        Box::new(sound::PulseSound::new())
    }

    fn cues(&self) -> Box<dyn CuePlayer> {
        Box::new(Player::start())
    }

    fn desktop(&self) -> Box<dyn DesktopSource> {
        Box::new(desktop::missing::NoDesktop)
    }

    fn input(&self) -> Box<dyn DesktopInput> {
        Box::new(desktop::missing::NoDesktop)
    }
}

/// How to run the dashboard.  The default is what the daemon needs.
pub struct DashboardOptions {
    /// How to find the runtime.  It has to be as
    /// [`ClientKind::ControlPanel`].
    pub connect: ConnectOptions,
    /// The file with the look, an [`openvrx_brand::look::Appearance`] in
    /// TOML among other things: the settings of the app on the desktop.  It
    /// is read again when it changes.  `None` for the usual look.
    pub appearance: Option<PathBuf>,
    /// Folder for what the dashboard remembers.
    pub folder: PathBuf,
    /// File to write a log to.  `None` leaves logging to the caller.
    pub log: Option<PathBuf>,
    /// Speakers, sounds, monitors, mouse and keyboard.
    pub parts: Arc<dyn Parts>,
    /// Show the room page by itself while no play area is set up and the
    /// headset is worn.
    pub ask_for_room: bool,
    /// For tests.
    #[doc(hidden)]
    pub probe: Option<Arc<Probe>>,
}

impl Default for DashboardOptions {
    fn default() -> Self {
        let executable = std::env::current_exe().unwrap_or_default();
        let identity = AppIdentity { name: "OpenVRX dashboard".into(), executable, app_key: "openvrx.dashboard".into() };
        let folder = openvrx_core::logging::runtime_dir();
        Self {
            connect: ConnectOptions { identity, client: ClientKind::ControlPanel, start_runtime: false, timeout: Duration::from_secs(10) },
            appearance: Some(folder.join("ui.toml")),
            folder,
            log: Some(openvrx_core::logging::log_dir().join("openvrx-dashboard.log")),
            parts: Arc::new(ThisPc),
            ask_for_room: true,
            probe: None,
        }
    }
}

/// How long a dashboard that is just ending may still have its log open.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// Run the dashboard until the runtime ends.  Returns the process's exit
/// code: 0, or 1 when there is no runtime to connect to.
pub fn run(options: DashboardOptions) -> i32 {
    if let Some(log) = &options.log {
        // The runtime starts one, but a second one can be started by hand.
        if !openvrx_core::logging::is_free_within(log, LAST_WORDS) {
            eprintln!("another dashboard writes to {}, so this one writes no log", log.display());
        } else if let Err(error) = openvrx_core::logging::init_tracing_with_file("info", log) {
            // Nobody may be there to read it, but it costs nothing.
            eprintln!("no log in {}: {error}", log.display());
        }
        // It has no window, so a panic would leave no trace.
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            tracing::error!(%info, "the dashboard crashed");
            before(info);
        }));
    }
    match app::App::new(options) {
        Ok(app) => app.run(),
        Err(error) => {
            tracing::error!(%error, "the dashboard can't connect to the runtime");
            1
        }
    }
}
