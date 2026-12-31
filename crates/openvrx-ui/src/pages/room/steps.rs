//! Setting up the play area step by step.  Which page it is and what it
//! says comes from [`Wizard`], as in the headset; this puts it on the
//! screen.

use egui::{vec2, Align, Layout, Rect, RichText, Sense, Ui, UiBuilder};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, mix, palette, with_alpha, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{metrics, motion};
use openvrx_room_setup::picture::{paint_kind, Heights, Map};
use openvrx_room_setup::{
    needs_setup, set_up_there, CalibrationQuality, Countdown, HeadsetTracking, Here, Method, RoomSetup, Seen, SpaceKind, Stage, Warning, Wizard,
    HEADSET_ON_FLOOR_M, SIDES_M, STATIONARY_RADII_M,
};

use super::floor::{self, Purpose};
use super::{elsewhere, head, here, save_now, small_note, trace, ANSWER};
use crate::pages::PageCtx;

/// Height of the row with "Back" and "Next".
const FOOTER: f32 = 58.0;
/// From here on the picture is beside the text, and below it otherwise.
const WIDE: f32 = 640.0;
/// How long somebody has to get to their spot, in seconds.
const WALK: f64 = 5.0;

/// Begin.  `only_edge`: the floor stays as it is.
pub fn start(ctx: &mut PageCtx<'_>, only_edge: bool) {
    let Some(saved) = &ctx.model.room else { return };
    let wizard = if only_edge { Wizard::edge_again(saved) } else { Wizard::new(saved) };
    let wizard = wizard.in_space(ctx.model.room_status.space.as_deref());
    let state = &mut ctx.state.room;
    (state.wizard, state.floor, state.floor_problem, state.countdown) = (Some(wizard), None, None, None);
}

/// Go on here with what somebody has begun in the headset.
pub fn take_over(ctx: &mut PageCtx<'_>) {
    ctx.state.room.claim.take_over(ctx.now);
    if ctx.state.room.wizard.as_ref().is_none_or(|wizard| wizard.stage() == Stage::Done) {
        start(ctx, false);
    }
}

/// Give it up, or close it when it is done.
pub fn stop(ctx: &mut PageCtx<'_>) {
    let state = &mut ctx.state.room;
    (state.wizard, state.floor, state.floor_problem, state.countdown) = (None, None, None, None);
    trace::stop(ctx);
}

/// Begin by itself while there is no play area, and give up when the room
/// has become another one.
pub fn keep(ctx: &mut PageCtx<'_>, saved: &RoomSetup) {
    let status = &ctx.model.room_status;
    let theirs = elsewhere(ctx).is_some();
    let state = &mut ctx.state.room;
    let going = state.wizard.as_mut().filter(|wizard| wizard.stage() != Stage::Done);
    // Whether something was under way in one that has to go.
    let lost = going.and_then(|wizard| {
        let fits = state.claim.fits(wizard, saved, status.space.as_deref(), status.set_up_by, ctx.now);
        (!fits).then(|| wizard.is_under_way())
    });
    match lost {
        Some(lost) => {
            stop(ctx);
            if lost {
                ctx.notify(
                    Tone::Info,
                    "The room has changed",
                    "It was set up somewhere else, or belongs to other base stations. Begin again if you still want to.",
                );
            }
        }
        None if ctx.state.room.wizard.is_none() && needs_setup(Some(saved)) && !ctx.state.room.adjust && !theirs => start(ctx, false),
        _ => {}
    }
}

/// Show the page.
pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen, room: &mut RoomSetup, height: f32) {
    if let Some(place) = elsewhere(ctx) {
        let (title, text) = set_up_there(place);
        ctx.state.room.countdown = None;
        widgets::card(ui, |ui| {
            widgets::empty_state(ui, icons::VIRTUAL_REALITY, title, text);
            ui.vertical_centered(|ui| super::take_over(ui, ctx));
        });
        return;
    }
    count_down(ui, ctx, seen);
    let here = here(ctx);
    let Some(wizard) = &ctx.state.room.wizard else { return };
    let stage = wizard.stage();
    let top = ui.cursor().min.y;
    progress(ui, stage);
    ui.add_space(10.0);
    let p = palette();
    ui.label(RichText::new(wizard.title()).font(font::semibold(24.0)).color(p.text_strong));
    if let Some(lead) = wizard.lead(seen, &here) {
        ui.add(egui::Label::new(RichText::new(lead).font(font::regular(14.5)).color(p.text)).wrap());
    }
    ui.add_space(14.0);

    let width = ui.available_width();
    let left_over = (height - (ui.cursor().min.y - top) - FOOTER - 18.0).max(240.0);
    match stage {
        Stage::Space => kinds(ui, ctx, left_over.min(360.0)),
        _ if width >= WIDE => {
            let gap = 24.0;
            let place = ui.cursor().min;
            let column = (width - gap) * 0.5;
            let mut left = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(place, vec2(column, left_over))));
            content(&mut left, ctx, seen, room);
            let used = left.min_rect().height().max(left_over);
            let picture = Rect::from_min_size(place + vec2(column + gap, 0.0), vec2(column, left_over));
            paint(ui, ctx, picture);
            ui.allocate_space(vec2(width, used));
        }
        _ => {
            content(ui, ctx, seen, room);
            ui.add_space(12.0);
            let (_, picture) = ui.allocate_space(vec2(width, 260.0));
            paint(ui, ctx, picture);
        }
    }
    // The buttons are at the bottom, wherever the page ends.
    let missing = height - (ui.cursor().min.y - top) - FOOTER;
    ui.add_space(missing.max(8.0));
    footer(ui, ctx, seen, room);
}

/// Fix the spot, or turn the front, once the user had the time to get
/// there.
fn count_down(ui: &Ui, ctx: &mut PageCtx<'_>, seen: &Seen) {
    let state = &mut ctx.state.room;
    let (Some((page, countdown)), Some(wizard)) = (state.countdown, &mut state.wizard) else { return };
    // On another page it would do something else than it was started for.
    let waits = page == wizard.stage() && (page == Stage::Check || (wizard.is_around_user() && !wizard.is_fixed()));
    if !waits {
        state.countdown = None;
    } else if countdown.left(ctx.now).is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    } else {
        state.countdown = None;
        let done = match seen.head {
            Some((_, yaw)) if wizard.stage() == Stage::Check => {
                wizard.turn_front(yaw);
                true
            }
            _ => wizard.fix(),
        };
        if !done {
            ctx.notify(Tone::Warn, "Nothing was fixed", "The headset wasn't tracked when the time was over. Try again.");
        }
    }
}

/// The button that starts the countdown, or how much is left of it.
fn in_five_seconds(ui: &mut Ui, ctx: &mut PageCtx<'_>, start: &str) {
    let now = ctx.now;
    let Some(page) = ctx.state.room.wizard.as_ref().map(Wizard::stage) else { return };
    let countdown = &mut ctx.state.room.countdown;
    let Some(left) = countdown.and_then(|(_, countdown)| countdown.left(now)) else {
        if ui.add(Btn::secondary(start).icon(icons::TIMER).small()).clicked() {
            *countdown = Some((page, Countdown::new(WALK, now)));
        }
        return;
    };
    ui.label(RichText::new(format!("{left}")).font(font::semibold(22.0)).color(palette().accent));
    if ui.add(Btn::ghost("Stop").small()).clicked() {
        *countdown = None;
    }
}

/// How far it is.
fn progress(ui: &mut Ui, stage: Stage) {
    let p = palette();
    let done = stage.number().unwrap_or(Stage::COUNT + 1);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for number in 1..=Stage::COUNT {
            let (_, bar) = ui.allocate_space(vec2(30.0, 5.0));
            let color = if number <= done { p.accent } else { p.stroke_hi };
            ui.painter().rect_filled(bar, metrics::corner(2), color);
        }
        ui.add_space(8.0);
        let text = stage.number().map_or_else(|| "Done".to_owned(), |number| format!("Step {number} of {}", Stage::COUNT));
        ui.label(RichText::new(text).font(font::semibold(13.0)).color(p.text_dim));
    });
}

/// "Back" and "Next", always at the same place.
fn footer(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen, room: &RoomSetup) {
    let p = palette();
    let Some(wizard) = &ctx.state.room.wizard else { return };
    let stage = wizard.stage();
    let obstacle = wizard.obstacle(seen);
    let first = needs_setup(ctx.model.room.as_ref());
    let y = ui.cursor().min.y + 4.0;
    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, p.stroke));
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        match stage {
            Stage::Done => {}
            // Nothing was begun: there is only the window to close.
            Stage::Welcome if first => {
                if ui.add(Btn::ghost("Adjust by hand")).on_hover_text("Everything on one page, without steps").clicked() {
                    ctx.state.room.adjust = true;
                    stop(ctx);
                }
            }
            _ => {
                if ui.add(Btn::ghost("Cancel")).on_hover_text("Your play area stays as it was").clicked() {
                    stop(ctx);
                }
            }
        }
        if stage == Stage::Welcome {
            super::import_button(ui, ctx);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let next = |text| Btn::primary(text).min_width(120.0);
            match stage {
                Stage::Done => {
                    if ui.add(next("Done")).clicked() {
                        stop(ctx);
                    }
                    return;
                }
                Stage::Check => {
                    if ui.add(next("Save").icon(icons::CHECK)).clicked() {
                        // What isn't about the space stays as it was changed
                        // by hand.
                        if let Some(done) = ctx.state.room.wizard.as_mut().and_then(|wizard| wizard.finish(room)) {
                            save_now(ctx, &done);
                        }
                    }
                }
                _ => {
                    if ui.add_enabled(obstacle.is_none(), next("Next")).clicked() {
                        if let Some(wizard) = &mut ctx.state.room.wizard {
                            wizard.next(seen);
                        }
                    }
                }
            }
            if stage != Stage::Welcome && ui.add(Btn::secondary("Back").min_width(100.0)).clicked() {
                if let Some(wizard) = &mut ctx.state.room.wizard {
                    wizard.back();
                }
            }
            if let Some(obstacle) = obstacle {
                ui.add_space(6.0);
                ui.label(RichText::new(obstacle).font(font::regular(13.0)).color(p.text_dim));
            }
        });
    });
}

/// The picture beside the text.
fn paint(ui: &Ui, ctx: &PageCtx<'_>, rect: Rect) {
    let Some(wizard) = &ctx.state.room.wizard else { return };
    let tracked = |controller: bool| {
        let class = openvrx_core::device::DeviceClass::Controller;
        ctx.model.devices.iter().filter(move |d| controller && d.connected && d.descriptor.class == class && d.pose.result.is_valid())
    };
    if wizard.stage() == Stage::Floor {
        let hands = tracked(true).map(|d| d.pose.position.y).collect();
        Heights { floor: wizard.floor(), head: head(ctx).map(|(place, _)| place.y), hands, part: None }.paint(ui.painter(), rect, 13.0);
        return;
    }
    let from_above = |v: glam::Vec3| glam::Vec2::new(v.x, v.z);
    let map = Map {
        user: head(ctx).map(|(place, yaw)| (from_above(place), yaw)),
        hands: tracked(wizard.stage() <= Stage::Area).map(|d| from_above(d.pose.position)).collect(),
        ..Map::of_wizard(wizard, ctx.state.room.trace.pointed())
    };
    map.paint(ui.painter(), rect, 13.0);
}

fn content(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen, room: &mut RoomSetup) {
    let Some(wizard) = &ctx.state.room.wizard else { return };
    match wizard.stage() {
        Stage::Welcome => needs(ui, wizard, seen, &here(ctx)),
        Stage::Floor => floor_page(ui, ctx, seen, room),
        Stage::Area if wizard.kind() == Some(SpaceKind::Stationary) => spot(ui, ctx, seen),
        Stage::Area => edge(ui, ctx, seen),
        Stage::Check => check(ui, ctx, seen),
        Stage::Done => done(ui, ctx),
        Stage::Space => {}
    }
}

/// What is needed, and whether it is there.
fn needs(ui: &mut Ui, wizard: &Wizard, seen: &Seen, here: &Here) {
    let p = palette();
    for need in wizard.needs(seen, here) {
        let (icon, color) = match (need.ready, need.optional) {
            (true, _) => (icons::CHECK_CIRCLE, p.ok),
            (false, true) => (icons::CIRCLE_DASHED, p.text_dim),
            (false, false) => (icons::WARNING_CIRCLE, p.warn),
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(icon).font(font::icon(24.0)).color(color));
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(need.name).font(font::semibold(15.0)).color(p.text_strong));
                ui.add(egui::Label::new(RichText::new(&need.text).color(p.text_dim)).wrap());
            });
        });
        ui.add_space(12.0);
    }
    if seen.tracking != HeadsetTracking::Itself {
        small_note(ui, "You can do this in the headset too: open the dashboard and pick Room.");
    }
}

/// The two kinds to pick from.
fn kinds(ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    let p = palette();
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    let gap = 16.0;
    let size = vec2((ui.available_width() - gap) / 2.0, height);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for kind in [SpaceKind::RoomScale, SpaceKind::Stationary] {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, wizard.kind() == Some(kind), kind.name()));
            if response.clicked() {
                wizard.choose(kind);
            }
            let on = motion::bool(ui.ctx(), response.id.with("on"), wizard.kind() == Some(kind), motion::FAST);
            let hover = motion::bool(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus(), motion::FAST);
            let edge = mix(mix(p.stroke, p.stroke_hi, hover), p.accent, on);
            let fill = mix(p.surface, p.accent, 0.03 * hover + 0.05 * on);
            ui.painter().rect(rect, metrics::corner(10), fill, egui::Stroke::new(1.0 + on, edge), egui::StrokeKind::Inside);
            let mut ui = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(20.0, 16.0))).layout(egui::Layout::top_down(egui::Align::Min)));
            let (_, picture) = ui.allocate_space(vec2(rect.width() - 40.0, (height - 172.0).max(80.0)));
            paint_kind(ui.painter(), picture, kind, on);
            ui.add_space(8.0);
            ui.label(RichText::new(kind.name()).font(font::semibold(18.0)).color(p.text_strong));
            ui.add(egui::Label::new(RichText::new(kind.text()).font(font::regular(14.0)).color(p.text)).wrap().selectable(false));
            ui.add(egui::Label::new(RichText::new(kind.room()).font(font::regular(13.0)).color(p.text_dim)).wrap().selectable(false));
            if on > 0.0 {
                let at = rect.right_top() + vec2(-26.0, 26.0);
                ui.painter().text(at, egui::Align2::CENTER_CENTER, icons::CHECK_CIRCLE, font::icon(26.0), with_alpha(p.accent, on));
            }
        }
    });
}

fn floor_page(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen, room: &mut RoomSetup) {
    let p = palette();
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    if wizard.floor().is_some() {
        widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, "The floor is set.");
        if let Some(text) = wizard.floor_text() {
            ui.label(RichText::new(text).font(font::regular(14.5)).color(p.text));
        }
        ui.add_space(6.0);
        small_note(ui, "Does it look wrong? Correct it by a little, or measure it again.");
        ui.horizontal_wrapped(|ui| {
            if ui.add(Btn::secondary("1 cm lower").icon(icons::MINUS).small()).clicked() {
                wizard.nudge_floor(-0.01);
            }
            if ui.add(Btn::secondary("1 cm higher").icon(icons::PLUS).small()).clicked() {
                wizard.nudge_floor(0.01);
            }
            if ui.add(Btn::ghost("Measure again").small()).clicked() {
                wizard.forget_floor();
            }
        });
        return;
    }
    let known = wizard.known_floor(seen).is_some();
    let trouble = wizard.trouble(seen);
    if let Some(problem) = ctx.state.room.floor_problem.clone() {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, &problem);
        if ui.add(Btn::secondary("Measure again").icon(icons::RULER)).clicked() {
            floor::measure(ctx, None, Purpose::Setup);
        }
    } else if ctx.state.room.floor.is_some() {
        floor::measuring(ui, ctx, room);
    } else if let Some(trouble) = trouble {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, trouble);
    } else {
        floor::measure(ctx, None, Purpose::Setup);
        ui.ctx().request_repaint();
    }
    ui.add_space(14.0);
    ui.label(RichText::new("Other ways").font(font::semibold(14.0)).color(p.text_strong));
    let height = head(ctx).map(|(place, _)| place.y - HEADSET_ON_FLOOR_M);
    let help = "Lay the headset itself on the floor first, then press this";
    let r = ui.add_enabled(height.is_some(), Btn::secondary("The headset lies on the floor").icon(icons::VIRTUAL_REALITY).small());
    if r.on_hover_text(help).on_disabled_hover_text("Needs a tracked headset.").clicked() {
        if let (Some(wizard), Some(height)) = (&mut ctx.state.room.wizard, height) {
            wizard.set_floor(height, CalibrationQuality::Rough);
        }
    }
    if known {
        let text =
            if ctx.model.room.as_ref().is_some_and(|r| r.floor_height.is_some()) { "Keep the floor as it is" } else { "Use the headset's own floor" };
        if ui.add(Btn::secondary(text).icon(icons::CHECK).small()).clicked() {
            if let Some(wizard) = &mut ctx.state.room.wizard {
                wizard.keep_floor(seen);
            }
        }
    }
}

/// Where a stationary boundary goes.
fn spot(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen) {
    let p = palette();
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    if let Some(trouble) = wizard.trouble(seen) {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, trouble);
        ui.add_space(6.0);
    }
    around(ui, ctx, seen);
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    ui.label(RichText::new("Size of the circle").font(font::semibold(14.0)).color(p.text_strong));
    let mut across = wizard.radius() * 2.0;
    let range = STATIONARY_RADII_M.start() * 2.0..=STATIONARY_RADII_M.end() * 2.0;
    if ui.add(widgets::slider(&mut across, range).suffix(" m").decimals(1).fill()).changed() {
        wizard.set_radius((across * 10.0).round() / 20.0);
    }
    small_note(ui, "Stretch out your arms: nothing should be in reach, and the circle should be a little larger.");
}

/// What to do where the area goes around the user, and whether it still
/// follows them.
fn around(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen) {
    let here = here(ctx);
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    let said = wizard.says(seen, &here).text;
    if let Some(ignored) = wizard.no_triggers(seen, &here) {
        widgets::callout(ui, icons::INFO, Tone::Info, ignored);
        ui.add_space(4.0);
    }
    if wizard.is_fixed() {
        widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, &said);
        ui.add_space(4.0);
        if ui.add(Btn::secondary("Follow the headset again").icon(icons::PERSON_ARMS_SPREAD).small()).clicked() {
            wizard.free();
        }
    } else {
        ui.add(egui::Label::new(RichText::new(said).font(font::regular(14.5)).color(palette().text)).wrap());
        ui.add_space(4.0);
        ui.horizontal(|ui| in_five_seconds(ui, ctx, "Fix in 5 seconds"));
    }
    ui.add_space(10.0);
}

/// The edge of a room-scale space.
fn edge(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen) {
    let (p, here) = (palette(), here(ctx));
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    let mut method = wizard.method();
    widgets::segmented(ui, "edge-method", &mut method, &Method::ALL.map(|method| (method, method.name())));
    if method != wizard.method() {
        wizard.use_method(method);
    }
    ui.add_space(8.0);
    let trouble = wizard.trouble(seen);
    if let Some(trouble) = trouble {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, trouble);
        ui.add_space(4.0);
    }
    if wizard.is_around_user() {
        around(ui, ctx, seen);
        sides(ui, ctx);
        return;
    }
    if let Some(ignored) = wizard.no_triggers(seen, &here) {
        widgets::callout(ui, icons::INFO, Tone::Info, ignored);
        ui.add_space(4.0);
    }
    let said = wizard.says(seen, &here);
    if said.wrong {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &said.text);
    } else {
        ui.add(egui::Label::new(RichText::new(&said.text).font(font::regular(14.5)).color(p.text)).wrap());
    }
    ui.add_space(8.0);
    let can_undo = wizard.can_undo();
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(can_undo, Btn::secondary("Undo").icon(icons::ARROW_COUNTER_CLOCKWISE).small()).clicked() {
            wizard.undo();
        }
        if ui.add_enabled(can_undo, Btn::ghost("Start again").small()).clicked() {
            wizard.clear();
        }
        if wizard.is_too_small() && ui.add(Btn::secondary("Use stationary instead").small()).clicked() {
            wizard.choose(SpaceKind::Stationary);
        }
    });
    if let Some(care) = wizard.care(&here) {
        ui.add_space(6.0);
        small_note(ui, care);
    }
}

/// Width and depth of an area whose size is picked.
fn sides(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    let mut size = wizard.size();
    for (name, side) in [("Width", &mut size.x), ("Depth", &mut size.y)] {
        ui.label(RichText::new(name).font(font::semibold(14.0)).color(palette().text_strong));
        ui.add(widgets::slider(side, SIDES_M).suffix(" m").decimals(1).fill());
    }
    wizard.set_size((size * 10.0).round() / 10.0);
}

/// What came out.
fn check(ui: &mut Ui, ctx: &mut PageCtx<'_>, seen: &Seen) {
    let (p, here) = (palette(), here(ctx));
    let Some(wizard) = &mut ctx.state.room.wizard else { return };
    let row = |ui: &mut Ui, name: &str, value: &str| {
        ui.label(RichText::new(name).font(font::regular(13.0)).color(p.text_dim));
        ui.label(RichText::new(value).font(font::semibold(16.0)).color(p.text_strong));
        ui.add_space(8.0);
    };
    ui.spacing_mut().item_spacing.y = 3.0;
    row(ui, "Kind", wizard.kind().map_or("", SpaceKind::name));
    for (name, size) in wizard.sizes() {
        row(ui, name, &size);
    }
    if let Some(floor) = wizard.floor_text() {
        row(ui, "Floor", &floor);
    }
    if let Some(remark) = wizard.remark() {
        widgets::callout(ui, icons::INFO, Tone::Info, &remark);
        ui.add_space(8.0);
    }
    small_note(ui, wizard.front_help(seen, &here));
    ui.add_space(4.0);
    let r = ui.add_enabled(seen.head.is_some(), Btn::secondary("Front where the headset looks").icon(icons::NAVIGATION_ARROW).small());
    if r.on_disabled_hover_text("Needs a tracked headset.").clicked() {
        if let Some((_, yaw)) = seen.head {
            wizard.turn_front(yaw);
        }
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| in_five_seconds(ui, ctx, "Turn it in 5 seconds"));
}

/// It is saved, or it couldn't be.
fn done(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let state = &ctx.state.room;
    if state.sent_room.is_some() {
        if ctx.now - state.sent < ANSWER {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 20.0);
                ui.label(RichText::new("Saving…").color(p.text));
            });
            return;
        }
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, "The runtime hasn't saved it yet. Nothing is lost: try again.");
        ui.add_space(6.0);
        if ui.add(Btn::secondary("Save again")).clicked() {
            if let Some(room) = state.sent_room.clone() {
                save_now(ctx, &room);
            }
        }
        return;
    }
    let Some(room) = &ctx.model.room else { return };
    ui.label(RichText::new(room.kind_name()).font(font::semibold(16.0)).color(p.text_strong));
    ui.label(RichText::new(room.shape_text()).font(font::regular(14.5)).color(p.text));
    ui.add_space(8.0);
    if let Some(mut config) = ctx.config().filter(|_| here(ctx).boundary == Warning::Off) {
        if ui.add(Btn::secondary("Switch the boundary on").icon(icons::BOUNDING_BOX)).clicked() {
            config.boundary.switch_on();
            ctx.set_config(config);
        }
        ui.add_space(8.0);
    }
    small_note(ui, "How the boundary looks and when it appears can be set in Room setup. In the headset it is under Settings, Boundary.");
}
