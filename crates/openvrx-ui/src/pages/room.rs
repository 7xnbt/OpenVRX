//! Room setup.  While there is no play area it goes step by step
//! ([`steps`]); afterwards it shows the one that is there, and everything
//! about it can be changed ([`adjust`]).

use egui::{vec2, RichText, Ui};
use glam::{Vec2, Vec3};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::{
    heading_of, headset_tracking, set_up_there, Claim, Countdown, HeadsetTracking, Here, RoomSetup, Seen, SetupPlace, Stage, Warning, Wizard,
    SETUP_KEPT,
};

use super::{runtime_required, two_columns, PageCtx};
use crate::backend::Command;
use crate::space::{Camera, SpaceView};

mod adjust;
mod floor;
mod steps;
#[cfg(test)]
mod tests;
mod trace;

/// How long the runtime may take to use a room that was sent, in seconds.
const ANSWER: f64 = 3.0;
/// The page wasn't shown for this long: the user was somewhere else, in
/// seconds.
const AWAY: f64 = 3.0;

/// Room page state.
pub struct State {
    pub camera: Camera,
    /// The saved room that the camera was put around.
    framed: Option<RoomSetup>,
    pub draft: Option<RoomSetup>,
    /// The saved room that the draft was made from.
    base: Option<RoomSetup>,
    /// The room before the last change and after it.
    undo: Option<(RoomSetup, RoomSetup)>,
    /// The room that was sent the last time, until it is the saved one, and
    /// when that was.
    sent_room: Option<RoomSetup>,
    sent: f64,
    /// What to tell the user once it is saved: a title and a text.
    news: Option<(String, String)>,
    /// When the page was shown the last time.
    seen: f64,
    /// The setup, while it goes on.
    pub wizard: Option<Wizard>,
    pub trace: trace::Trace,
    /// Tells the runtime while the room is set up here.
    claim: Claim,
    /// The spot is fixed, or the front turned, when this is over: which of
    /// them depends on the page it was started on, and it ends with it.
    countdown: Option<(Stage, Countdown)>,
    pub floor: Option<floor::FloorCal>,
    /// Why measuring didn't work, on the setup's page.
    floor_problem: Option<String>,
    pub floor_device: Option<u32>,
    /// Everything that can be changed by hand is shown.
    pub adjust: bool,
    /// The page shows what can be taken over from SteamVR.
    pub importing: bool,
}

impl State {
    /// Whether a setup is under way here that would be a pity to lose.
    /// Closing its window doesn't end it, so one that the user has left counts
    /// for as long as the headset keeps one.
    pub fn goes_on(&self, now: f64) -> bool {
        now - self.seen < SETUP_KEPT.as_secs_f64() && self.wizard.as_ref().is_some_and(Wizard::is_under_way)
    }
}

#[cfg(test)]
impl State {
    /// The room that was sent the last time.
    pub fn sent_room(&self) -> Option<&RoomSetup> {
        self.sent_room.as_ref()
    }
}

impl Default for State {
    fn default() -> Self {
        State {
            camera: Camera::around(None, false),
            framed: None,
            draft: None,
            base: None,
            undo: None,
            sent_room: None,
            sent: -ANSWER,
            news: None,
            seen: 0.0,
            wizard: None,
            trace: trace::Trace::default(),
            claim: Claim::new(SetupPlace::Pc),
            countdown: None,
            floor: None,
            floor_problem: None,
            floor_device: None,
            adjust: false,
            importing: false,
        }
    }
}

/// Save/discard buttons in the page header while there are unsaved edits,
/// and undoing the last change that was saved.
pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    settle(ctx);
    // The setup saves at its end, and says so itself.
    if ctx.state.room.wizard.is_some() {
        return;
    }
    let Some(draft) = ctx.state.room.draft.clone() else {
        let undo = ctx.state.room.undo.as_ref().filter(|(_, new)| ctx.model.room.as_ref() == Some(new)).map(|(old, _)| old.clone());
        if let Some(old) = undo {
            if ui.add(Btn::ghost("Undo").icon(icons::ARROW_COUNTER_CLOCKWISE)).on_hover_text("Back to the room before the last change").clicked() {
                save_now(ctx, &old);
                ctx.state.room.undo = None;
            }
        }
        return;
    };
    // What was just sent is about to be saved.
    if ctx.state.room.sent_room.is_some() && ctx.now - ctx.state.room.sent < ANSWER {
        return;
    }
    if ui.add(Btn::primary("Save room setup").icon(icons::CHECK)).clicked() {
        save_now(ctx, &draft);
    }
    if ui.add(Btn::ghost("Discard")).clicked() {
        ctx.state.room.draft = None;
    }
    widgets::pill(ui, "Unsaved changes", Tone::Warn);
}

/// Send a room to the runtime, so that it can be undone.  The runtime's
/// answer tells the user that it was saved, or why not.
fn send(ctx: &mut PageCtx<'_>, room: &RoomSetup) -> bool {
    match toml::to_string_pretty(room) {
        Ok(text) => {
            ctx.send(Command::SetRoom(text));
            let state = &mut ctx.state.room;
            state.undo = ctx.model.room.clone().map(|old| (old, room.clone()));
            (state.sent_room, state.sent, state.news) = (Some(room.clone()), ctx.now, None);
            true
        }
        Err(e) => {
            ctx.notify(Tone::Bad, "Couldn't save the room setup", e.to_string());
            false
        }
    }
}

/// This is the draft now.  It stays until the runtime has it, so that nothing
/// is lost when it can't be saved.
fn keep_draft(ctx: &mut PageCtx<'_>, room: &RoomSetup) {
    let state = &mut ctx.state.room;
    if state.draft.is_none() {
        state.base = ctx.model.room.clone();
    }
    state.draft = Some(room.clone());
}

/// Save the room as it is shown, with everything the user has changed.
fn save_now(ctx: &mut PageCtx<'_>, room: &RoomSetup) {
    if send(ctx, room) {
        keep_draft(ctx, room);
    }
}

/// Use another room instead of the saved one, as when it comes from SteamVR.
/// Whatever was being changed or set up is over.
pub(super) fn replace(ctx: &mut PageCtx<'_>, room: &RoomSetup) -> bool {
    let sent = send(ctx, room);
    if sent {
        steps::stop(ctx);
        ctx.state.room.draft = None;
    }
    sent
}

/// Change the saved room, and save only that.  Other changes in `room`, the
/// draft, stay unsaved.
fn change_now(ctx: &mut PageCtx<'_>, room: &mut RoomSetup, change: impl Fn(&mut RoomSetup)) -> bool {
    // What was sent a moment ago is about to be the saved one.
    let on_its_way = ctx.state.room.sent_room.clone().filter(|_| ctx.now - ctx.state.room.sent < ANSWER);
    let Some(mut saved) = on_its_way.or_else(|| ctx.model.room.clone()) else { return false };
    change(&mut saved);
    change(room);
    let sent = send(ctx, &saved);
    keep_draft(ctx, room);
    sent
}

/// Forget a draft that is saved, or whose room is another one by now: it was
/// changed in the headset, or belongs to other base stations.
fn settle(ctx: &mut PageCtx<'_>) {
    let state = &mut ctx.state.room;
    let saved = ctx.model.room.as_ref();
    let mut news = None;
    if saved.is_some() && saved == state.sent_room.as_ref() {
        // The changes that are left are changes of this one.
        state.base = state.sent_room.take();
        news = state.news.take();
    }
    let gone = match &state.draft {
        Some(draft) if saved == Some(draft) => {
            state.draft = None;
            false
        }
        Some(_) => ctx.now - state.sent >= ANSWER && saved != state.base.as_ref(),
        None => false,
    };
    if gone {
        state.draft = None;
        ctx.notify(Tone::Info, "The room has changed", "It was changed somewhere else, so your unsaved changes are gone.");
    }
    if let Some((title, text)) = news {
        ctx.notify(Tone::Ok, title, text);
    }
}

/// The user left the page and has come back: what was measured then is over.
/// The setup goes on where it was.
fn come_back(ctx: &mut PageCtx<'_>) {
    let last = std::mem::replace(&mut ctx.state.room.seen, ctx.now);
    if ctx.now - last > AWAY {
        // Seconds that ran down meanwhile fix nothing.
        (ctx.state.room.floor, ctx.state.room.countdown) = (None, None);
        ctx.state.room.importing = false;
        // The runtime forgets a page that isn't shown, so somebody in the
        // headset may have set the room up without a word about it here.
        if let Some(wizard) = &mut ctx.state.room.wizard {
            wizard.give_way();
        }
    }
}

/// What the runtime sees of the user.
fn seen(ctx: &PageCtx<'_>) -> Seen {
    let devices = &ctx.model.devices;
    let is = |class: DeviceClass| devices.iter().filter(move |d| d.connected && d.descriptor.class == class);
    Seen {
        headset: is(DeviceClass::HeadMountedDisplay).next().is_some(),
        head: head(ctx),
        controllers_on: is(DeviceClass::Controller).count(),
        controllers: is(DeviceClass::Controller).filter(|d| d.pose.result.is_valid()).count(),
        tracking: headset_tracking(devices),
    }
}

/// What counts for the setup on this page.
fn here(ctx: &PageCtx<'_>) -> Here {
    let boundary = ctx.config().map_or(Warning::Unknown, |config| {
        let boundary = config.boundary;
        Warning::new(boundary.enabled, boundary.headset, boundary.controllers, boundary.stays_away())
    });
    Here { place: SetupPlace::Pc, boundary, dashboard: ctx.model.live.dashboard, headset_lies: false }
}

/// Where the room is being set up, if that isn't on this page.
fn elsewhere(ctx: &PageCtx<'_>) -> Option<SetupPlace> {
    ctx.state.room.claim.elsewhere(ctx.model.room_status.set_up_by, ctx.now)
}

/// The button to go on here instead.
fn take_over(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if ui.add(Btn::secondary("Set it up here instead")).clicked() {
        steps::take_over(ctx);
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    if runtime_required(ui, ctx, "your room") {
        return;
    }
    let Some(saved) = ctx.model.room.clone() else {
        widgets::card(ui, |ui| {
            let msg = ctx.model.room_error.clone().unwrap_or_else(|| "Waiting for the runtime…".into());
            widgets::empty_state(ui, icons::BOUNDING_BOX, "Room setup unavailable", &msg);
        });
        return;
    };
    come_back(ctx);
    settle(ctx);
    if ctx.state.room.importing {
        // The runtime hears that the setup is over.
        let seen = seen(ctx);
        trace::update(ctx, &seen);
        from_steamvr(ui, ctx);
        return;
    }
    steps::keep(ctx, &saved);
    let mut room = ctx.state.room.draft.clone().unwrap_or(saved.clone());
    let before = room.clone();

    let seen = seen(ctx);
    trace::update(ctx, &seen);
    floor::update(ctx, &mut room);
    if ctx.state.room.wizard.is_some() {
        steps::show(ui, ctx, &seen, &mut room, height);
    } else {
        overview(ui, ctx, &saved, &mut room, height);
    }

    if room != before {
        if ctx.state.room.draft.is_none() {
            ctx.state.room.base = Some(saved);
        }
        ctx.state.room.draft = Some(room);
    }
}

/// Taking over the play area of SteamVR, instead of setting one up.
fn from_steamvr(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if ui.add(Btn::ghost("Play area").icon(icons::CARET_LEFT).small()).clicked() {
        ctx.state.room.importing = false;
    }
    ui.add_space(4.0);
    super::steamvr::boundary::card(ui, ctx);
}

/// The room that is there.
fn overview(ui: &mut Ui, ctx: &mut PageCtx<'_>, saved: &RoomSetup, room: &mut RoomSetup, height: f32) {
    // All of a new room is in view.
    if ctx.state.room.framed.as_ref() != Some(saved) {
        ctx.state.room.camera = Camera::around(Some(saved), ctx.state.room.camera.pitch > 1.3);
        ctx.state.room.framed = Some(saved.clone());
    }
    // Beside the cards it may be tall; above them they have to be seen too.
    let view_h = if ui.available_width() < 940.0 { 330.0 } else { (height - 40.0).clamp(420.0, 760.0) };
    two_columns(
        ui,
        0.62,
        &mut (&mut *ctx, &mut *room),
        |ui, (ctx, room)| view(ui, ctx, room, view_h),
        |ui, (ctx, room)| {
            summary_card(ui, ctx, room);
            if ctx.state.room.adjust {
                adjust::cards(ui, ctx, room);
            }
            super::boundary::card(ui, ctx);
        },
    );
}

/// The room with everything in it.
fn view(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &RoomSetup, height: f32) {
    widgets::card(ui, |ui| {
        let line = line_from_headset(ctx);
        let measured = ctx.state.room.floor.as_ref().and_then(|f| f.unsure.map(|lying| lying.device).or(f.only));
        let response =
            SpaceView { devices: &ctx.model.devices, room: Some(room), selected: measured, labels: true, interactive: true, trace: line.as_deref() }
                .show(ui, &mut ctx.state.room.camera, vec2(ui.available_width(), height - 36.0));
        // Clicking a controller or tracker picks it for floor calibration.
        if let Some(id) = response.clicked {
            let usable = |class: DeviceClass| matches!(class, DeviceClass::Controller | DeviceClass::GenericTracker);
            if ctx.model.devices.iter().any(|d| d.descriptor.id.0 == id && usable(d.descriptor.class)) {
                ctx.state.room.floor_device = Some(id);
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.add(Btn::ghost("Perspective").icon(icons::CUBE).small()).clicked() {
                ctx.state.room.camera = Camera::around(Some(room), false);
            }
            if ui.add(Btn::ghost("Top down").icon(icons::SQUARES_FOUR).small()).clicked() {
                ctx.state.room.camera = Camera::around(Some(room), true);
            }
        });
    });
}

/// What kind of play area it is, and the ways to change it.
fn summary_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let there = room.has_play_area();
    let itself = headset_tracking(&ctx.model.devices) == HeadsetTracking::Itself;
    widgets::card(ui, |ui| {
        let icon = if room.stationary_radius().is_some() { icons::PERSON_ARMS_SPREAD } else { icons::BOUNDING_BOX };
        widgets::card_header(ui, icon, "Your play area", Some(room.kind_name()), |_| {});
        ui.add_space(10.0);
        if let Some(place) = elsewhere(ctx) {
            let (title, text) = set_up_there(place);
            widgets::callout(ui, icons::HAND_POINTING, Tone::Info, &format!("{title}. {text}"));
            ui.add_space(6.0);
            take_over(ui, ctx);
            return;
        }
        if there {
            ui.label(RichText::new(room.shape_text()).font(font::semibold(20.0)).color(p.text_strong));
            if room.floor_height.is_none() {
                widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, "The floor was never measured. Set it up again, or measure it below.");
            }
        } else if itself {
            small_note(ui, "Your headset has a floor and a boundary of its own, so nothing has to be set up here.");
        } else {
            small_note(ui, "Games don't know where your floor is and how much room you have.");
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add(Btn::primary(if there { "Set up again" } else { "Set up" }).icon(icons::FOOTPRINTS)).clicked() {
                steps::start(ctx, false);
            }
            let help = "The floor stays as it is";
            if room.floor_height.is_some() && ui.add(Btn::secondary("Only the boundary")).on_hover_text(help).clicked() {
                steps::start(ctx, true);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let open = &mut ctx.state.room.adjust;
            let icon = if *open { icons::CARET_UP } else { icons::CARET_DOWN };
            let help = "Move, turn or resize it, measure only the floor, or calibrate with the headset";
            if ui.add(Btn::ghost("Adjust").icon(icon).small()).on_hover_text(help).clicked() {
                *open = !*open;
            }
            import_button(ui, ctx);
        });
    });
}

/// The way to the play area that SteamVR has.
fn import_button(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let help = "Use the play area and boundary you set up in SteamVR";
    if ui.add(Btn::ghost("Import from SteamVR").icon(icons::DOWNLOAD_SIMPLE).small()).on_hover_text(help).clicked() {
        steps::stop(ctx);
        ctx.state.room.importing = true;
    }
}

/// The line that somebody draws in the headset at the moment.
fn line_from_headset(ctx: &PageCtx<'_>) -> Option<Vec<Vec2>> {
    let (line, _, at) = ctx.model.room_line.as_ref()?;
    // It is sent again every few seconds while it is there.
    (at.elapsed().as_secs() < 10).then(|| line.clone())
}

/// The headset's place and heading, while it is tracked.
fn head(ctx: &PageCtx<'_>) -> Option<(Vec3, f32)> {
    let head = ctx.model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.pose.result.is_valid());
    head.map(|head| (head.pose.position, heading_of(&head.pose)))
}

/// Something in smaller letters.
fn small_note(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim));
}
