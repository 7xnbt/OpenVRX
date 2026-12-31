//! The OpenVRX application: the status window (the main window), its menus,
//! the secondary windows, notifications and supervision of the runtime.

mod crashes;
mod ending;
mod first_room;
mod runtime;
mod secondary;
mod touring;
mod updating;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{ViewportBuilder, ViewportCommand};
use openvrx_assets::AssetLibrary;
use openvrx_brand::color::{IconColors, Mode};
use openvrx_brand::look::Appearance;
use openvrx_brand::theme::{self, FontReport, Tone};
use openvrx_core::events::RuntimeEvent;
use openvrx_ipc::Endpoint;

use crate::announce::Announcements;
use crate::backend::{Backend, Command, PollRate, Task, Update, Watch};
use crate::config_edit::Step;
use crate::daemon::DaemonControl;
use crate::devicon::DeviceIcons;
use crate::menu::{MenuEnv, Menus};
use crate::model::{ConsoleKind, Model, Notice};
use crate::pages::personalize::Section;
use crate::pages::PageState;
use crate::platform;
use crate::prefs::{Follow, Loaded, Prefs};
use crate::render::{RenderStats, Renderer};
use crate::sound;
use crate::status::{StatusCtx, StatusWindow};
use crate::toasts::Toasts;
use crate::tour::Tour;
use crate::windows::console::ConsoleWindow;
use crate::windows::perf::PerfWindow;
use crate::windows::report::ReportWindow;
use crate::windows::settings::SettingsWindow;
use crate::windows::camera::CameraWindow;
use crate::windows::vrview::VrView;
use crate::zoom::Zoom;
use crate::Programs;

pub use crate::page::Page;
pub use crate::windows::WindowKind;

/// The thread that ends the runtime once the windows are gone.
pub(crate) type LastThread = Arc<Mutex<Option<std::thread::JoinHandle<ending::Ended>>>>;

/// The runtime as the user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeView {
    Running,
    Starting,
    Stopping,
    Stopped,
}

/// Something a window, menu or page asks the application to do.
#[derive(Debug, Clone)]
pub enum AppAction {
    StartRuntime,
    StopRuntime,
    RestartRuntime,
    /// Open Settings at a category.
    Navigate(Page),
    /// Open (or focus) a window.
    Open(WindowKind),
    /// Open Settings → Devices with a device selected.
    ShowDevice(u32),
    SavePrefs,
    /// Switch between light and dark.  Ends following Windows or the time.
    SetMode(Mode),
    /// Open Settings → Personalize at one of its sections.
    Personalize(Section),
    /// Dock the performance graph in the status window, or remove it.
    ShowStatusGraph(bool),
    SetAutostart(bool),
    Notify(Notice),
    /// Show a notification as an example, also when the settings leave out
    /// its kind.
    NotifyExample(Notice),
    /// Send a command to the runtime.
    Send(Command),
    /// The settings for standing in for SteamVR were changed in the runtime's
    /// file while no runtime ran.
    CompatStored(openvrx_config::compat::CompatConfig),
    /// Stand in for SteamVR while OpenVRX is open, or no longer.  Changes the
    /// running runtime's settings.
    ActAsSteamVr(bool),
    /// Write a problem report, also without a runtime.  The window with it
    /// opens, and with `reveal` its folder does, too.
    Report {
        reveal: bool,
    },
    /// Open a folder, made first if it isn't there yet.
    OpenFolder(PathBuf),
    /// Show a file in its folder.
    ShowFile(PathBuf),
    /// Run a console command.
    Console(String),
    /// Print a console note.
    ConsoleInfo(String),
    ClearConsole,
    /// Quit OpenVRX.
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    None,
    Starting(f64),
    Stopping(f64),
    Restarting(f64),
}

// ---------------------------------------------------------------------------
// Application

/// Command-line options.
#[derive(Debug, Clone, Default)]
pub struct Args {
    /// Started at login: open minimized.
    pub background: bool,
    /// Do not start the runtime automatically.  After an update the version
    /// before starts this one so, or with the next argument, whichever keeps
    /// VR as it was: both have to stay known.
    pub no_runtime: bool,
    /// Start the runtime, whatever the settings say.
    pub start_runtime: bool,
    /// Open Settings at this category.
    pub settings: Option<Page>,
    /// Open these windows.
    pub open: Vec<WindowKind>,
    /// Screenshot tour output directory.
    pub tour: Option<PathBuf>,
    /// Take only the screenshots whose names start like this.
    pub shots: Vec<String>,
}

impl Args {
    fn starts_runtime(&self, prefs: &Prefs) -> bool {
        self.start_runtime || (prefs.start_runtime_on_launch && !self.no_runtime)
    }
}

struct OpenWindow {
    builder: ViewportBuilder,
    /// It is to come to the front, as soon as it is there.
    focus: bool,
    /// Its first frame is painted.  The window is hidden until then, so it
    /// doesn't open blank.
    painted: bool,
    /// The interface size changed, and the window should change with it.
    refit: bool,
}

/// The part of the screen that menus and notifications should stay in, in
/// points: the monitor the status window is on, without the taskbar.
fn screen_area(ctx: &egui::Context) -> Option<egui::Rect> {
    let (window, monitor, minimized) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size, i.viewport().minimized == Some(true)));
    let scale = ctx.pixels_per_point();
    // Nothing is known about the place of a minimized window, so the main
    // monitor does.
    window
        .map(|w| if minimized { egui::Pos2::ZERO } else { w.center() * scale })
        .and_then(platform::work_area)
        .map(|pixels| pixels / scale)
        .or_else(|| monitor.map(|size| egui::Rect::from_min_size(egui::Pos2::ZERO, size)))
}

/// The application.
pub struct App {
    backend: Backend,
    endpoint: Endpoint,
    daemon: DaemonControl,
    announcements: Announcements,
    model: Model,
    prefs: Prefs,
    state: PageState,
    status: StatusWindow,
    menus: Menus,
    icons: DeviceIcons,
    library: Arc<AssetLibrary>,
    renderer: Arc<Mutex<Renderer>>,
    render_stats: Arc<Mutex<RenderStats>>,
    settings: SettingsWindow,
    vrview: VrView,
    camera: CameraWindow,
    perf: PerfWindow,
    console: ConsoleWindow,
    report: ReportWindow,
    open: BTreeMap<&'static str, (WindowKind, OpenWindow)>,
    toasts: Toasts,
    action: Action,
    autostart_pending: bool,
    /// The runtime may be started once more if another one is in the way.
    autostart_again: bool,
    /// When a runtime was found instead of started.
    found: Option<f64>,
    /// The runtime has said that it ends.
    runtime_leaves: bool,
    /// It was to end, whoever wanted that, since this app started it.
    told_to_end: bool,
    crashes: crashes::Crashes,
    rate: Option<PollRate>,
    watch: Watch,
    /// The look the windows have, and what was wrong with its font.
    applied: Appearance,
    font_problem: Option<String>,
    zoom: Zoom,
    /// The zoom factor the windows have now.
    zoom_shown: f32,
    /// When the automatic mode was checked last.
    mode_checked: f64,
    on_top: bool,
    /// When the runtime was asked to stop, since this app started it.
    stop_asked: Option<f64>,
    tour: Option<Tour>,
    minimize_pending: bool,
    /// What the remembered VR View waits for before it opens.
    vr_view_waits: Option<secondary::VrViewWait>,
    last_failure: Option<String>,
    window_icon: Arc<egui::IconData>,
    pixels_per_point: f32,
    prefs_dirty_at: Option<f64>,
    /// Whether changes are written to the preferences file.
    saving: bool,
    /// Asks for a play area until there is one.
    first_room: first_room::FirstRoom,
    instance: Option<platform::SingleInstance>,
    updating: updating::Updating,
    /// Where the thread goes that ends the runtime at last.
    last_thread: Option<LastThread>,
}

impl App {
    /// Build the app.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        args: Args,
        programs: Programs,
        loaded: Loaded,
        instance: Option<platform::SingleInstance>,
        minimized: bool,
        last_thread: LastThread,
    ) -> Self {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        platform::when_told_to_end({
            let ctx = cc.egui_ctx.clone();
            move || ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close)
        });
        let no_runtime = args.no_runtime;
        let app = Self::talking_to(openvrx_ipc::protocol::endpoint(), cc.egui_ctx.clone(), args, programs, loaded, instance, minimized);
        let mut app = App { last_thread: Some(last_thread), ..app };
        app.look_for_updates(&cc.egui_ctx, no_runtime);
        app
    }

    /// Build the app for the runtime at `endpoint`.
    fn talking_to(
        endpoint: Endpoint,
        ctx: egui::Context,
        args: Args,
        programs: Programs,
        loaded: Loaded,
        mut instance: Option<platform::SingleInstance>,
        minimized: bool,
    ) -> Self {
        let Loaded { mut prefs, notice, save } = loaded;
        if args.tour.is_none() {
            prefs.follow_mode(platform::system_mode(), platform::time_of_day());
        }
        let appearance = prefs.appearance();
        let fonts = theme::install_look(&ctx, &appearance);
        if !fonts.missing.is_empty() {
            tracing::info!(missing = ?fonts.missing, "some system fonts are missing; using built-in faces for them");
        }
        let zoom = Zoom::new(prefs.zoom, ctx.zoom_factor());
        ctx.set_zoom_factor(prefs.zoom);

        if let Some(instance) = &mut instance {
            let ctx = ctx.clone();
            instance.listen(move || {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.request_repaint();
            });
        }

        programs.announcements.show_in(ctx.clone());
        let library = Arc::new(AssetLibrary::new(crate::art::device_art(programs.art.as_deref())));
        {
            let ctx = ctx.clone();
            library.set_waker(move || ctx.request_repaint());
        }
        let renderer = Arc::new(Mutex::new(Renderer::new(library.clone())));
        let render_stats = renderer.lock().map(|r| r.stats()).unwrap_or_default();

        let mut settings = SettingsWindow::default();
        if let Some(page) = Page::from_key(&prefs.last_category) {
            settings.page = page;
        }
        let window_icon = Arc::new(openvrx_brand::mark::window_icon(256, &IconColors::from_swatches(&prefs.look.swatches)));
        let tour = args.tour.clone().map(|dir| Tour::new(dir, &args.shots, &prefs.look));
        let mut app = App {
            backend: Backend::start(ctx.clone(), endpoint.clone()),
            endpoint,
            daemon: DaemonControl::new(programs.runtime),
            announcements: programs.announcements,
            model: Model::default(),
            state: PageState::default(),
            status: StatusWindow::default(),
            menus: Menus::default(),
            icons: DeviceIcons::new(library.clone()),
            library,
            renderer,
            render_stats,
            settings,
            vrview: VrView::default(),
            camera: CameraWindow::default(),
            perf: PerfWindow::default(),
            console: ConsoleWindow::default(),
            report: ReportWindow::default(),
            open: BTreeMap::new(),
            toasts: Toasts::default(),
            action: Action::None,
            autostart_pending: args.starts_runtime(&prefs),
            autostart_again: args.starts_runtime(&prefs),
            found: None,
            runtime_leaves: false,
            told_to_end: false,
            crashes: crashes::Crashes::new(openvrx_core::logging::log_dir()),
            rate: None,
            watch: Watch::default(),
            applied: appearance,
            font_problem: None,
            zoom,
            zoom_shown: prefs.zoom,
            mode_checked: 0.0,
            on_top: prefs.skin.always_on_top,
            stop_asked: None,
            tour,
            minimize_pending: minimized,
            vr_view_waits: None,
            last_failure: None,
            window_icon,
            pixels_per_point: ctx.pixels_per_point(),
            prefs_dirty_at: None,
            // The tour changes skins and windows; keep the user's file.
            saving: save && args.tour.is_none(),
            prefs,
            first_room: first_room::FirstRoom::new(args.tour.is_some()),
            instance,
            updating: updating::Updating::default(),
            last_thread: None,
        };
        if !app.prefs.show_splash || app.prefs.reduce_motion {
            app.status.skip_boot();
        }
        app.font_loaded(fonts, 0.0);
        if let Some(notice) = notice {
            app.notify(notice, 0.0);
        }
        if app.prefs.vr_view.open && app.tour.is_none() {
            if minimized {
                app.vr_view_waits = Some(secondary::VrViewWait::Minimized { asked: None });
            } else {
                app.restore_vr_view();
            }
        }
        if let Some(page) = args.settings {
            app.navigate(page, 0.0);
        }
        for kind in args.open {
            app.open_window(kind);
        }
        if !app.prefs.guide_seen && app.tour.is_none() && !args.background {
            app.open_window(WindowKind::Guide);
        }
        app
    }

    fn notify(&mut self, notice: Notice, now: f64) {
        if self.prefs.notices.level.shows(notice.tone) {
            self.show_notice(notice, now);
        }
    }

    fn show_notice(&mut self, notice: Notice, now: f64) {
        let tone = notice.tone;
        if self.toasts.push(notice, &self.prefs.notices, now) && self.tour.is_none() {
            sound::play(&self.prefs.notices, tone);
        }
    }

    /// Open a window.  One that is open already comes to the front.
    fn open_window(&mut self, kind: WindowKind) {
        self.add_window(kind);
        if let Some((_, window)) = self.open.get_mut(kind.key()) {
            window.focus = true;
        }
    }

    /// Open a window unless it is open.
    fn add_window(&mut self, kind: WindowKind) {
        if kind == WindowKind::VrView {
            self.vr_view_waits = None;
        }
        if !self.is_open(kind) {
            let builder = crate::windows::builder(kind, &self.prefs, &self.window_icon, self.pixels_per_point);
            self.open.insert(kind.key(), (kind, OpenWindow { builder, focus: false, painted: false, refit: false }));
        }
    }

    fn is_open(&self, kind: WindowKind) -> bool {
        self.open.contains_key(kind.key())
    }

    fn navigate(&mut self, page: Page, now: f64) {
        if page.advanced() && !self.prefs.advanced {
            self.prefs.advanced = true;
        }
        self.settings.go(page, now);
        if page == Page::About {
            // Its top has what there is to do about an update.
            self.settings.scroll_to = Some(0.0);
        }
        self.prefs.last_category = page.key().to_owned();
        self.open_window(WindowKind::Settings);
    }

    fn show_file(&mut self, path: &Path, now: f64) {
        if let Err(e) = platform::reveal_path(path) {
            self.notify(Notice::new(Tone::Bad, format!("Couldn't open {}", platform::FILE_MANAGER), e), now);
        }
    }

    fn handle(&mut self, ctx: &egui::Context, actions: Vec<AppAction>, now: f64) {
        for action in actions {
            match action {
                AppAction::StartRuntime => self.start_runtime(now),
                AppAction::StopRuntime => self.stop_runtime(now, false),
                AppAction::RestartRuntime => {
                    if self.model.connected() || self.daemon.running() {
                        self.stop_runtime(now, true)
                    } else {
                        self.start_runtime(now)
                    }
                }
                AppAction::Navigate(page) => self.navigate(page, now),
                AppAction::Open(kind) => self.open_window(kind),
                AppAction::ShowDevice(id) => {
                    self.state.devices.selected = Some(id);
                    self.navigate(Page::Devices, now);
                }
                AppAction::SavePrefs => {
                    self.save_prefs(now);
                    // The change may have been about what the mode follows.
                    self.mode_checked = f64::NEG_INFINITY;
                }
                AppAction::SetMode(mode) => {
                    self.prefs.choose_mode(mode);
                    self.save_prefs(now);
                }
                AppAction::Personalize(section) => {
                    self.state.personalize.go(section);
                    self.navigate(Page::Personalize, now);
                }
                AppAction::ShowStatusGraph(on) => {
                    self.prefs.status_graph = on;
                    self.save_prefs(now);
                }
                AppAction::SetAutostart(on) => match std::env::current_exe() {
                    Ok(exe) => match platform::set_autostart(on, &exe) {
                        Ok(()) => self.state.startup.autostart = on,
                        Err(e) => self.notify(Notice::new(Tone::Bad, "Couldn't change launch at login", e), now),
                    },
                    Err(e) => self.notify(Notice::new(Tone::Bad, "Couldn't change launch at login", e.to_string()), now),
                },
                AppAction::Notify(n) => self.notify(n, now),
                AppAction::NotifyExample(n) => self.show_notice(n, now),
                AppAction::Send(cmd) => self.backend.send(cmd),
                // What an earlier runtime said is out of date.
                AppAction::CompatStored(compat) => {
                    if let Some(config) = &mut self.model.config {
                        config.compat = compat;
                    }
                }
                AppAction::ActAsSteamVr(on) => {
                    let config = self.state.config.current(&self.model).filter(|_| self.model.connected());
                    let done = match config {
                        Some(mut config) => {
                            config.compat.act_as_steamvr = on;
                            self.state.config.set(config, now)
                        }
                        None => Err(Notice::new(Tone::Warn, "This can't be changed now", "The runtime that has this setting isn't running.")),
                    };
                    if let Err(notice) = done {
                        self.notify(notice, now);
                    }
                }
                AppAction::Report { reveal } => {
                    self.open_window(WindowKind::Report);
                    let connected = self.model.connected();
                    if self.report.begin(reveal, connected, now) {
                        // What came of the last one says nothing about this.
                        self.model.report = None;
                        if connected {
                            self.backend.send(Command::Report);
                        }
                    }
                }
                AppAction::ShowFile(path) => self.show_file(&path, now),
                AppAction::OpenFolder(path) => {
                    if let Err(e) = std::fs::create_dir_all(&path).map_err(|e| e.to_string()).and_then(|()| platform::open_path(&path)) {
                        self.notify(Notice::new(Tone::Bad, "Couldn't open the folder", e), now);
                    }
                }
                AppAction::Console(line) => {
                    self.model.console_line(ConsoleKind::Input, line.clone());
                    self.model.console_pending += 1;
                    self.backend.send(Command::Console(line));
                }
                AppAction::ConsoleInfo(text) => self.model.console_line(ConsoleKind::Info, text),
                AppAction::ClearConsole => self.model.console.clear(),
                AppAction::Exit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        // They come to the front in the next frame, which nothing else may
        // ask for.
        if self.open.values().any(|(_, window)| window.focus) {
            ctx.request_repaint();
        }
    }

    /// Switch between light and dark when Windows did, or it is time.
    fn follow_mode(&mut self, ctx: &egui::Context, now: f64) {
        const EVERY: f64 = 2.0;
        if self.prefs.auto_mode.follow == Follow::Off || self.tour.is_some() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs_f64(EVERY));
        if now - self.mode_checked >= EVERY {
            self.mode_checked = now;
            if self.prefs.follow_mode(platform::system_mode(), platform::time_of_day()) {
                tracing::info!(mode = self.prefs.look.mode.key(), "the interface followed to another mode");
                self.save_prefs(now);
            }
        }
    }

    /// Show the surroundings of the VR View in the headset, too.
    fn headset_surroundings(&mut self, now: f64) {
        // The tour tries out themes, maybe on a runtime somebody uses.
        if self.tour.is_some() || !self.prefs.headset_environment.follow {
            return;
        }
        let Some(mut config) = self.state.config.current(&self.model) else { return };
        let before = self.prefs.headset_environment.clone();
        let wanted = self.prefs.environment.for_headset(&self.prefs.look.swatches);
        if self.prefs.headset_environment.step(wanted, &mut config) {
            if let Err(notice) = self.state.config.set(config, now) {
                self.notify(notice, now);
            }
        }
        if self.prefs.headset_environment != before {
            self.prefs_dirty_at.get_or_insert(now);
        }
    }

    /// Tell the user when the font they chose isn't what they see.
    fn font_loaded(&mut self, report: FontReport, now: f64) {
        if let Some(problem) = &report.problem {
            tracing::warn!("{problem}");
            self.notify(Notice::new(Tone::Warn, "The font isn't used as you chose it", problem.clone()), now);
        }
        self.font_problem = report.problem;
    }

    /// Make the interface as large as the setting says, or the setting what
    /// the user chose with Ctrl and + or −.
    fn apply_zoom(&mut self, ctx: &egui::Context, now: f64) {
        let before = self.prefs.zoom;
        let shown = ctx.zoom_factor();
        if let Some(factor) = self.zoom.step(shown, &mut self.prefs.zoom) {
            ctx.set_zoom_factor(factor);
        }
        if before != self.prefs.zoom {
            self.prefs_dirty_at.get_or_insert(now);
        }
        // The windows keep their size in points, so they grow with what is in
        // them.
        if shown != self.zoom_shown {
            self.prefs.move_windows(shown / std::mem::replace(&mut self.zoom_shown, shown));
            for (_, window) in self.open.values_mut() {
                window.refit = true;
            }
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context, now: f64) {
        let wanted = self.prefs.appearance();
        if wanted != self.applied {
            theme::apply_look(ctx, &wanted);
            if wanted.look.swatches != self.applied.look.swatches {
                self.window_icon = Arc::new(openvrx_brand::mark::window_icon(256, &IconColors::from_swatches(&wanted.look.swatches)));
                ctx.send_viewport_cmd(ViewportCommand::Icon(Some(self.window_icon.clone())));
            }
            if wanted.look.font != self.applied.look.font {
                let report = theme::install_font(ctx, &wanted.look.font);
                self.font_loaded(report, now);
            }
            self.applied = wanted;
        }
        if self.prefs.skin.always_on_top != self.on_top {
            self.on_top = self.prefs.skin.always_on_top;
            let level = if self.on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
        }
    }

    fn save_prefs(&mut self, now: f64) {
        self.prefs_dirty_at = None;
        if !self.saving {
            return;
        }
        if let Err(e) = self.prefs.save() {
            self.notify(Notice::new(Tone::Bad, "Couldn't save your settings", e.to_string()), now);
        }
    }

    /// Save the preferences while closing.  No window is left to show an
    /// error in, so it goes to the log.
    fn save_prefs_on_exit(&self) {
        if !self.saving {
            return;
        }
        if let Err(e) = self.prefs.save() {
            tracing::error!(error = %e, path = %Prefs::path().display(), "could not save the preferences");
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // The status window paints its own (rounded, possibly translucent)
        // background; everything outside it stays transparent.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        self.pixels_per_point = ctx.pixels_per_point();
        crate::tour::collect(ctx);
        self.start_minimized(ctx, now);
        for update in self.backend.drain() {
            if matches!(update, Update::Done(Task::SaveSettings, Err(_))) {
                self.state.config.refused();
            }
            self.runtime_leaves |= matches!(update, Update::Event(RuntimeEvent::ShuttingDown));
            for notice in self.model.apply(update) {
                self.notify(notice, now);
            }
        }
        for notice in self.announcements.take() {
            self.notify(notice, now);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        for why in platform::take_problems() {
            self.notify(Notice::new(Tone::Bad, "Couldn't show a file dialog", why), now);
        }
        match self.report.step(ctx, &self.model, self.last_failure.as_deref(), now) {
            Some(Ok(path)) => self.show_file(&path, now),
            Some(Err(e)) => self.notify(Notice::new(Tone::Bad, "Couldn't write the report", e), now),
            None => {}
        }
        self.supervise(now);
        self.leave_with_the_runtime(ctx);
        self.step_updates(ctx, now);
        match self.state.config.step(self.model.config.as_ref(), self.model.connected(), now) {
            Some(Step::Send(toml)) => self.backend.send(Command::SetConfig(toml)),
            Some(Step::Tell(notice)) => self.notify(notice, now),
            None => {}
        }
        self.headset_surroundings(now);
        self.poll_rates(ctx);
        self.follow_mode(ctx, now);
        self.apply_theme(ctx, now);
        self.apply_zoom(ctx, now);

        let mut actions = Vec::new();
        let view = self.view();

        // The status window (root viewport).  Nobody sees a minimized one.
        let detail = self.last_failure.clone();
        if ctx.input(|i| i.viewport().minimized != Some(true)) {
            let config = self.state.config.current(&self.model);
            let mut sc = StatusCtx {
                model: &self.model,
                config: config.as_ref(),
                prefs: &self.prefs,
                view,
                icons: &mut self.icons,
                menus: &mut self.menus,
                now,
                actions: &mut actions,
                detail: detail.as_deref(),
            };
            self.status.show(ctx, &mut sc);
        }
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
            let pos = [r.min.x, r.min.y];
            if self.prefs.status_pos != Some(pos) && ctx.input(|i| i.viewport().minimized != Some(true)) {
                self.prefs.status_pos = Some(pos);
                self.prefs_dirty_at.get_or_insert(now);
            }
        }

        // Menus.
        let screen = screen_area(ctx);
        let env = MenuEnv {
            view,
            connected: self.model.connected(),
            devices: &self.model.devices,
            dashboard: self.model.live.dashboard,
            prefs: &self.prefs,
        };
        actions.extend(self.menus.show(ctx, &env, screen, now));

        // Secondary windows.
        self.windows(ctx, now, &mut actions);
        let room_shown = self.is_open(WindowKind::RoomSetup) || (self.is_open(WindowKind::Settings) && self.settings.page == Page::Room);
        actions.extend(self.first_room.step(&self.model, room_shown, now));
        self.handle(ctx, actions, now);

        // Windows keeps a minimized window far outside the screen.
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        let window = ctx.input(|i| i.viewport().inner_rect).filter(|_| !minimized);
        let anchor = window.map(|r| r.shrink(crate::status::margin(&self.prefs.skin)));
        self.toasts.show(ctx, &self.prefs, anchor, screen, now);

        if self.prefs_dirty_at.is_some_and(|t| now - t > 2.0) {
            self.save_prefs(now);
        }

        self.handle_close(ctx, now);

        if let Some(tour) = self.tour.as_mut() {
            let requests = tour.step(ctx, &self.model, now);
            for request in requests {
                self.apply_tour(ctx, request, now);
            }
        }

        if let Some(wait) = self.frame_wait(view) {
            ctx.request_repaint_after(wait);
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        platform::hide_windows();
        self.close_after_an_update();
        self.save_prefs_on_exit();
        // From here on OpenVRX can be started again: the settings are saved,
        // and only this app's runtime is still to end.
        let instance = self.instance.take();
        if self.makes_way() {
            // But not the version that is about to be replaced.  The installer
            // starts the new one when this process has ended, which frees it.
            std::mem::forget(instance);
        }
        if let Some(last_thread) = &self.last_thread {
            ending::end_process_at_last();
            let last_thread = Arc::clone(last_thread);
            let ending = self.ending().and_then(ending::Ending::start);
            *last_thread.lock().unwrap_or_else(PoisonError::into_inner) = ending;
        }
        if let Some(gl) = gl {
            if let Ok(mut r) = self.renderer.lock() {
                r.destroy(gl);
            }
        }
        // "Quit" in macOS' menu ends the process right after this, and the
        // runtime would stay.
        #[cfg(target_os = "macos")]
        if let Some(last_thread) = &self.last_thread {
            let ending = last_thread.lock().unwrap_or_else(PoisonError::into_inner).take();
            if ending.is_some_and(|thread| thread.join().is_err()) {
                tracing::error!("stopping the runtime failed");
            }
        }
    }
}
