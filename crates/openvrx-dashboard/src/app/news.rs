//! What the dashboard hears: from its worker, from the runtime's events, and
//! from files.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use openvrx_assets::tint::IconSkin;
use openvrx_brand::elements::{Element, Style};
use openvrx_brand::icons;
use openvrx_brand::look::Appearance;
use openvrx_brand::theme::Tone;
use openvrx_config::{DashboardColors, DashboardConfig};
use openvrx_core::properties::id as prop;
use openvrx_ipc::events;
use openvrx_ipc::session::{AppKind, AppRequest, AppResponse};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::SessionSummary;
use openvrx_ipc::switching::WaitingStart;
use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};

use super::devices::read_icon_skin;
use super::App;
use crate::state::{Page, Picture};
use crate::worker::News;

/// Refreshes that the page with the timing keeps.
const REFRESHES: usize = 360;
/// An application that hasn't appeared after this time probably won't.
const STARTING: Duration = Duration::from_secs(75);
/// What the user changed counts more than what is read back for this long.
const OWN_CHANGE: Duration = Duration::from_millis(900);
/// Applications that are remembered as started last.
const RECENT: usize = 30;

/// The look: from the app's settings, in the colours the dashboard's
/// settings ask for.
pub(super) struct Look {
    file: Option<PathBuf>,
    appearance: Appearance,
    /// The app shows its advanced settings.
    advanced: bool,
    /// The colors of the device icons.
    icons: IconSkin,
    /// What it was read from.
    stamp: Option<(Option<SystemTime>, DashboardColors)>,
    checked: Option<Instant>,
}

impl Look {
    pub(super) fn new(file: Option<PathBuf>) -> Self {
        Self { file, appearance: Appearance::default(), advanced: false, icons: IconSkin::default(), stamp: None, checked: None }
    }

    pub(super) fn appearance(&self) -> &Appearance {
        &self.appearance
    }

    /// Whether the app shows its advanced settings, so that the dashboard
    /// shows the same.
    pub(super) fn advanced(&self) -> bool {
        self.advanced
    }

    /// How the app shows device icons, so that the dashboard shows the same.
    pub(super) fn icons(&self) -> &IconSkin {
        &self.icons
    }

    /// Read it again if it changed.  Returns whether it did.
    pub(super) fn refresh(&mut self, config: &DashboardConfig) -> bool {
        self.checked = Some(Instant::now());
        let modified = self.file.as_deref().and_then(|file| std::fs::metadata(file).ok()?.modified().ok());
        let stamp = (modified, config.colors);
        if self.stamp == Some(stamp) {
            return false;
        }
        self.stamp = Some(stamp);
        let mut appearance = modified.and(self.file.as_deref()).map(read_look).unwrap_or_default();
        let advanced = modified.and(self.file.as_deref()).is_some_and(read_advanced);
        let advanced_changed = std::mem::replace(&mut self.advanced, advanced) != advanced;
        let icons = modified.and(self.file.as_deref()).map(read_icon_skin).unwrap_or_default();
        let icons_changed = std::mem::replace(&mut self.icons, icons) != self.icons;
        appearance.look = appearance.look.in_headset(config.colors);
        std::mem::replace(&mut self.appearance, appearance) != self.appearance || advanced_changed || icons_changed
    }

    /// Look at the file now and then while the dashboard is open.
    pub(super) fn refresh_sometimes(&mut self, config: &DashboardConfig) -> bool {
        let colors_changed = self.stamp.is_some_and(|(_, colors)| colors != config.colors);
        let due = colors_changed || self.checked.is_none_or(|checked| checked.elapsed() > Duration::from_secs(2));
        due && self.refresh(config)
    }
}

fn read_look(file: &Path) -> Appearance {
    let text = std::fs::read_to_string(file).map_err(|error| error.to_string());
    let look = text.and_then(|text| parse_look(&text));
    look.unwrap_or_else(|error| {
        tracing::warn!(error, file = %file.display(), "the look can't be read; the dashboard takes the usual one");
        Appearance::default()
    })
}

/// Whether the app's settings (`ui.toml`) show the advanced settings.  What
/// can't be read is the default, off; [`read_look`] says why.
fn read_advanced(file: &Path) -> bool {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    toml::from_str::<toml::Table>(&text).ok().and_then(|table| table.get("advanced")?.as_bool()).unwrap_or(false)
}

/// Read a look.  The styles of single elements are read one by one: one
/// that can't be read keeps its stock look, and the rest of the file counts.
fn parse_look(text: &str) -> Result<Appearance, String> {
    let mut table: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    let elements = table.remove("elements");
    let mut appearance: Appearance = table.try_into().map_err(|error| error.to_string())?;
    let Some(elements) = elements else { return Ok(appearance) };
    let toml::Value::Table(elements) = elements else {
        tracing::warn!("the styles of single elements aren't a table; they keep their stock look");
        return Ok(appearance);
    };
    for (key, value) in elements {
        let Some(element) = Element::from_key(&key) else {
            // Written by a newer OpenVRX, perhaps.
            tracing::debug!(key, "an element the dashboard doesn't know");
            continue;
        };
        match value.try_into::<Style>() {
            Ok(style) => appearance.look.elements.set(element, style),
            Err(error) => tracing::warn!(key, %error, "the style of an element can't be read; it keeps its stock look"),
        }
    }
    appearance.look.elements.sanitize();
    Ok(appearance)
}

/// What the dashboard remembers.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    /// Applications, the one started last first.
    recent: Vec<String>,
}

/// The time as the user has it in the taskbar.
fn clock() -> String {
    let mut text = [0_u16; 32];
    // SAFETY: a missing name, time and format mean the user's own; the
    // function knows the size of the buffer.
    let length = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut text)) };
    String::from_utf16_lossy(&text[..(length.max(1) - 1) as usize])
}

impl App {
    /// Take in what the worker found out.
    pub(super) fn hear(&mut self) {
        while let Some(news) = self.worker.next() {
            self.view.dirty = true;
            match news {
                News::Ended => {
                    self.ended = true;
                    return;
                }
                other => self.take_in(other),
            }
        }
        let late = self.state.starting.as_ref().filter(|s| s.since.elapsed() > STARTING).map(|s| s.name.clone());
        if let Some(name) = late {
            self.state.starting = None;
            self.view.dirty = true;
            let text = "It was started, but has shown nothing in VR so far.";
            self.notices.add(icons::WARNING_CIRCLE, Tone::Warn, &name, text);
        }
        if self.view.open && self.clock.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            self.clock = Some(Instant::now());
            let now = clock();
            if now != self.state.clock {
                (self.state.clock, self.view.dirty) = (now, true);
            }
        }
    }

    fn take_in(&mut self, news: News) {
        let is_old = |changed: Option<Instant>| changed.is_none_or(|t| t.elapsed() > OWN_CHANGE);
        match news {
            News::Config(config, number) => {
                self.edits.retain(|(edit, _)| *edit > number);
                let mut config = *config;
                for (_, edit) in &self.edits {
                    edit.apply(&mut config);
                }
                self.change_config(|shown| *shown = config);
            }
            News::Applications(Ok(applications)) => {
                (self.state.applications, self.state.library_problem) = (Some(applications), None);
                // A picture that wasn't there may be there now.
                self.state.pictures.retain(|_, p| !matches!(p, Picture::Missing));
            }
            News::Applications(Err(problem)) => self.state.library_problem = Some(problem),
            News::Sessions(sessions, waiting) => {
                self.waiting_changed(waiting);
                self.sessions_changed(sessions);
            }
            News::Compositor(status) => self.state.compositor = status,
            News::Camera(status) => self.state.camera = Some(status),
            News::Runtime(info) => self.state.runtime = Some(*info),
            News::Refreshes(refreshes) => {
                self.state.refreshes.extend(refreshes);
                let extra = self.state.refreshes.len().saturating_sub(REFRESHES);
                self.state.refreshes.drain(..extra);
            }
            News::Devices(devices) => {
                for (title, text) in self.batteries.check(&devices) {
                    self.notices.add(icons::BATTERY_WARNING, Tone::Warn, &title, &text);
                }
                self.state.devices = devices;
                self.check_turning_off();
            }
            News::Tracking(tracking) => self.state.room.seen.tracking = tracking,
            News::TurningOff(device) => self.state.turning_off.asked(device, Instant::now()),
            News::Room(_, status) if !is_old(self.changed_room) => self.state.room.status = status,
            News::Room(room, status) => {
                self.state.room.status = status;
                // Changed by somebody else, or the room of another tracking
                // space: undoing would bring back the wrong one.
                if self.state.room.setup.as_ref().is_some_and(|old| *old != *room) {
                    self.state.room.undo = None;
                }
                self.state.room.setup = Some(*room);
            }
            News::Sound(sound) if is_old(self.changed_sound) => self.state.sound = sound,
            News::Sound(_) => {}
            News::Launched(key, Ok(())) => self.remember(key),
            News::Launched(key, Err(problem)) => {
                let name = self.name_of(&key);
                self.state.starting = None;
                self.notices.add(icons::WARNING_CIRCLE, Tone::Bad, &name, &problem);
                self.state.problem = Some(problem);
            }
            News::Cancelled(key, result) => {
                if self.state.is_busy(&key) {
                    self.state.starting = None;
                }
                if let Err(problem) = result {
                    self.state.problem = Some(problem);
                }
            }
            News::Problem(problem) => self.state.problem = Some(problem),
            News::Ended => self.ended = true,
        }
    }

    pub(super) fn name_of(&self, key: &str) -> String {
        let entry = self.state.applications.iter().flatten().find(|e| e.key == key);
        entry.map_or_else(|| key.to_owned(), |e| e.name.clone())
    }

    /// Something waits until the game before it is gone, or doesn't any more.
    fn waiting_changed(&mut self, waiting: Option<WaitingStart>) {
        if let Some(waiting) = &waiting {
            match &mut self.state.starting {
                // It starts only once the way is free, so its time does too.
                Some(starting) if starting.key == waiting.key => starting.since = Instant::now(),
                // Started on the PC.
                _ if self.state.waiting.as_ref().is_none_or(|known| known.key != waiting.key) => {
                    self.notices.add(icons::ROCKET_LAUNCH, Tone::Info, &waiting.name, &waiting.words());
                }
                _ => {}
            }
        }
        self.state.waiting = waiting;
    }

    fn sessions_changed(&mut self, sessions: Vec<SessionSummary>) {
        let scene = |s: &&SessionSummary| s.kind == AppKind::Scene && s.state != SessionState::Stopping;
        let known = |session: u32| self.state.sessions.iter().any(|s| s.session == session);
        let fresh = sessions.iter().filter(scene).any(|s| !known(s.session));
        // Launchers start the game under another key, so any will do.
        if fresh && self.state.starting.take().is_some() && self.view.open {
            // The way is free for what the user wanted to see.
            self.close();
        }
        self.state.sessions = sessions;
        if self.state.page == Page::Playing && self.state.running().is_none() && self.state.starting.is_none() {
            self.state.page = Page::Library;
        }
    }

    /// Ask for everything other programs have for the dashboard.
    pub(super) fn read_programs(&mut self) {
        self.read_pages();
        self.read_targets();
        self.read_notices();
        self.read_keyboard();
    }

    /// React to the runtime's events.
    pub(super) fn hear_events(&mut self, session: u32) {
        let (mut pages, mut targets, mut notices, mut keyboard) = (false, false, false, false);
        let mut wanted = None;
        while let Some(event) = self.link.next_event(&mut self.events, session) {
            match event.kind {
                events::DASHBOARD_PAGES_CHANGED => pages = true,
                events::POINTER_TARGETS_CHANGED | events::DASHBOARD_OPENED | events::DASHBOARD_CLOSED => targets = true,
                events::NOTICES_CHANGED => notices = true,
                events::KEYBOARD_REQUESTED | events::KEYBOARD_WITHDRAWN => keyboard = true,
                events::DASHBOARD_REQUESTED if event.overlay != 0 => wanted = Some(event.overlay),
                events::DEVICE_ACTIVATED | events::DEVICE_UPDATED if event.device == 0 => self.read_headset(),
                events::HEADSET_IPD_CHANGED => self.headset_ipd_moved(f32::from_bits(event.data[0])),
                _ => {}
            }
        }
        if pages || wanted.is_some() {
            self.read_pages();
        }
        if targets {
            self.read_targets();
        }
        if notices {
            self.read_notices();
        }
        if keyboard {
            self.read_keyboard();
        }
        if let Some(overlay) = wanted.filter(|o| self.state.others.iter().any(|p| p.overlay == *o)) {
            self.show_page(Page::Other(overlay));
        }
    }

    fn read_notices(&mut self) {
        if let Some(AppResponse::Notices { notices }) = self.ask(AppRequest::GetNotices) {
            self.notices.sync(&notices);
        }
    }

    /// What the headset can do.
    pub(super) fn read_headset(&mut self) {
        let Some(headset) = self.link.device(0) else { return };
        let rates = headset.properties.get(prop::DISPLAY_AVAILABLE_FRAME_RATES).and_then(|v| v.as_floats()).unwrap_or_default();
        self.state.refresh_rates = whole_rates(&rates);
        self.view.dirty = true;
    }

    fn memory_file(&self) -> PathBuf {
        self.folder.join("dashboard.toml")
    }

    pub(super) fn read_recent(&mut self) {
        // There is none before the first application was started.
        let Ok(text) = std::fs::read_to_string(self.memory_file()) else { return };
        match toml::from_str::<Memory>(&text) {
            Ok(memory) => self.state.recent = memory.recent,
            Err(error) => tracing::warn!(%error, "what was started last is forgotten"),
        }
    }

    fn remember(&mut self, key: String) {
        self.state.recent.retain(|k| *k != key);
        self.state.recent.insert(0, key);
        self.state.recent.truncate(RECENT);
        let memory = Memory { recent: self.state.recent.clone() };
        let text = toml::to_string(&memory).map_err(|error| error.to_string());
        let written = text.and_then(|text| std::fs::write(self.memory_file(), text).map_err(|error| error.to_string()));
        if let Err(error) = written {
            tracing::warn!(error, "what was started last can't be saved");
        }
    }
}

/// The refresh rates to choose from, in order.  The setting keeps whole
/// hertz, so 119.88 and 120 Hz are one choice.
fn whole_rates(rates: &[f32]) -> Vec<u32> {
    let mut rates: Vec<u32> = rates.iter().filter(|r| r.is_finite() && **r > 1.0).map(|r| r.round() as u32).collect();
    rates.sort_unstable();
    rates.dedup();
    rates
}

#[cfg(test)]
mod tests {
    use openvrx_assets::tint::IconTint;
    use openvrx_brand::color::Mode;

    use super::*;

    #[test]
    fn every_refresh_rate_is_offered_once() {
        assert_eq!(whole_rates(&[143.86, 120.0, 119.88, 144.0, 89.53, f32::NAN, 0.0]), [90, 120, 144]);
        assert!(whole_rates(&[]).is_empty());
    }

    #[test]
    fn windows_tells_the_time() {
        let now = clock();
        assert!(now.len() >= 4 && now.chars().any(|c| c.is_ascii_digit()), "{now:?}");
    }

    #[test]
    fn the_look_follows_the_app_and_the_settings() {
        let file = std::env::temp_dir().join(format!("openvrx-look-{}.toml", std::process::id()));
        std::fs::write(&file, "mode = \"light\"\nreduce_motion = true\nsome_page = 3\n").unwrap();
        let mut config = DashboardConfig::default();
        let mut look = Look::new(Some(file.clone()));
        assert!(look.refresh(&config));
        let of = |look: &Look| (look.appearance().look.mode, look.appearance().look.night);
        assert!(look.appearance().reduce_motion);
        assert_eq!(of(&look), (Mode::Dark, true), "the stock colors are nearly black, also of the light look");
        assert!(!look.refresh(&config), "nothing changed");
        config.colors = DashboardColors::Light;
        assert!(look.refresh_sometimes(&config));
        assert_eq!(of(&look), (Mode::Light, false));
        // Another theme, whose colors are its own.
        config.colors = DashboardColors::Theme;
        std::fs::write(&file, "mode = \"light\"\n[swatches]\nslate = \"#426A9E\"\n").unwrap();
        look.stamp = None;
        assert!(look.refresh(&config));
        assert_eq!((of(&look), look.appearance().look.swatches.slate), ((Mode::Light, false), openvrx_brand::color::Rgb(0x42, 0x6A, 0x9E)));
        std::fs::write(&file, "mode = \"dark\"\nreduce_motion = true\n[swatches]\nslate = \"#426A9E\"\n").unwrap();
        look.stamp = None;
        assert!(look.refresh(&config));
        assert_eq!(of(&look), (Mode::Dark, false));
        std::fs::remove_file(&file).unwrap();
        assert!(look.refresh(&config) && !look.appearance().reduce_motion);
    }

    #[test]
    fn the_advanced_settings_follow_the_app() {
        let file = std::env::temp_dir().join(format!("openvrx-advanced-{}.toml", std::process::id()));
        let config = DashboardConfig::default();
        let mut look = Look::new(Some(file.clone()));
        std::fs::write(&file, "advanced = true\n").unwrap();
        assert!(look.refresh(&config) && look.advanced());
        std::fs::write(&file, "advanced = false\n").unwrap();
        // The time of the change may look the same on a coarse clock.
        look.stamp = None;
        assert!(look.refresh(&config) && !look.advanced(), "turned off, the only change");
        std::fs::remove_file(&file).unwrap();
        look.stamp = None;
        look.refresh(&config);
        assert!(!look.advanced());
    }

    #[test]
    fn the_device_icons_follow_the_app() {
        let file = std::env::temp_dir().join(format!("openvrx-icons-{}.toml", std::process::id()));
        let config = DashboardConfig::default();
        let mut look = Look::new(Some(file.clone()));
        std::fs::write(&file, "[skin.icons]\ntint = \"original\"\n").unwrap();
        assert!(look.refresh(&config) && look.icons().tint == IconTint::Original);
        std::fs::write(&file, "[skin.icons]\ntint = \"custom\"\ncolor = \"#FF0080\"\n").unwrap();
        // The time of the change may look the same on a coarse clock.
        look.stamp = None;
        assert!(look.refresh(&config) && look.icons().tint == IconTint::Custom, "the only change");
        std::fs::remove_file(&file).unwrap();
        look.stamp = None;
        look.refresh(&config);
        assert_eq!(*look.icons(), IconSkin::default());
    }

    #[test]
    fn an_element_that_cannot_be_read_keeps_its_stock_look_and_the_rest_counts() {
        let text = "reduce_motion = true\n\
            [elements.dash_panel]\ncorner = 4.0\n\
            [elements.dash_beam]\nsize = \"wide\"\n\
            [elements.dash_bar]\nwhat = 1\n\
            [elements.from_the_future]\nfill = \"accent\"\n";
        let appearance = parse_look(text).unwrap();
        assert!(appearance.reduce_motion);
        let elements = &appearance.look.elements;
        assert_eq!(elements.get(Element::DashPanel).corner, Some(4.0));
        assert!(elements.get(Element::DashBeam).is_stock());
        assert!(elements.get(Element::DashBar).is_stock());
        assert_eq!(elements.changed().count(), 1);
    }
}
