//! The status window: OpenVRX's main window.
//!
//! It has the size and the layout of SteamVR's: a title row with the ≡ menu
//! and the window buttons, room for a message, one icon per device and, on
//! request, a performance graph docked below them.  The message area stays
//! empty while all is well.  Unlike SteamVR's, every part of its look is
//! customizable: background, roundness, border, logo and icon colors (see
//! [`crate::skin`]), the title and which devices have an icon (see
//! [`crate::prefs::StatusLayout`]).

use std::sync::Arc;
use std::time::Duration;

use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, Color32, Galley, Id, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2, ViewportCommand, WidgetInfo, WidgetType};
use openvrx_brand::logo::sequence;
use openvrx_brand::theme::{font, palette, with_alpha, Palette, Tone};
use openvrx_brand::elements::{Element, Weight};
use openvrx_brand::{icons, metrics, motion, styled, widgets};
use openvrx_config::RuntimeConfig;
use openvrx_core::device::DeviceClass;
use openvrx_core::DeviceSnapshot;
use openvrx_update::Version;

use self::paint::{logo_pose, paint_device, paint_title, title_ends, title_right, Arranged, BUTTON_STEP, MIN_W};
use crate::app::{AppAction, Page, RuntimeView};
use crate::devicon::{Clock, DeviceIcons, IconTexture};
use crate::backend::Command;
use crate::live::{headset_troubles, Fix, Trouble};
use crate::menu::{self, MenuKind, Menus};
use crate::model::{display_name, tracking_status, Model};
use crate::prefs::Prefs;
use crate::skin::{BackgroundCache, GearSpin, Ink};
use crate::windows::herald::{Cover, WAITING_S};
use crate::windows::WindowKind;

mod graph;
mod paint;
#[cfg(test)]
mod title_tests;

pub use self::paint::{margin, Preview};

/// What the window is called on the desktop.
pub const TITLE: &str = "OpenVRX";

/// Where the main menu opens, below the top of the window.
const MENU_TOP: f32 = 33.0;
/// Distance between an icon and its menu.
const MENU_GAP: f32 = 8.0;
/// How often it is looked beside a game whether another window covers this
/// one, in seconds.  One that is seen again moves again that much later.
const LOOK_S: f64 = 1.0;
/// Where frames come this soon after another on average, in seconds, something
/// else has the windows drawn, such as the pictures of the VR View.  The icons
/// move with those: a frame more for them would draw all windows once more.
/// They ask for one only in case no other comes ([`WAITING_S`]).
const OFTEN_S: f64 = 0.025;

/// Per-window state of the status window.
pub struct StatusWindow {
    background: BackgroundCache,
    /// Behind the hints, which look like the window.
    hints: BackgroundCache,
    boot_at: Option<f64>,
    requested_size: Option<Vec2>,
    /// A version of OpenVRX that is newer than this one.
    newer: Option<Version>,
    /// The panel and the icon of each device in the last frame, inside the
    /// window.
    panel: Rect,
    icons: Vec<(u32, Rect)>,
    cover: Cover,
    /// The time of the last frame, and from one to the next on average.
    drawn: (f64, f64),
}

/// What the status window needs each frame.
pub struct StatusCtx<'a> {
    pub model: &'a Model,
    /// The runtime's settings, as far as known.
    pub config: Option<&'a RuntimeConfig>,
    pub prefs: &'a Prefs,
    pub view: RuntimeView,
    pub icons: &'a mut DeviceIcons,
    pub menus: &'a mut Menus,
    pub now: f64,
    pub actions: &'a mut Vec<AppAction>,
    /// Why the runtime is not running, if it failed.
    pub detail: Option<&'a str>,
}

impl StatusCtx<'_> {
    /// Whether a game runs, which needs what drawing here would take.
    fn playing(&self) -> bool {
        self.view == RuntimeView::Running && self.model.live.scene().is_some()
    }

    /// Where icons that move are.  Beside a game they go on, in fewer steps.
    fn clock(&self, ctx: &egui::Context, cover: &mut Cover, often: bool) -> Clock {
        if !self.playing() {
            return Clock::new(self.now);
        }
        // Nothing but other windows that stay on top is above one that does,
        // and those may let it through.
        let covered = !self.prefs.skin.always_on_top && cover.hides_titled(TITLE, self.now, LOOK_S);
        Clock::beside_a_game(ctx, self.now, &self.prefs.skin.icons, (!covered).then_some(if often { WAITING_S } else { 0.0 }))
    }
}

impl Default for StatusWindow {
    fn default() -> Self {
        StatusWindow {
            background: BackgroundCache::default(),
            hints: BackgroundCache::default(),
            boot_at: None,
            requested_size: None,
            newer: None,
            panel: Rect::from_min_size(Pos2::ZERO, vec2(MIN_W, 150.0)),
            icons: Vec::new(),
            cover: Cover::default(),
            drawn: (0.0, 1.0),
        }
    }
}

impl StatusWindow {
    /// Skip the start-up animation.
    pub fn skip_boot(&mut self) {
        self.boot_at = Some(f64::NEG_INFINITY);
    }

    /// Say that there is a newer version, or that there is none.
    pub fn set_newer(&mut self, version: Option<Version>) {
        self.newer = version;
    }

    #[cfg(test)]
    pub fn newer(&self) -> Option<Version> {
        self.newer
    }

    /// Why the background picture isn't shown, if it can't be.
    pub fn picture_error(&self) -> Option<&str> {
        self.background.picture_error()
    }

    /// What a menu opens next to, on the desktop: the title row or a device's
    /// icon.
    pub fn menu_anchor(&self, ctx: &egui::Context, kind: MenuKind) -> Rect {
        let title = Rect::from_min_size(self.panel.min, vec2(self.panel.width(), font::grown(MENU_TOP)));
        let local = match kind {
            MenuKind::Main => title,
            MenuKind::Device(id) => {
                let icon = self.icons.iter().find(|(icon, _)| *icon == id).map_or(title, |(_, rect)| *rect);
                icon.expand2(vec2(0.0, MENU_GAP))
            }
        };
        local.translate(window_origin(ctx).to_vec2())
    }

    /// Draw the window, after asking for the size its content needs.
    pub fn show(&mut self, ctx: &egui::Context, sc: &mut StatusCtx<'_>) {
        let (model, prefs) = (sc.model, sc.prefs);
        let skin = &prefs.skin;
        let m = margin(skin);
        let boot_at = *self.boot_at.get_or_insert(sc.now);
        let (last, apart) = self.drawn;
        self.drawn = (sc.now, apart + ((sc.now - last).clamp(0.0, 1.0) - apart) * 0.1);
        let clock = sc.clock(ctx, &mut self.cover, self.drawn.1 < OFTEN_S);
        let arranged = Arranged::new(ctx, &model.devices, prefs, sc.icons, &self.background, &clock);
        let (layout, ink) = (&arranged.layout, arranged.ink);
        let window_size = layout.size + Vec2::splat(m * 2.0);
        if self.requested_size.is_none_or(|s| (s - window_size).length() > 0.5) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(window_size));
            self.requested_size = Some(window_size);
        }

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            ui.multiply_opacity(skin.opacity);
            let panel = Rect::from_min_size(pos2(m, m), layout.size);
            let at = |rect: Rect| rect.translate(panel.min.to_vec2());
            self.panel = panel;
            self.icons = arranged.devices.iter().zip(&layout.icons).map(|(d, rect)| (d.descriptor.id.0, at(*rect))).collect();
            arranged.paint_panel(ui.painter(), panel, skin, &mut self.background, sc.now);

            // The whole panel drags the window; widgets on top take
            // precedence.
            let drag = ui.interact(panel, Id::new("status-drag"), Sense::click_and_drag());
            if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.clicked() && sc.menus.any_open() {
                sc.menus.close(sc.now);
            }
            if let Some(pos) = drag.interact_pointer_pos().filter(|_| drag.secondary_clicked()) {
                sc.menus.toggle(MenuKind::Main, Rect::from_pos(window_origin(ctx) + pos.to_vec2()), sc.now);
            }

            self.title_bar(ui, sc, at(layout.title), ink, boot_at);
            message_area(ui, sc, at(layout.message), ink, &palette(), &mut self.hints);
            for ((dev, icon), (_, rect)) in arranged.devices.iter().zip(&arranged.icons).zip(&self.icons) {
                self.device(ui, sc, dev, icon.as_ref(), *rect, ink, &clock);
            }
            if let Some(place) = &layout.graph {
                graph::show(ui, sc, at(place.plot), at(place.text), ink);
            }
        });
    }

    /// The ≡ menu, the logo and the title on the left, the window buttons on
    /// the right, all on the row's center line.
    fn title_bar(&mut self, ui: &mut Ui, sc: &mut StatusCtx<'_>, row: Rect, ink: Ink, boot_at: f64) {
        let ctx = ui.ctx().clone();
        let (first, last) = title_ends(row);
        let (anchor, prefs, now, hints) = (self.menu_anchor(&ctx, MenuKind::Main), sc.prefs, sc.now, &mut self.hints);
        let mut button = |ui: &mut Ui, center, name, glyph, size, color, pressed, hover_fill| {
            menu::hint(title_button(ui, center, name, glyph, size, color, pressed, hover_fill), prefs, hints, now, name)
        };
        let menu = button(ui, first, "Menu", icons::LIST, 16.0, ink.text, sc.menus.is_open(MenuKind::Main), with_alpha(ink.text, 0.12));
        if menu.clicked() {
            sc.menus.toggle(MenuKind::Main, anchor, sc.now);
        }

        let spin = sc.prefs.skin.logo.spin;
        let t = boot_clock((sc.now - boot_at) as f32, &styled::of(Element::Splash));
        // A game needs what the logo's breath would take.
        let still = motion::reduce_motion() || (sc.playing() && t >= sequence::BOOT_SECS && spin != GearSpin::Always);
        let (pose, opacity) = logo_pose(sc.view, spin, t, still);
        if let Some(wait) = logo_wait(sc.view, t).filter(|_| !still) {
            ctx.request_repaint_after(wait);
        }
        // Say it where the devices are: nothing here is real.
        let note = (sc.model.simulated() && sc.model.connected()).then_some("Simulated");
        let word = self.newer.map(|version| (version, outdated_text(ui)));
        let begin = paint_title(ui, row, sc.prefs, ink, note, word.as_ref().map(|(_, text)| text.size().x), &pose, opacity, sc.now);

        let close = button(ui, last, "Exit OpenVRX", icons::X, 14.0, ink.dim, false, palette().bad);
        let minimize = button(ui, last - vec2(BUTTON_STEP, 0.0), "Minimize", icons::MINUS, 14.0, ink.dim, false, with_alpha(ink.text, 0.12));
        if close.clicked() {
            sc.actions.push(AppAction::Exit);
        }
        if minimize.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if let Some((version, text)) = word {
            let response = outdated(ui, begin, text, title_right(last), ink);
            let clicked = response.clicked();
            menu::hint(response, prefs, hints, now, &format!("OpenVRX {version} is available"));
            if clicked {
                sc.actions.push(AppAction::Navigate(Page::About));
            }
        }
    }

    /// A device's icon, with its menu on a click.
    #[allow(clippy::too_many_arguments)]
    fn device(
        &self,
        ui: &mut Ui,
        sc: &mut StatusCtx<'_>,
        dev: &DeviceSnapshot,
        icon: Option<&IconTexture>,
        rect: Rect,
        ink: Ink,
        clock: &Clock,
    ) {
        let ctx = ui.ctx().clone();
        let id = dev.descriptor.id.0;
        let menu = MenuKind::Device(id);
        let hit = rect.expand2(vec2((sc.prefs.skin.icons.spacing * 0.5 - 1.0).clamp(0.0, 5.0), 5.0));
        let response = ui.interact(hit, Id::new(("status-device", id)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, display_name(dev)));
        let lift = motion::bool(&ctx, Id::new(("status-device-hover", id)), response.hovered() || sc.menus.is_open(menu), motion::FAST);
        if lift > 0.0 {
            ui.painter().rect_filled(hit, metrics::corner(7), with_alpha(ink.text, 0.10 * lift));
        }
        paint_device(ui, dev, icon, rect, sc.prefs, ink, clock);

        if let Some(pointer) = response.interact_pointer_pos().filter(|_| response.secondary_clicked()) {
            sc.menus.toggle(menu, Rect::from_pos(window_origin(&ctx) + pointer.to_vec2()), sc.now);
        } else if response.clicked() {
            sc.menus.toggle(menu, self.menu_anchor(&ctx, menu), sc.now);
        }
        if response.double_clicked() {
            sc.menus.close(sc.now);
            sc.actions.push(AppAction::ShowDevice(id));
        }
    }
}

/// The word that says there is a newer version.  It is as large as the title,
/// but not so large that it needs the room of the buttons.
fn outdated_text(ui: &Ui) -> Arc<Galley> {
    let size = styled::of(Element::StatusTitle).text_size(12.0).min(16.0);
    ui.fonts(|f| f.layout_no_wrap("Outdated".to_owned(), font::regular(size), Color32::PLACEHOLDER))
}

/// Draw the word behind the title, from `begin` on its baseline.  Nothing of
/// it is right of `right`, where the window buttons are.
fn outdated(ui: &mut Ui, begin: Pos2, text: Arc<Galley>, right: f32, ink: Ink) -> Response {
    let rect = Rect::from_min_size(pos2(begin.x, begin.y - widgets::baseline(&text)), text.size());
    let hit = rect.expand2(vec2(4.0, 4.0));
    // A drag that begins here would move the window otherwise.
    let response = ui.interact(hit.with_max_x(hit.right().min(right)), Id::new("status-outdated"), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Outdated"));
    let color = ink.readable(palette().warn);
    if response.hovered() || response.has_focus() {
        let y = (begin.y + 2.0).round() + 0.5;
        ui.painter().hline(rect.x_range(), y, Stroke::new(1.0, color));
    }
    ui.painter().galley(rect.min, text, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// When the logo has moved so far that it should be drawn again.  `t` is its
/// clock.
fn logo_wait(view: RuntimeView, t: f32) -> Option<Duration> {
    if t < sequence::BOOT_SECS || matches!(view, RuntimeView::Starting | RuntimeView::Stopping) {
        return Some(Duration::ZERO);
    }
    (view == RuntimeView::Running).then_some(Duration::from_millis(50))
}

/// Where the window's content starts on the desktop.
fn window_origin(ctx: &egui::Context) -> Pos2 {
    ctx.input(|i| i.viewport().inner_rect).map(|r| r.min).unwrap_or_default()
}

/// A button of the title row: a glyph that gets a background while hovered.
#[allow(clippy::too_many_arguments)]
fn title_button(ui: &mut Ui, center: Pos2, name: &str, glyph: &str, size: f32, color: Color32, pressed: bool, hover_fill: Color32) -> Response {
    let rect = Rect::from_center_size(center, vec2(BUTTON_STEP - 2.0, BUTTON_STEP - 2.0));
    let response = ui.interact(rect, Id::new(("status-title", name)), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    let mut color = color;
    if response.hovered() || pressed {
        ui.painter().rect_filled(rect, metrics::corner(5), hover_fill);
        if hover_fill.a() == 255 {
            color = palette().accent_ink;
        }
    }
    ui.painter().text(center, Align2::CENTER_CENTER, glyph, font::icon(size), color);
    response
}

// ---------------------------------------------------------------------------
// Message

/// What the status window has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Message {
    title: String,
    detail: String,
    tone: Tone,
    /// The driver that can be tried again.
    again: Option<String>,
}

impl Message {
    fn new(tone: Tone, title: impl Into<String>, detail: impl Into<String>) -> Option<Message> {
        Some(Message { title: title.into(), detail: detail.into(), tone, again: None })
    }

    /// Say why a driver was left out, with a button to try it again.
    fn left_out(title: &str, driver: &str, why: &str) -> Option<Message> {
        Some(Message { title: title.into(), detail: why.into(), tone: Tone::Warn, again: Some(driver.into()) })
    }

    /// What is wrong with a headset.
    fn of_trouble(trouble: Trouble) -> Option<Message> {
        match &trouble.fix {
            Some(Fix::TryAgain(driver)) => Self::left_out("Headset driver off", driver, &trouble.text),
            _ => Self::new(trouble.tone, trouble.name, trouble.text),
        }
    }
}

/// What needs the user's attention or tells them what is going on.  Like in
/// SteamVR that is nothing while the headset tracks and no app is running.
fn message(view: RuntimeView, model: &Model, config: Option<&RuntimeConfig>, failure: Option<&str>) -> Option<Message> {
    match view {
        RuntimeView::Starting => return Message::new(Tone::Neutral, "Starting…", ""),
        RuntimeView::Stopping => return Message::new(Tone::Neutral, "Stopping…", ""),
        RuntimeView::Stopped => {
            return Message::new(if failure.is_some() { Tone::Bad } else { Tone::Neutral }, "Not running", failure.unwrap_or_default())
        }
        RuntimeView::Running => {}
    }
    // What is wrong with a headset, first of all with the one in use, then with
    // one that a click may bring back.  While hardware is simulated, those
    // that are plugged in are left alone.
    let can_be_tried = |trouble: &Trouble| matches!(trouble.fix, Some(Fix::TryAgain(_)));
    let trouble = || {
        let troubles = headset_troubles(model, config).into_iter().filter(|t| t.tone != Tone::Info);
        troubles.min_by_key(|t| (!t.in_use, !can_be_tried(t)))
    };
    let Some(hmd) = model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay) else {
        if let Some(trouble) = trouble() {
            return Message::of_trouble(trouble);
        }
        if let Some(driver) = model.info.as_ref().and_then(|info| info.left_out.first()) {
            return Message::left_out("Driver turned off", &driver.name, &driver.text);
        }
        if let Some(problem) = model.info.as_ref().and_then(|info| info.problems.first()) {
            return Message::new(Tone::Warn, "Headset not found", problem);
        }
        return if model.devices.is_empty() {
            Message::new(Tone::Neutral, "Searching…", "Turn on your headset and controllers, or rescan from the Devices menu.")
        } else {
            Message::new(Tone::Warn, "Headset not found", "")
        };
    };
    // Why it gets no picture says more than that it isn't tracked, which often
    // has the same cause.  What is wrong with another one says less.
    let tracked = tracking_status(hmd).1 == Tone::Ok;
    if let Some(trouble) = trouble().filter(|t| hmd.connected && t.tone != Tone::Neutral && (t.in_use || tracked)) {
        return Message::of_trouble(trouble);
    }
    match tracking_status(hmd) {
        (_, Tone::Ok) => {
            let scene = model.live.scene()?;
            Message::new(Tone::Neutral, scene.name.clone(), "Running")
        }
        _ if !hmd.connected => Message::new(Tone::Warn, "Headset disconnected", ""),
        ("Waiting", _) => Message::new(Tone::Neutral, "Searching…", ""),
        ("Lost", _) => Message::new(Tone::Warn, "Searching…", "The headset lost tracking."),
        (status, tone) => Message::new(tone, "Headset", format!("Tracking: {}", status.to_lowercase())),
    }
}

/// The logo's clock: the start-up animation at the speed chosen for it,
/// then on at the normal speed without a jump.
fn boot_clock(elapsed: f32, splash: &styled::Styled) -> f32 {
    let boot = sequence::BOOT_SECS;
    if !splash.animated() {
        return elapsed + boot;
    }
    let speed = splash.speed().max(0.05);
    if elapsed * speed < boot {
        elapsed * speed
    } else {
        elapsed + boot - boot / speed
    }
}

fn message_area(ui: &mut Ui, sc: &mut StatusCtx<'_>, area: Rect, ink: Ink, p: &Palette, hints: &mut BackgroundCache) {
    let mut right = area.right();
    // The first line's center, where SteamVR has it.
    let first_line = area.top() + font::grown(14.0);
    let message = message(sc.view, sc.model, sc.config, sc.detail);
    let button = match message.as_ref().and_then(|message| message.again.as_ref()) {
        _ if sc.view == RuntimeView::Stopped => Some(("status-start", "Start", 32.0, AppAction::StartRuntime)),
        // The title next to it needs more room.
        Some(driver) => Some(("status-try-again", "Try again", 20.0, AppAction::Send(Command::TryDriver(driver.clone())))),
        None => None,
    };
    if let Some((id, label, around, action)) = button {
        let response = message_button(ui, id, label, around, pos2(right, first_line), p);
        right = response.rect.left() - 10.0;
        if response.clicked() {
            sc.actions.push(action);
        }
    }
    let Some(message) = message else { return };

    let color = match message.tone {
        Tone::Neutral => ink.text,
        tone => ink.readable(p.tone(tone)),
    };
    let title = widgets::elided(ui, &message.title, font::regular(18.5), color, right - area.left());
    let title_h = title.size().y;
    let mut cut = title.elided;
    ui.painter().galley(pos2(area.left(), first_line - title_h * 0.5), title, color);
    if !message.detail.is_empty() {
        let mut job = LayoutJob::simple(message.detail.clone(), font::regular(12.0), ink.dim, area.width());
        job.wrap.max_rows = 2;
        let detail = ui.fonts(|f| f.layout_job(job));
        cut |= detail.elided;
        ui.painter().galley(pos2(area.left(), first_line + title_h * 0.5), detail, ink.dim);
    }
    let more = more_about(&message, sc.view, sc.detail);
    let sense = if more.is_some() { Sense::click() } else { Sense::hover() };
    let mut response = ui.interact(area.with_max_x(right), Id::new("status-message"), sense);
    if let Some(more) = more {
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &message.title));
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            sc.actions.push(more);
        }
    }
    if cut {
        let whole = format!("{}\n{}", message.title, message.detail);
        menu::hint(response, sc.prefs, hints, sc.now, whole.trim_end());
    }
}

/// The button next to a message, left of `end`.  `around` is what it is wider
/// than its text.
fn message_button(ui: &mut Ui, id: &str, label: &str, around: f32, end: Pos2, p: &Palette) -> Response {
    let s = styled::with(Element::StatusStart, p);
    let galley = ui.painter().layout_no_wrap(label.into(), s.font(Weight::Semibold, 12.0), s.text(p.accent_ink));
    let size = vec2(galley.size().x + around, font::grown(26.0));
    let rect = Rect::from_min_size(pos2(end.x - size.x, end.y - size.y * 0.5), size);
    let response = ui.interact(rect, Id::new(id), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let fill = s.fill(p.accent);
    let hovered = if s.has_fill() { openvrx_brand::theme::mix(fill, p.text_strong, 0.12) } else { p.accent_bright };
    ui.painter().rect_filled(rect, s.corner(8), if response.hovered() { hovered } else { fill });
    ui.painter().galley(rect.center() - galley.size() * 0.5, galley, s.text(p.accent_ink));
    response
}

/// Where a click on what is wrong leads: to the page that says more about it,
/// or to the report of a problem that ended the runtime.
fn more_about(message: &Message, view: RuntimeView, failure: Option<&str>) -> Option<AppAction> {
    match view {
        RuntimeView::Running if message.tone != Tone::Neutral => Some(AppAction::Navigate(Page::Devices)),
        RuntimeView::Stopped if failure.is_some() => Some(AppAction::Open(WindowKind::Report)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, HardwareReport, PanelState};
    use openvrx_core::pose::{Pose, TrackingResult};
    use openvrx_ipc::status::CompositorStatus;
    use openvrx_ipc::{LeftOutDriver, RuntimeInfo};

    fn headset(tracking: bool) -> Model {
        let mut device = crate::model::test_device(0, DeviceClass::HeadMountedDisplay);
        device.connected = true;
        device.pose = if tracking { Pose::identity_valid() } else { Pose::default() };
        let mut model = Model::default();
        model.devices.push(device);
        model
    }

    fn said(view: RuntimeView, model: &Model, failure: Option<&str>) -> Option<Message> {
        message(view, model, None, failure)
    }

    #[test]
    fn a_click_on_a_failure_leads_to_the_report() {
        let failed = said(RuntimeView::Stopped, &Model::default(), Some("It crashed")).unwrap();
        assert!(matches!(more_about(&failed, RuntimeView::Stopped, Some("It crashed")), Some(AppAction::Open(WindowKind::Report))));
        let stopped = said(RuntimeView::Stopped, &Model::default(), None).unwrap();
        assert!(more_about(&stopped, RuntimeView::Stopped, None).is_none());
    }

    #[test]
    fn a_logo_that_rests_needs_no_frames() {
        let boot = sequence::BOOT_SECS;
        for (view, t, wait) in [
            (RuntimeView::Running, boot * 0.5, Some(0)),
            (RuntimeView::Starting, boot + 1.0, Some(0)),
            (RuntimeView::Running, boot + 1.0, Some(50)),
            (RuntimeView::Stopped, boot + 1.0, None),
        ] {
            assert_eq!(logo_wait(view, t), wait.map(Duration::from_millis), "{view:?} at {t}");
        }
    }

    #[test]
    fn no_frames_are_asked_for_while_a_game_covers_the_window() {
        let mut shown = title_tests::Shown::new(1);
        shown.prefs.skin.icons.tint = crate::skin::IconTint::Gradient;
        shown.prefs.skin.icons.gradient.animate = true;
        shown.model.live.sessions.push(title_tests::game());
        let mut wait = |covered: bool| {
            // The first frames of a context ask for others by themselves.
            let mut wait = || {
                shown.window.cover = if covered { Cover::found(shown.now) } else { Cover::default() };
                shown.frame(Vec::new()).viewport_output[&egui::ViewportId::ROOT].repaint_delay
            };
            (0..10).map(|_| wait()).last().unwrap()
        };
        assert!(wait(false) < Duration::from_millis(250), "its colors change");
        assert_eq!(wait(true), Duration::MAX);
    }

    #[test]
    fn nothing_is_said_while_all_is_well() {
        assert_eq!(said(RuntimeView::Running, &headset(true), None), None);
        assert!(said(RuntimeView::Running, &headset(false), None).is_some());
        assert_eq!(said(RuntimeView::Running, &Model::default(), None).unwrap().title, "Searching…");
        assert_eq!(said(RuntimeView::Starting, &Model::default(), None).unwrap().title, "Starting…");
        let failed = said(RuntimeView::Stopped, &Model::default(), Some("It crashed")).unwrap();
        assert_eq!((failed.tone, failed.detail.as_str()), (Tone::Bad, "It crashed"));
    }

    #[test]
    fn why_the_headset_gets_no_picture_is_said_also_while_it_isnt_tracked() {
        for result in [TrackingResult::Uninitialized, TrackingResult::Lost, TrackingResult::Valid] {
            let mut model = headset(false);
            model.devices[0].pose.result = result;
            model.live.compositor = Some(CompositorStatus { problem: Some("Its cable is out.".into()), ..CompositorStatus::default() });
            let message = said(RuntimeView::Running, &model, None).unwrap();
            assert_eq!((message.tone, message.detail.as_str()), (Tone::Warn, "Its cable is out."), "{result:?}");
            let more = more_about(&message, RuntimeView::Running, None);
            assert!(matches!(more, Some(AppAction::Navigate(Page::Devices))), "{result:?}");
            model.devices[0].connected = false;
            assert_eq!(said(RuntimeView::Running, &model, None).unwrap().title, "Headset disconnected");
        }
    }

    #[test]
    fn a_headset_that_has_just_come_is_no_trouble() {
        let mut model = headset(false);
        model.devices[0].pose.result = TrackingResult::Uninitialized;
        // What draws was asked just before.
        let problem = Some("No headset is connected.".into());
        let earlier = CompositorStatus { adapter: "A graphics card".into(), problem, ..CompositorStatus::default() };
        model.live.compositor = Some(earlier.clone());
        let message = said(RuntimeView::Running, &model, None).unwrap();
        assert_eq!((message.tone, message.title.as_str(), message.detail.as_str()), (Tone::Neutral, "Searching…", ""));
        // It has heard of it since, or doesn't run at all.
        for now in [CompositorStatus { render_size: [1080, 1200], ..earlier.clone() }, CompositorStatus { adapter: String::new(), ..earlier }] {
            model.live.compositor = Some(now);
            assert_eq!(said(RuntimeView::Running, &model, None).unwrap().tone, Tone::Warn);
        }
    }

    #[test]
    fn a_driver_that_was_left_out_says_so_and_can_be_tried_again() {
        let left_out = |name: &str| LeftOutDriver { name: name.into(), text: format!("{name} crashed twice while starting.") };
        let mut model = Model::default();
        let problems = vec!["The sound devices can't be switched.".into(), left_out("other").text];
        model.info = Some(RuntimeInfo { problems, left_out: vec![left_out("other"), left_out("lighthouse")], ..RuntimeInfo::default() });
        let shown = |model: &Model| {
            let message = said(RuntimeView::Running, model, None).unwrap();
            (message.title, message.detail, message.again)
        };
        let expect = |title: &str, driver: &str| (title.to_owned(), left_out(driver).text, Some(driver.to_owned()));
        assert_eq!(shown(&model), expect("Driver turned off", "other"));
        // That of the headset that is plugged in matters most.
        let lighthouse = DriverMatch::Installed { name: "lighthouse".into(), path: String::new() };
        let missing = DriverMatch::Missing { name: "example".into(), get: "Install it.".into() };
        model.live.hardware = Some(Ok(plugged_in(&[("A second one", missing), ("HTC Vive", lighthouse)])));
        assert_eq!(shown(&model), expect("Headset driver off", "lighthouse"));
        model.info = Some(RuntimeInfo::default());
        assert_eq!(shown(&model).2, None);
    }

    /// Headsets on USB whose displays aren't connected.
    fn plugged_in(headsets: &[(&str, DriverMatch)]) -> HardwareReport {
        let item = |(name, driver): &(&str, DriverMatch)| HardwareItem {
            key: (*name).into(),
            name: (*name).into(),
            vendor: String::new(),
            kind: HardwareKind::Headset,
            serial: None,
            usb: Vec::new(),
            panel: PanelState::Missing,
            display: None,
            driver: driver.clone(),
            blocked: None,
        };
        HardwareReport { items: headsets.iter().map(item).collect(), generation: 1 }
    }

    #[test]
    fn a_headset_that_is_plugged_in_but_unusable_says_why() {
        let driver = DriverMatch::Missing { name: "lighthouse".into(), get: "Install SteamVR.".into() };
        let mut model = Model::default();
        model.live.hardware = Some(Ok(plugged_in(&[("HTC Vive", driver)])));
        let message = said(RuntimeView::Running, &model, None).unwrap();
        assert_eq!((message.title.as_str(), message.tone), ("HTC Vive", Tone::Warn));
        assert!(message.detail.contains("Install SteamVR."), "{}", message.detail);
    }

    #[test]
    fn a_second_headset_that_is_unusable_doesnt_hide_how_the_one_in_use_is() {
        let second = ("A second one", DriverMatch::Missing { name: "example".into(), get: "Install it.".into() });
        let vive = ("HTC Vive", DriverMatch::Installed { name: "lighthouse".into(), path: String::new() });
        let (both, only_the_second) = (plugged_in(&[second.clone(), vive]), plugged_in(&[second]));
        let shown = CompositorStatus { presenting: true, ..CompositorStatus::default() };
        let not_shown = CompositorStatus { problem: Some("Its cable is out.".into()), ..CompositorStatus::default() };
        let nothing_yet = CompositorStatus::default();
        for (hardware, compositor, tracking, title, detail) in [
            (&both, &shown, TrackingResult::Lost, "Searching…", "The headset lost tracking."),
            (&both, &shown, TrackingResult::OutOfRange, "Headset", "Tracking: out of range"),
            (&both, &shown, TrackingResult::Valid, "A second one", "Its driver, example, isn't installed. Install it."),
            (&both, &not_shown, TrackingResult::Lost, "HTC Vive", "Its display isn't connected."),
            (&both, &not_shown, TrackingResult::Valid, "HTC Vive", "Its display isn't connected."),
            (&only_the_second, &not_shown, TrackingResult::Lost, "HeadMountedDisplay", "Its cable is out."),
            (&only_the_second, &not_shown, TrackingResult::Valid, "HeadMountedDisplay", "Its cable is out."),
            (&only_the_second, &nothing_yet, TrackingResult::Uninitialized, "Searching…", ""),
        ] {
            let mut model = headset(true);
            model.devices[0].descriptor.provider = "lighthouse".into();
            model.devices[0].pose.result = tracking;
            model.live.hardware = Some(Ok(hardware.clone()));
            model.live.compositor = Some(compositor.clone());
            let message = said(RuntimeView::Running, &model, None).unwrap();
            assert!(message.title == title && message.detail.starts_with(detail), "{message:?} while it is {tracking:?} and {compositor:?}");
        }
    }
}
