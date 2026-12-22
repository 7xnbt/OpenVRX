//! `--tour <dir>`: open every window, menu and settings category in turn,
//! save a screenshot of each, then exit.  `--shots 18,50` takes only the ones
//! whose names start like that.
//!
//! Used to check the interface end to end against a running runtime.
//! Screenshots are read back from each window's own framebuffer by a paint
//! callback drawn last, which works for every window (egui's screenshot
//! command only covers the main one here).
//!
//! Two things to know about the shots: they are taken before the desktop
//! blends the windows, so whether transparency works has to be checked on
//! screen; and they show SteamVR's own device art where it is installed, so
//! they don't belong in the repository.

use std::path::PathBuf;
use std::sync::Mutex;

use egui::{Context, ViewportCommand, ViewportId};
use openvrx_brand::color::Mode;
use openvrx_brand::look::Look;
use openvrx_brand::theme::Tone;
use openvrx_core::device::DeviceClass;

use crate::app::{Page, WindowKind};
use crate::menu::MenuKind;
use crate::model::{Model, Notice};
use crate::pages::diagnostics::Tab;
use crate::pages::personalize::Section;
use crate::skin::{Basis, Skin};
use crate::themes::built_in;
use crate::windows::perf::View;
use crate::windows::vrview::{EyeMode, Source};

/// What the tour asks the app to do.
#[derive(Debug, Clone)]
pub enum TourRequest {
    CloseAll,
    Open(WindowKind),
    Settings(Page),
    Menu(MenuKind, Option<&'static str>),
    CloseMenu,
    Skin(Box<Skin>),
    Mode(Mode),
    StatusGraph(bool),
    SelectDevice(Option<u32>),
    Console(String),
    VrMode(EyeMode),
    Notify(Notice),
    TrackingAdvanced(bool),
    DeveloperTab(Tab),
    /// A section of Personalize, or what is found there.
    Personalize(Section, &'static str),
    /// The page of the first application of the library.
    FirstApplication,
    /// Scroll the settings page this far down.
    Scroll(f32),
    VrSource(Source),
    /// A view of the frame timing window, with or without its details.
    Timing(View, bool),
    /// One of the built-in themes, by name.
    Theme(String),
}

/// Which window a screenshot is taken of.
#[derive(Debug, Clone, Copy)]
enum Target {
    Status,
    Menu,
    Window(WindowKind),
    Toasts,
}

impl Target {
    fn viewport(self) -> ViewportId {
        match self {
            Target::Status => ViewportId::ROOT,
            Target::Menu => ViewportId::from_hash_of("openvrx-menu"),
            Target::Window(kind) => ViewportId::from_hash_of(("openvrx-window", kind.key())),
            Target::Toasts => ViewportId::from_hash_of("openvrx-toasts"),
        }
    }
}

enum Step {
    Do(TourRequest),
    /// Open the menu of the first device of a class.
    DeviceMenu(DeviceClass),
    /// Select the first device of a class (Settings → Devices).
    Select(DeviceClass),
    Settle(f64),
    Shot(String, Target),
}

/// A captured window image.
struct Capture {
    name: String,
    width: usize,
    height: usize,
    /// Straight (not premultiplied) RGBA, top row first.
    rgba: Vec<u8>,
}

/// Pending capture request and finished captures, shared with the paint
/// callbacks.
static TARGET: Mutex<Option<(ViewportId, String)>> = Mutex::new(None);
static DONE: Mutex<Vec<Capture>> = Mutex::new(Vec::new());

/// Called at the start of every window's frame: when the tour wants this
/// window, read its frame back once it has been drawn.
pub fn collect(ctx: &Context) {
    // Peek, don't take: a pass can be discarded (egui re-runs it for a
    // stable layout) and its shapes, this callback included, are dropped.
    // The target is cleared by the callback that actually gets painted.
    let Some((viewport, name)) = TARGET.lock().ok().and_then(|t| t.clone()) else { return };
    if viewport != ctx.viewport_id() {
        return;
    }
    let rect = ctx.screen_rect();
    let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
        use eframe::glow::HasContext as _;
        match TARGET.lock() {
            Ok(mut t) if t.as_ref().is_some_and(|(_, n)| *n == name) => *t = None,
            _ => return,
        }
        let [w, h] = info.screen_size_px;
        let (w, h) = (w as usize, h as usize);
        let mut buf = vec![0u8; w * h * 4];
        // SAFETY: reads the window's own back buffer into a buffer of the
        // exact size; the context is current while egui paints.
        unsafe {
            let gl = painter.gl();
            gl.pixel_store_i32(eframe::glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                eframe::glow::RGBA,
                eframe::glow::UNSIGNED_BYTE,
                eframe::glow::PixelPackData::Slice(Some(&mut buf)),
            );
        }
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            let src = &buf[(h - 1 - y) * w * 4..(h - y) * w * 4];
            let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                let a = s[3];
                if a == 0 {
                    d.copy_from_slice(&[0, 0, 0, 0]);
                } else if a == 255 {
                    d.copy_from_slice(s);
                } else {
                    // egui blends with premultiplied alpha.
                    let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                    d.copy_from_slice(&[un(s[0]), un(s[1]), un(s[2]), a]);
                }
            }
        }
        if let Ok(mut done) = DONE.lock() {
            done.push(Capture { name: name.clone(), width: w, height: h, rgba });
        }
    });
    let layer = egui::LayerId::new(egui::Order::Debug, egui::Id::new("openvrx-tour-capture"));
    ctx.layer_painter(layer).add(egui::PaintCallback { rect, callback: std::sync::Arc::new(callback) });
    ctx.request_repaint();
}

enum Phase {
    /// Wait for the runtime and some motion history.
    Waiting {
        since: Option<f64>,
    },
    Running {
        index: usize,
        until: f64,
        asked: Option<f64>,
    },
    Done,
}

/// Screenshot tour driver.
pub struct Tour {
    dir: PathBuf,
    steps: Vec<Step>,
    phase: Phase,
    started: Option<f64>,
    saved: usize,
}

fn script(look: &Look) -> Vec<Step> {
    use Step::*;
    use TourRequest as R;
    let mut s = vec![
        Settle(1.0),
        Shot("01-status".into(), Target::Status),
        Do(R::Menu(MenuKind::Main, None)),
        Settle(0.8),
        Shot("02-menu".into(), Target::Menu),
        Do(R::Menu(MenuKind::Main, Some("Developer"))),
        Settle(0.6),
        Shot("03-menu-developer".into(), Target::Menu),
        Do(R::Menu(MenuKind::Main, Some("Devices"))),
        Settle(0.6),
        Shot("03b-menu-devices".into(), Target::Menu),
        Do(R::CloseMenu),
        Settle(0.4),
        DeviceMenu(DeviceClass::HeadMountedDisplay),
        Settle(0.6),
        Shot("04-device-menu-headset".into(), Target::Menu),
        Do(R::CloseMenu),
        Settle(0.4),
        DeviceMenu(DeviceClass::Controller),
        Settle(0.6),
        Shot("05-device-menu-controller".into(), Target::Menu),
        Do(R::CloseMenu),
        Do(R::StatusGraph(true)),
        Settle(1.5),
        Shot("06-status-graph".into(), Target::Status),
        Do(R::StatusGraph(false)),
    ];
    let pages = [
        (Page::General, "10-settings-general"),
        (Page::Video, "11-settings-video"),
        (Page::Audio, "12-settings-audio"),
        (Page::Camera, "12a-settings-camera"),
        (Page::Dashboard, "12b-settings-dashboard"),
        (Page::Devices, "13-settings-devices"),
        (Page::Tracking, "14-settings-tracking"),
        (Page::Room, "15-settings-room"),
        (Page::Drivers, "16-settings-drivers"),
        (Page::Apps, "17-settings-apps"),
        (Page::Personalize, "18-settings-personalize"),
        (Page::Developer, "19-settings-developer"),
        (Page::Startup, "20-settings-startup"),
        (Page::About, "21-settings-about"),
    ];
    for (i, (page, name)) in pages.into_iter().enumerate() {
        if page == Page::Devices {
            s.push(Select(DeviceClass::HeadMountedDisplay));
        }
        s.push(Do(R::Settings(page)));
        s.push(Settle(if i == 0 { 2.0 } else { 1.4 }));
        s.push(Shot(name.into(), Target::Window(WindowKind::Settings)));
        // What a page can show besides what it opens with.
        let more = match page {
            Page::Video => vec![(Do(R::Scroll(600.0)), "11b-settings-video-below")],
            Page::Devices => {
                vec![
                    (Select(DeviceClass::Controller), "13b-settings-devices-controller"),
                    (Do(R::Scroll(600.0)), "13c-settings-devices-below"),
                    (Do(R::Scroll(1600.0)), "13d-settings-devices-power"),
                ]
            }
            Page::Room => vec![
                (Do(R::Scroll(700.0)), "15b-settings-room-below"),
                (Do(R::Scroll(1400.0)), "15c-settings-room-boundary"),
                (Do(R::Scroll(2100.0)), "15d-settings-room-boundary-below"),
                (Do(R::Scroll(2800.0)), "15e-settings-room-boundary-end"),
            ],
            Page::Drivers => vec![(Do(R::Scroll(600.0)), "16b-settings-drivers-below")],
            Page::Apps => vec![(Do(R::Scroll(700.0)), "17b-settings-apps-below"), (Do(R::FirstApplication), "17c-settings-apps-one")],
            Page::Tracking => vec![(Do(R::TrackingAdvanced(true)), "14b-settings-tracking-advanced")],
            Page::Personalize => vec![
                (Do(R::Personalize(Section::Colors, "")), "18b-personalize-colors"),
                (Do(R::Personalize(Section::Text, "")), "18c-personalize-text"),
                (Do(R::Personalize(Section::StatusWindow, "")), "18d-personalize-status-window"),
                (Do(R::Personalize(Section::Notifications, "")), "18e-personalize-notifications"),
                (Do(R::Personalize(Section::Surroundings, "")), "18f-personalize-surroundings"),
                (Do(R::Scroll(500.0)), "18h-personalize-surroundings-below"),
                (Do(R::Personalize(Section::Themes, "blind")), "18g-personalize-search"),
                (Do(R::Personalize(Section::Elements, "")), "18i-personalize-elements"),
                (Do(R::Scroll(900.0)), "18j-personalize-elements-below"),
                (Do(R::Personalize(Section::Elements, "main button")), "18k-personalize-element-button"),
                (Do(R::Personalize(Section::Elements, "laser ray")), "18l-personalize-element-beam"),
                (Do(R::Personalize(Section::Elements, "toast popup")), "18m-personalize-element-toast"),
            ],
            Page::Developer => vec![
                (Do(R::DeveloperTab(Tab::Events)), "19b-settings-developer-events"),
                (Do(R::DeveloperTab(Tab::Connection)), "19c-settings-developer-connection"),
            ],
            _ => vec![],
        };
        for (step, name) in more {
            s.extend([step, Settle(0.8), Shot(name.into(), Target::Window(WindowKind::Settings))]);
        }
    }
    s.extend([
        Do(R::CloseAll),
        Do(R::Open(WindowKind::VrView)),
        Settle(5.0),
        Shot("30-vr-view".into(), Target::Window(WindowKind::VrView)),
        Do(R::VrSource(Source::Drawn)),
        Settle(2.0),
        Shot("30b-vr-view-drawn".into(), Target::Window(WindowKind::VrView)),
        Do(R::VrMode(EyeMode::Spectator)),
        Settle(2.0),
        Shot("31-vr-view-spectator".into(), Target::Window(WindowKind::VrView)),
        Do(R::Open(WindowKind::Performance)),
        Settle(4.0),
        Shot("32-performance".into(), Target::Window(WindowKind::Performance)),
        Do(R::Timing(View::Frames, true)),
        Settle(0.8),
        Shot("32b-performance-details".into(), Target::Window(WindowKind::Performance)),
        Do(R::Timing(View::Runtime, false)),
        Settle(0.8),
        Shot("32c-performance-runtime".into(), Target::Window(WindowKind::Performance)),
        Do(R::Open(WindowKind::Console)),
        Do(R::Console("status".into())),
        Do(R::Console("devices".into())),
        Settle(1.5),
        Shot("33-debug-commands".into(), Target::Window(WindowKind::Console)),
        Do(R::Open(WindowKind::RoomSetup)),
        Settle(2.0),
        Shot("34-room-setup".into(), Target::Window(WindowKind::RoomSetup)),
        Do(R::Open(WindowKind::Guide)),
        Settle(1.5),
        Shot("35-getting-started".into(), Target::Window(WindowKind::Guide)),
        Do(R::CloseAll),
        Settle(0.5),
    ]);
    for (i, (name, skin)) in Skin::presets(&Basis::of(look)).into_iter().enumerate() {
        let slug: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        s.push(Do(R::Skin(Box::new(skin))));
        s.push(Settle(1.2));
        s.push(Shot(format!("4{i}-style-{slug}"), Target::Status));
    }
    s.extend([
        // Back to the stock skin first: switching to dark then swaps it for
        // the dark stock skin, as it does for a user who hasn't customized it.
        Do(R::Skin(Box::default())),
        Do(R::Mode(Mode::Dark)),
        Settle(1.5),
        Shot("50-status-dark".into(), Target::Status),
        Do(R::Settings(Page::Personalize)),
        Settle(1.5),
        Shot("51-settings-dark".into(), Target::Window(WindowKind::Settings)),
        Do(R::CloseAll),
        Do(R::Mode(Mode::Light)),
        Do(R::Notify(Notice::new(Tone::Ok, "Right controller connected", "Valve Index controller · 81% battery"))),
        Settle(0.7),
        Shot("60-notification".into(), Target::Toasts),
        Do(R::Notify(Notice::new(
            Tone::Bad,
            "The runtime didn't respond",
            "It was started but never accepted connections. See Settings → Developer for its log.",
        ))),
        Settle(0.7),
        Shot("61-notification-long".into(), Target::Toasts),
    ]);
    for (i, theme) in built_in(&Skin::default()).into_iter().enumerate() {
        let slug = theme.name.to_lowercase().replace(' ', "-");
        s.extend([
            Do(R::Theme(theme.name)),
            Do(R::Settings(Page::Personalize)),
            Do(R::Personalize(Section::Colors, "")),
            Settle(1.2),
            Shot(format!("7{i}-theme-{slug}-settings"), Target::Window(WindowKind::Settings)),
            Shot(format!("7{i}-theme-{slug}-status"), Target::Status),
            Do(R::Menu(MenuKind::Main, Some("Devices"))),
            Settle(0.6),
            Shot(format!("7{i}-theme-{slug}-menu"), Target::Menu),
            Do(R::CloseMenu),
            Do(R::Notify(Notice::new(Tone::Warn, "Left controller battery is low", "12% left"))),
            Settle(0.6),
            Shot(format!("7{i}-theme-{slug}-notification"), Target::Toasts),
        ]);
    }
    s
}

/// The steps for the shots whose names start with one of `wanted`, or for
/// all of them when that is empty.
fn only(steps: Vec<Step>, wanted: &[String]) -> Vec<Step> {
    if wanted.is_empty() {
        return steps;
    }
    let mut kept = Vec::new();
    let mut waits = Vec::new();
    for step in steps {
        match step {
            Step::Shot(name, target) => {
                if wanted.iter().any(|start| name.starts_with(start.as_str())) {
                    kept.append(&mut waits);
                    kept.push(Step::Shot(name, target));
                }
                // What leads to other shots stays, the waiting doesn't.
                waits.retain(|step| !matches!(step, Step::Settle(_)));
                kept.append(&mut waits);
            }
            step => waits.push(step),
        }
    }
    kept
}

impl Tour {
    pub fn new(dir: PathBuf, shots: &[String], look: &Look) -> Self {
        Tour { dir, steps: only(script(look), shots), phase: Phase::Waiting { since: None }, started: None, saved: 0 }
    }

    /// Advance the tour; returns what the app should do this frame.
    pub fn step(&mut self, ctx: &Context, model: &Model, now: f64) -> Vec<TourRequest> {
        let started = *self.started.get_or_insert(now);
        ctx.request_repaint();
        let mut out = Vec::new();
        if now - started > 900.0 && !matches!(self.phase, Phase::Done) {
            tracing::error!("screenshot tour timed out");
            self.phase = Phase::Done;
        }
        let captures: Vec<Capture> = DONE.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
        for c in &captures {
            self.save(c);
        }
        loop {
            match &mut self.phase {
                Phase::Waiting { since } => {
                    let ready = model.connected() && !model.devices.is_empty() && model.info.is_some() && model.config.is_some();
                    if ready {
                        let t = *since.get_or_insert(now);
                        if now - t > 3.0 {
                            self.phase = Phase::Running { index: 0, until: now, asked: None };
                            continue;
                        }
                    } else if now - started > 40.0 {
                        tracing::warn!("runtime not ready; capturing anyway");
                        self.phase = Phase::Running { index: 0, until: now, asked: None };
                        continue;
                    }
                    return out;
                }
                Phase::Running { index, until, asked } => {
                    if now < *until {
                        return out;
                    }
                    let Some(step) = self.steps.get(*index) else {
                        self.phase = Phase::Done;
                        continue;
                    };
                    match step {
                        Step::Do(r) => out.push(r.clone()),
                        Step::DeviceMenu(class) => {
                            if let Some(id) = first_of(model, *class) {
                                out.push(TourRequest::Menu(MenuKind::Device(id), None));
                            }
                        }
                        Step::Select(class) => out.push(TourRequest::SelectDevice(first_of(model, *class))),
                        Step::Settle(secs) => {
                            *until = now + secs;
                            *index += 1;
                            return out;
                        }
                        Step::Shot(name, target) => match asked {
                            None => {
                                if let Ok(mut t) = TARGET.lock() {
                                    *t = Some((target.viewport(), name.clone()));
                                }
                                *asked = Some(now);
                                return out;
                            }
                            Some(at) => {
                                let got = captures.iter().any(|c| &c.name == name);
                                if !got && now - *at < 5.0 {
                                    return out;
                                }
                                if !got {
                                    tracing::warn!(shot = %name, "no capture arrived; skipping");
                                    if let Ok(mut t) = TARGET.lock() {
                                        *t = None;
                                    }
                                }
                                *asked = None;
                            }
                        },
                    }
                    *index += 1;
                }
                Phase::Done => {
                    tracing::info!(dir = %self.dir.display(), saved = self.saved, "screenshot tour finished");
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return out;
                }
            }
        }
    }

    fn save(&mut self, c: &Capture) {
        let img = openvrx_brand::raster::Image { width: c.width as u32, height: c.height as u32, rgba: c.rgba.clone() };
        let path = self.dir.join(format!("{}.png", c.name));
        let result =
            std::fs::create_dir_all(&self.dir).and_then(|_| openvrx_brand::ico::encode_png(&img)).and_then(|bytes| std::fs::write(&path, bytes));
        match result {
            Ok(()) => {
                self.saved += 1;
                tracing::info!(path = %path.display(), "screenshot saved");
            }
            Err(e) => tracing::error!(path = %path.display(), error = %e, "could not save screenshot"),
        }
    }
}

fn first_of(model: &Model, class: DeviceClass) -> Option<u32> {
    let mut devices: Vec<_> = model.devices.iter().filter(|d| d.descriptor.class == class).collect();
    devices.sort_by_key(|d| crate::model::device_order(d));
    devices.first().map(|d| d.descriptor.id.0)
}
