//! Taking over the play area that was set up in SteamVR: which one, what it
//! looks like, what it replaces, and the way back.

use std::sync::mpsc::{channel, Receiver, TryRecvError};

use egui::{vec2, Align, Layout, Rect, RichText, Sense, Shape, Stroke, Ui};
use glam::Vec2;
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::picture::Map;
use openvrx_room_setup::{heading_of, set_up_there, RoomSetup, SetupPlace};
use openvrx_steamvr_import::boundary::{self, Fit, PlayArea};

use super::kept::{self, Kept};
use super::{note, NO_STEAM};
use crate::app::{AppAction, RuntimeView};
use crate::pages::{room, PageCtx};

/// The title of the card.
pub const TITLE: &str = "Import boundary";
/// SteamVR's file is read again after this long, in seconds.
const READ_AGAIN: f64 = 3.0;
/// Height of the pictures.
const PICTURE: f32 = 250.0;

type Areas = Result<Vec<PlayArea>, String>;

/// What the card remembers.
#[derive(Default)]
pub struct State {
    /// What SteamVR has, or why there is nothing, and when it was read.
    read: Option<(f64, Areas)>,
    /// Reading it, while that goes on.
    reading: Option<Receiver<Areas>>,
    /// The tracking space that the user picked one of.
    picked: Option<u64>,
    /// The play areas from before an import.
    kept: Vec<Kept>,
    /// What was sent to the runtime the last time.
    sent: Option<RoomSetup>,
    /// Why nothing was imported.
    problem: Option<String>,
}

impl State {
    #[cfg(test)]
    pub fn pick(&mut self, universe: u64) {
        self.picked = Some(universe);
    }

    #[cfg(test)]
    pub fn is_read(&self) -> bool {
        self.read.is_some() && self.reading.is_none()
    }

    /// Read SteamVR's file every now and then, on a thread of its own: it may
    /// be large.  What was read before stays until then.
    fn read(&mut self, ctx: &egui::Context, now: f64, files: &super::Files) {
        if let Some(reading) = &self.reading {
            let areas = match reading.try_recv() {
                Ok(areas) => areas,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("SteamVR's play areas can't be read.".to_owned()),
            };
            (self.read, self.reading) = (Some((now, areas)), None);
        }
        if self.read.as_ref().is_some_and(|(when, _)| (0.0..READ_AGAIN).contains(&(now - when))) {
            return;
        }
        self.kept = kept::load(&files.own);
        let Some(places) = &files.steamvr else {
            self.read = Some((now, Err(NO_STEAM.to_owned())));
            return;
        };
        let (tx, rx) = channel();
        let (file, ctx) = (places.boundary_file(), ctx.clone());
        std::thread::spawn(move || {
            // Nobody listens any more when the page's state is gone.
            let _ = tx.send(boundary::read(&file));
            ctx.request_repaint();
        });
        self.reading = Some(rx);
    }

    /// The one to show: the user's choice, else the one that belongs to the
    /// headset's tracking, else the only one.
    fn chosen<'a>(&self, areas: &'a [PlayArea], space: Option<&str>) -> Option<&'a PlayArea> {
        let picked = areas.iter().find(|area| Some(area.universe) == self.picked);
        let only = || areas.first().filter(|_| areas.len() == 1);
        picked.or_else(|| areas.iter().find(|area| area.fit(space) == Fit::Same)).or_else(only)
    }
}

/// The card, which is on SteamVR's page and on the one of the play area.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let (now, files) = (ctx.now, ctx.state.steamvr.files());
    ctx.state.steamvr.boundary.read(ui.ctx(), now, &files);
    let areas = ctx.state.steamvr.boundary.read.as_ref().map(|(_, areas)| areas.clone());
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::BOUNDING_BOX, TITLE, Some("The play area you set up in SteamVR: walls, floor and seated position"), |_| {});
        ui.add_space(6.0);
        match areas {
            Some(Ok(areas)) if areas.is_empty() => note(ui, "SteamVR has no play area yet, so there is nothing to import."),
            Some(Ok(areas)) => choice(ui, ctx, &areas),
            Some(Err(why)) => note(ui, &why),
            None => {}
        }
        way_back(ui, ctx);
        if let Some(problem) = &ctx.state.steamvr.boundary.problem {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, problem);
        }
    });
}

fn choice(ui: &mut Ui, ctx: &mut PageCtx<'_>, areas: &[PlayArea]) {
    let space = ctx.model.room_status.space.clone().filter(|_| ctx.model.connected());
    let space = space.as_deref();
    let chosen = ctx.state.steamvr.boundary.chosen(areas, space).cloned();
    if areas.len() > 1 {
        note(ui, "SteamVR has one for each tracking space: for each set of base stations, and for each kind of headset.");
        for area in areas {
            let selected = chosen.as_ref().is_some_and(|chosen| chosen.universe == area.universe);
            if row(ui, area, selected, area.fit(space)) {
                let state = &mut ctx.state.steamvr.boundary;
                (state.picked, state.problem) = (Some(area.universe), None);
            }
        }
    } else if let Some(area) = &chosen {
        row(ui, area, true, area.fit(space));
    }
    match &chosen {
        Some(area) => preview(ui, ctx, area, area.fit(space)),
        None if space.is_some() => note(ui, "None of them belongs to the tracking space your headset is in. Pick one to see it."),
        None if ctx.model.connected() => note(ui, "OpenVRX can't tell yet which one belongs to your headset. Turn the headset on, or pick one to see it."),
        None => note(ui, "While the runtime runs and the headset is on, OpenVRX can tell which one belongs to it. Pick one to see it."),
    }
}

/// One of them; true when it was clicked.
fn row(ui: &mut Ui, area: &PlayArea, selected: bool, fit: Fit) -> bool {
    let p = palette();
    let size = vec2(ui.available_width(), font::grown(50.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let title = match &area.room {
        Ok(room) if area.has_boundary() => format!("{}, {}", room.kind_name(), room.shape_text()),
        Ok(_) => "Only a floor".to_owned(),
        Err(_) => "Can't be used".to_owned(),
    };
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, &title));
    let painter = ui.painter();
    if selected || response.hovered() {
        painter.rect_filled(rect, openvrx_brand::metrics::corner(6), if selected { p.accent_soft } else { p.surface_hi });
    }
    let picture = Rect::from_min_size(rect.min + vec2(8.0, 5.0), vec2(size.y - 10.0, size.y - 10.0));
    if let Ok(room) = &area.room {
        outline(painter, picture, room, if selected { p.accent } else { p.text_dim });
    }
    let saved = if area.saved.is_empty() { String::new() } else { format!("Saved {}", area.saved) };
    let belongs = match fit {
        Fit::Same => "belongs to your headset's tracking",
        Fit::Other => "another tracking space",
        Fit::Unknown => "",
    };
    let detail: Vec<&str> = [saved.as_str(), belongs].into_iter().filter(|part| !part.is_empty()).collect();
    let left = picture.right() + 14.0;
    let width = rect.right() - left - 8.0;
    let title = widgets::elided(ui, &title, font::semibold(13.5), p.text_strong, width);
    let color = if fit == Fit::Same { p.text } else { p.text_dim };
    let detail = widgets::elided(ui, &detail.join(" · "), font::regular(12.0), color, width);
    let top = rect.center().y - (title.size().y + detail.size().y + 1.0) / 2.0;
    let below = top + title.size().y + 1.0;
    painter.galley(egui::pos2(left, top), title, p.text_strong);
    painter.galley(egui::pos2(left, below), detail, color);
    response.clicked()
}

/// The shape of a room, small.
fn outline(painter: &egui::Painter, rect: Rect, room: &RoomSetup, color: egui::Color32) {
    let corners = room.shown_boundary();
    let (Some(min), Some(max)) = (corners.iter().copied().reduce(Vec2::min), corners.iter().copied().reduce(Vec2::max)) else { return };
    let scale = (rect.width() - 4.0) / (max - min).max_element().max(0.1);
    let at = |corner: &Vec2| {
        let away = (*corner - (min + max) / 2.0) * scale;
        rect.center() + vec2(away.x, away.y)
    };
    painter.add(Shape::closed_line(corners.iter().map(at).collect(), Stroke::new(1.5, color)));
}

/// What importing this one does, and the button for it.
fn preview(ui: &mut Ui, ctx: &mut PageCtx<'_>, area: &PlayArea, fit: Fit) {
    let room = match &area.room {
        Ok(room) => room,
        Err(why) => {
            widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("This one can't be imported: {why}."));
            return;
        }
    };
    let current = ctx.model.room.clone().filter(|_| ctx.model.connected());
    // Resetting the seated position makes no other room of it.
    let is_in_use = current.as_ref().is_some_and(|current| current.is_same_area(room));
    let old = current.as_ref().filter(|current| current.has_play_area() && !is_in_use);
    ui.add_space(4.0);
    pictures(ui, ctx, room, old, fit);
    ui.add_space(4.0);
    for text in &area.notes {
        note(ui, text);
    }
    if is_in_use {
        let (icon, tone, text) = match fit {
            Fit::Same => (icons::CHECK_CIRCLE, Tone::Ok, "This is your play area in OpenVRX now."),
            Fit::Other => (
                icons::WARNING,
                Tone::Warn,
                "This is your play area in OpenVRX now, but it was set up in another tracking space than the one your headset is in. Its walls, its front and \
                 its floor are most likely in the wrong place.",
            ),
            Fit::Unknown => (
                icons::INFO,
                Tone::Info,
                "This is your play area in OpenVRX now. When your headset turns out to be in another tracking space, it isn't used there, and OpenVRX tells you.",
            ),
        };
        widgets::callout(ui, icon, tone, text);
        return;
    }
    match fit {
        Fit::Same => {}
        Fit::Other => widgets::callout(
            ui,
            icons::WARNING,
            Tone::Warn,
            "It was set up in another tracking space than the one your headset is in: with other base stations, with another kind of headset, or before \
             SteamVR measured the base stations again. Its walls, its front and its floor will most likely be in the wrong place.",
        ),
        Fit::Unknown if ctx.model.connected() => widgets::callout(
            ui,
            icons::INFO,
            Tone::Info,
            "OpenVRX can't tell yet whether it belongs to the tracking space your headset is in. Turn the headset on where its tracking works to find out. \
             If you import it now and it belongs to another one, it isn't used, and OpenVRX tells you.",
        ),
        Fit::Unknown => {}
    }
    if !ctx.model.connected() {
        ui.horizontal_wrapped(|ui| {
            if ctx.view == RuntimeView::Stopped {
                note(ui, "The runtime keeps your play area, so it has to run for the import.");
                if ui.add(Btn::secondary("Start runtime").icon(icons::PLAY).small()).clicked() {
                    ctx.actions.push(AppAction::StartRuntime);
                }
            } else {
                note(ui, "The runtime is starting or stopping. You can import it in a moment.");
            }
        });
        return;
    }
    if ctx.model.room_status.set_up_by == Some(SetupPlace::Headset) {
        let (title, text) = set_up_there(SetupPlace::Headset);
        widgets::callout(ui, icons::HAND_POINTING, Tone::Info, &format!("{title}. {text}"));
        return;
    }
    note(ui, &match old {
        Some(old) => format!("It replaces your play area, {}. The old one is kept, and you can bring it back here.", old.shape_text()),
        None => "You have no play area in OpenVRX yet, so nothing is replaced.".to_owned(),
    });
    if ctx.state.room.draft.is_some() {
        note(ui, "What you changed on the room page and haven't saved yet is lost.");
    }
    let button = if fit == Fit::Other { Btn::secondary("Import it anyway") } else { Btn::primary("Import boundary") };
    if ui.add_enabled(current.is_some(), button.icon(icons::DOWNLOAD_SIMPLE)).clicked() {
        // Where the user insists, it belongs to the space the headset is in.
        let measured_in = room.measured_in.filter(|_| fit != Fit::Other);
        import(ctx, &RoomSetup { measured_in, ..room.clone() });
    }
}

/// Use this room, and keep the one that is there.
fn import(ctx: &mut PageCtx<'_>, new: &RoomSetup) {
    let Some(current) = ctx.model.room.clone() else { return };
    let folder = ctx.state.steamvr.files().own;
    let kept = kept::keep(&folder, ctx.model.room_status.space.as_deref(), &current, new);
    ctx.state.steamvr.boundary.problem = kept.as_ref().err().cloned();
    if kept.is_ok() && room::replace(ctx, new) {
        let state = &mut ctx.state.steamvr.boundary;
        (state.sent, state.kept) = (Some(new.clone()), kept::load(&folder));
        tracing::info!(size = new.shape_text(), "took over the play area of SteamVR");
    }
}

/// The offer to use the play area from before the import again.
fn way_back(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(current) = ctx.model.room.as_ref().filter(|_| ctx.model.connected()) else { return };
    let state = &ctx.state.steamvr.boundary;
    let Some(old) = kept::way_back(&state.kept, ctx.model.room_status.space.as_deref(), current).cloned() else { return };
    // What was sent a moment ago isn't there yet.
    let is_done = state.sent.as_ref().is_some_and(|sent| sent.is_same_area(current));
    let title = if is_done { "The import is done" } else { "Your play area from before the last import" };
    ui.add_space(4.0);
    ui.separator();
    let text = format!("{}, {}. It is kept.", old.kind_name(), old.shape_text());
    let text = if is_done { format!("Your old play area is kept: {}, {}.", old.kind_name(), old.shape_text()) } else { text };
    let button = Btn::secondary("Bring the old one back").icon(icons::ARROW_COUNTER_CLOCKWISE).small();
    if widgets::setting_row(ui, title, &text, |ui| ui.add(button).clicked()) {
        room::replace(ctx, &old);
    }
}

/// The one from SteamVR and the one that is there, from above.
fn pictures(ui: &mut Ui, ctx: &PageCtx<'_>, new: &RoomSetup, old: Option<&RoomSetup>, fit: Fit) {
    let gap = 14.0;
    let count = if old.is_some() { 2.0 } else { 1.0 };
    let width = (ui.available_width() - gap * (count - 1.0)) / count;
    let head = ctx.model.devices.iter().find(|d| d.connected && d.descriptor.class == DeviceClass::HeadMountedDisplay && d.pose.result.is_valid());
    let user = head.map(|head| (Vec2::new(head.pose.position.x, head.pose.position.z), heading_of(&head.pose)));
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        // In another tracking space the user would be shown anywhere.
        let shown = [(Some(new), "From SteamVR", user.filter(|_| fit == Fit::Same)), (old, "Now", user)];
        for (room, title, user) in shown.into_iter().filter_map(|(room, title, user)| Some((room?, title, user))) {
            ui.allocate_ui_with_layout(vec2(width, PICTURE + 22.0), Layout::top_down(Align::Min), |ui| {
                ui.label(RichText::new(title).font(font::semibold(13.0)).color(palette().text));
                let (rect, _) = ui.allocate_exact_size(vec2(width, PICTURE), Sense::hover());
                Map { user, sizes: true, ..Map::of(room) }.paint(ui.painter(), rect, 12.0);
            });
        }
    });
}
