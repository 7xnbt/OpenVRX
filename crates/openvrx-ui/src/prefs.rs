//! Control-center preferences (`ui.toml` in the runtime directory).
//!
//! These are preferences of the desktop app itself; runtime settings live in
//! the daemon's `openvrx.toml` and are edited over IPC.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use openvrx_brand::color::Mode;
use openvrx_brand::look::{Appearance, Look};
use openvrx_brand::theme::Tone;
use serde::{Deserialize, Serialize};

use crate::lenient;
use crate::model::Notice;
use crate::skin::{self, Basis, Skin};
use crate::zoom;

mod auto_mode;
mod camera_window;
mod environment;
mod layout;
mod notices;
mod vr_view;

pub use auto_mode::{AutoMode, Follow, TimeOfDay};
pub use camera_window::CameraWindowPrefs;
pub use environment::{EnvironmentPrefs, HeadsetEnvironment};
pub use layout::{DeviceKind, StatusLayout, Surfaces};
pub use notices::{NoticeLevel, NoticePlace, NoticeSound, Notices};
pub use vr_view::{EyeMode, SteadyProfile, ViewRate, VrViewPrefs, CLOSER, DEAD_ZONE, LATENCY_MS, MARGIN, SPEED};

/// Saved geometry of a window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    /// Outer position in points.
    pub pos: [f32; 2],
    /// Inner size in points.
    pub size: [f32; 2],
}

/// Preferences of the control center.
///
/// The look, `reduce_motion` and `text_scale` are at the top level of the
/// file, so another program can read them as an
/// [`Appearance`](openvrx_brand::look::Appearance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Light or dark, the colors, corners, density and font.
    #[serde(flatten)]
    pub look: Look,
    /// Light and dark without the user.
    pub auto_mode: AutoMode,
    /// Turn off non-essential animation.
    pub reduce_motion: bool,
    /// Text size multiplier.
    pub text_scale: f32,
    /// Interface zoom factor.
    pub zoom: f32,
    /// Status window appearance.
    pub skin: Skin,
    /// What else has the status window's background.
    pub surfaces: Surfaces,
    /// What the status window shows.
    pub status_layout: StatusLayout,
    /// Default environment.
    pub environment: EnvironmentPrefs,
    /// Whether the headset shows the same.
    pub headset_environment: HeadsetEnvironment,
    /// Start the runtime when the control center opens.
    pub start_runtime_on_launch: bool,
    /// Stop the runtime when the control center closes, and close the control
    /// center when the runtime is told to end from elsewhere.
    pub stop_runtime_on_exit: bool,
    /// Open minimized (used together with launch at login).
    pub start_minimized: bool,
    /// Play the start-up animation.
    pub show_splash: bool,
    /// Ask GitHub for a newer version now and then.
    pub check_for_updates: bool,
    /// Desktop notifications.
    pub notices: Notices,
    /// Show the performance graph in the status window.
    pub status_graph: bool,
    /// Show advanced settings.
    pub advanced: bool,
    /// Settings category shown last.
    pub last_category: String,
    /// Status window position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_pos: Option<[f32; 2]>,
    /// Other windows' geometry by key.
    pub windows: BTreeMap<String, WindowPlace>,
    /// The VR View as it was last.
    pub vr_view: VrViewPrefs,
    /// The window with the headset's camera as it was last.
    pub camera_window: CameraWindowPrefs,
    /// The getting-started guide was closed once.
    pub guide_seen: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            look: Look::default(),
            auto_mode: AutoMode::default(),
            reduce_motion: false,
            text_scale: 1.0,
            zoom: 1.0,
            skin: Skin::default(),
            surfaces: Surfaces::default(),
            status_layout: StatusLayout::default(),
            environment: EnvironmentPrefs::default(),
            headset_environment: HeadsetEnvironment::default(),
            start_runtime_on_launch: true,
            stop_runtime_on_exit: true,
            start_minimized: false,
            show_splash: true,
            check_for_updates: true,
            notices: Notices::default(),
            status_graph: false,
            advanced: false,
            last_category: "general".to_owned(),
            status_pos: None,
            windows: BTreeMap::new(),
            vr_view: VrViewPrefs::default(),
            camera_window: CameraWindowPrefs::default(),
            guide_seen: false,
        }
    }
}

/// What came of reading the preferences file.
#[derive(Clone)]
pub struct Loaded {
    pub prefs: Prefs,
    /// What the user should know about it.
    pub notice: Option<Notice>,
    /// Whether changes may be written to the file.  Not when it exists and
    /// couldn't be read: that would replace settings nobody has seen.
    pub save: bool,
}

impl Prefs {
    /// Where preferences are stored.
    pub fn path() -> PathBuf {
        openvrx_core::logging::runtime_dir().join("ui.toml")
    }

    /// Load the preferences.  Values that can't be used have their defaults.
    pub fn load() -> Loaded {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> Loaded {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded { prefs: Prefs::default(), notice: None, save: true },
            Err(e) => {
                tracing::error!(path = %path.display(), error = %e, "ui preferences can't be read; using defaults and saving nothing");
                let body = format!("{e}. OpenVRX uses its defaults and saves no changes until it is started again. The file is {}.", path.display());
                return Loaded { prefs: Prefs::default(), notice: Some(Notice::new(Tone::Bad, "Couldn't read your settings", body)), save: false };
            }
        };
        let (prefs, problems) = Prefs::parse(&String::from_utf8_lossy(&bytes));
        for problem in &problems {
            tracing::warn!(path = %path.display(), "{problem}");
        }
        let notice = (!problems.is_empty()).then(|| {
            // The next save leaves the broken values out, so keep a copy.
            let copy = path.with_extension("toml.broken");
            let kept = match std::fs::write(&copy, &bytes) {
                Ok(()) => format!("The old file is kept as {}.", copy.display()),
                Err(e) => {
                    tracing::warn!(path = %copy.display(), error = %e, "couldn't keep a copy of the broken preferences");
                    String::new()
                }
            };
            Notice::new(Tone::Warn, "Some settings couldn't be read", format!("{} They have their defaults now. {kept}", summary(&problems)))
        });
        Loaded { prefs, notice, save: true }
    }

    /// The preferences in `text`, and what was wrong with it.
    fn parse(text: &str) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let mut table = lenient::table(text, &mut problems);
        migrate(&mut table);
        let old_window = skin::saved_for_larger_window(&table);
        let has_skin = table.contains_key("skin");
        let mut prefs: Prefs = lenient::fit(table, "", &mut problems);
        if !has_skin {
            // Written by hand, with a look but no status window: it gets the
            // one that belongs to the look.
            prefs.skin = Skin::stock(&Basis::of(&prefs.look));
        }
        if old_window {
            // Every window got smaller since: let them open at their new
            // sizes instead of the ones saved for the old layout.
            prefs.skin.resize_old_defaults();
            prefs.windows.clear();
        }
        prefs.sanitize();
        (prefs, problems)
    }

    /// Clamp values a hand-edited file may have pushed out of range.
    pub fn sanitize(&mut self) {
        self.zoom = if self.zoom.is_finite() { self.zoom.clamp(*zoom::RANGE.start(), *zoom::RANGE.end()) } else { 1.0 };
        self.text_scale = if self.text_scale.is_finite() && self.text_scale > 0.0 { self.text_scale.clamp(0.8, 1.4) } else { 1.0 };
        self.environment.sanitize();
        self.status_layout.sanitize();
        self.notices.sanitize();
        self.vr_view.sanitize();
        self.skin.sanitize();
        self.look.elements.sanitize();
        self.look.icons.sanitize();
    }

    /// Write preferences atomically.
    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(path, &text)
    }

    /// Change the look, and with it what is still stock about the status
    /// window.
    pub fn set_look(&mut self, look: Look) {
        self.skin.follow(&Basis::of(&self.look), &Basis::of(&look));
        self.look = look;
    }

    /// Switch between light and dark, for the user: an automatic switch is
    /// turned off, or it would undo this at once.
    pub fn choose_mode(&mut self, mode: Mode) {
        self.auto_mode.follow = Follow::Off;
        self.set_look(Look { mode, ..self.look.clone() });
    }

    /// Switch between light and dark when that is automatic and it is time.
    /// Returns whether something changed.
    pub fn follow_mode(&mut self, windows: Option<Mode>, time: Option<TimeOfDay>) -> bool {
        match self.auto_mode.wanted(windows, time) {
            Some(mode) if mode != self.look.mode => {
                self.set_look(Look { mode, ..self.look.clone() });
                true
            }
            _ => false,
        }
    }

    /// Take over everything Personalize can change, and nothing else.
    pub fn personalize_like(&mut self, other: &Prefs) {
        let Prefs { look, auto_mode, reduce_motion, text_scale, zoom, skin, surfaces, status_layout, environment, notices, status_graph, .. } =
            other.clone();
        *self = Prefs {
            look,
            auto_mode,
            reduce_motion,
            text_scale,
            zoom,
            skin,
            surfaces,
            status_layout,
            environment,
            notices,
            status_graph,
            ..std::mem::take(self)
        };
    }

    /// Keep the windows where they are when the interface gets `factor` times
    /// as large.  Their places are saved in points, which grow with it.
    pub fn move_windows(&mut self, factor: f32) {
        for pos in self.windows.values_mut().map(|place| &mut place.pos).chain(&mut self.status_pos) {
            *pos = pos.map(|points| (points / factor).round());
        }
    }

    /// The look of every window, for the brand crate.
    pub fn appearance(&self) -> Appearance {
        Appearance { look: self.look.clone(), reduce_motion: self.reduce_motion, text_scale: self.text_scale }
    }
}

/// Bring the settings of earlier versions into today's form.
fn migrate(table: &mut toml::Table) {
    // Notifications used to be on or off.  Off still showed errors.
    if let Some(shown) = table.get("notifications").and_then(toml::Value::as_bool) {
        table.remove("notifications");
        let notices = table.entry("notices").or_insert_with(|| toml::Table::new().into());
        if let (false, Some(notices)) = (shown, notices.as_table_mut()) {
            notices.entry("level").or_insert_with(|| "errors".into());
        }
    }
    // The runtime used to be started with simulated hardware or real hardware
    // only, and the simulation imitated a chosen product.  It always uses
    // what is plugged in now.
    table.remove("hardware");
    table.remove("sim_profile");
    // Files from before the calmer look say how hazy the surroundings are.
    // What still has the defaults of that time gets today's.
    let is_old = table.get("environment").and_then(toml::Value::as_table).is_some_and(|e| e.contains_key("time_of_day"));
    if is_old {
        for name in ["environment", "headset_environment"] {
            let Some(environment) = table.get_mut(name).and_then(toml::Value::as_table_mut) else { continue };
            for (key, old) in [("horizon", "#F5FAFA"), ("ground", "#E8D0A9")] {
                if environment.get(key).and_then(toml::Value::as_str).is_some_and(|value| value.eq_ignore_ascii_case(old)) {
                    environment.remove(key);
                }
            }
        }
        let background = table.get_mut("skin").and_then(|skin| skin.get_mut("background")).and_then(toml::Value::as_table_mut);
        if let Some(background) = background {
            let stops = background.get("gradient").and_then(|g| g.get("stops")).and_then(toml::Value::as_array);
            let is_stock = stops.is_some_and(|stops| {
                let stops: Vec<String> = stops.iter().filter_map(toml::Value::as_str).map(str::to_uppercase).collect();
                stops == ["#F5FAFA", "#C1DAD6"]
            });
            if is_stock && background.get("kind").and_then(toml::Value::as_str) == Some("linear") {
                background.remove("kind");
            }
        }
    }
}

/// The first problems in one line.
pub fn summary(problems: &[String]) -> String {
    let shown = problems.iter().take(2).map(|p| p.trim_end_matches('.')).collect::<Vec<_>>().join("; ");
    match problems.len().saturating_sub(2) {
        0 => format!("{shown}."),
        1 => format!("{shown}; and one more."),
        more => format!("{shown}; and {more} more."),
    }
}

/// Write a file through a temporary one next to it, so a crash or a full disk
/// can't leave half of it.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        // The error is what counts; a leftover file does no harm.
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests;
