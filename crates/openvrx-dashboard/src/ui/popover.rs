//! Menus above the bar and beside the rail.

use egui::{pos2, vec2, Align2, Id, Rect, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, legible, mix, palette, Tone};
use openvrx_brand::{icons, styled};

use super::room::configure;
use super::header::{battery_color, battery_icon};
use super::rows;
use super::widgets::{self, line, touch, Span, Weight, BODY, SMALL};
use super::{begin, mark, whole, POPOVER_PLACE};
use crate::placement::POPOVER;
use crate::state::{Action, Direction, Endpoint, Page, Popover, Role, SoundChange, State};

/// Loudness.
const LOUDNESS: Span = Span::new(0.0, 1.0, 0.02);

/// The menu that is open.  It stands on the lower edge of its panel and is
/// as high as it needs to be.
pub fn popover(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    let Some(popover) = state.popover else { return };
    whole(ctx, |ui| {
        let p = palette();
        let id = Id::new(("popover height", popover));
        let height = ctx.data(|d| d.get_temp::<f32>(id)).unwrap_or(POPOVER.y).clamp(60.0, POPOVER.y);
        let rect = Rect::from_min_max(pos2(0.0, POPOVER.y - height), POPOVER.to_pos2()).shrink(1.0);
        let s = styled::of(Element::DashPopover);
        let edge = egui::Stroke::new(s.border_width(1.5), s.border(p.stroke_hi));
        ui.painter().rect(rect, s.corner(8), s.fill(p.bg0), edge, egui::StrokeKind::Inside);
        mark(ctx, POPOVER_PLACE, rect, false);
        let inside = Rect::from_min_max(rect.min + vec2(14.0, 14.0), pos2(rect.right() - 14.0, POPOVER.y));
        let mut content = ui.new_child(egui::UiBuilder::new().max_rect(inside).id_salt(popover));
        match popover {
            Popover::Menu => menu(&mut content, state, act),
            Popover::Sure => sure(&mut content, state, act),
            Popover::Quick => quick(&mut content, state, act),
            Popover::Pages => pages(&mut content, state, act),
        }
        let used = (content.cursor().min.y - inside.top() + 30.0).min(POPOVER.y);
        if (used - height).abs() > 0.5 {
            // It was never this high before: draw it again at once.
            ctx.data_mut(|d| d.insert_temp(id, used));
            ctx.request_discard("the menu's height");
        }
    });
}

/// One line of a menu.  Returns whether it was clicked.
fn item(ui: &mut Ui, name: &str, glyph: &str, text: &str, detail: &str, tone: Tone) -> bool {
    let p = palette();
    ui.spacing_mut().item_spacing.y = 0.0;
    let height = if detail.is_empty() { 48.0 } else { 58.0 };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let touch = touch(ui, rect, name, true);
    let back = mix(styled::of(Element::DashPopover).fill(p.bg0), widgets::control(), touch.hover);
    if touch.hover > 0.0 {
        widgets::face(ui, touch.rect, 4, back, touch.hover);
    }
    let ink = if tone == Tone::Neutral { p.text_strong } else { legible(p.tone(tone), back) };
    widgets::icon(ui, pos2(rect.left() + 24.0, rect.center().y), glyph, 22.0, ink);
    let x = rect.left() + 48.0;
    let width = rect.width() - 60.0;
    if detail.is_empty() {
        line(ui, pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font::semibold(BODY), ink, width);
    } else {
        line(ui, pos2(x, rect.center().y - 10.0), Align2::LEFT_CENTER, text, font::semibold(BODY), ink, width);
        line(ui, pos2(x, rect.center().y + 11.0), Align2::LEFT_CENTER, detail, font::regular(SMALL), p.text_dim, width);
    }
    touch.clicked
}

/// Whether the user really wants to end the runtime.
fn sure(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let p = palette();
    ui.spacing_mut().item_spacing.y = 0.0;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 62.0));
    line(ui, rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, "Close OpenVRX?", font::semibold(17.0), p.text_strong, rect.width());
    let detail = if state.running().is_some() { "What is running in VR ends too." } else { "The headset goes dark." };
    line(ui, rect.left_top() + vec2(6.0, 31.0), Align2::LEFT_TOP, detail, font::regular(14.0), p.text_dim, rect.width());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 44.0));
    let half = (rect.width() - 10.0) / 2.0;
    let left = Rect::from_min_size(rect.min, vec2(half, 44.0));
    if widgets::button(ui, left, "stay", Weight::Plain, "", "Stay", true) {
        act.push(Action::SwitchMenu(Popover::Menu));
    }
    if widgets::button(ui, left.translate(vec2(half + 10.0, 0.0)), "shutdown-yes", Weight::Danger, "", "Close", true) {
        act.extend([Action::Shutdown, Action::CloseMenu]);
    }
}

fn menu(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    if let Some(running) = state.running() {
        if item(ui, "menu-resume", icons::PLAY, "Resume", running.name(), Tone::Neutral) {
            act.push(Action::Close);
        }
        if item(ui, "menu-quit", icons::X, "Quit", running.name(), Tone::Neutral) {
            act.extend([Action::Quit(running.session.session), Action::CloseMenu]);
        }
    } else if item(ui, "menu-close", icons::EYE_SLASH, "Close the dashboard", "", Tone::Neutral) {
        act.push(Action::Close);
    }
    if item(ui, "shutdown", icons::POWER, "Close OpenVRX", "", Tone::Bad) {
        act.push(Action::SwitchMenu(Popover::Sure));
    }
}

/// Loudness of a loudspeaker or microphone, with a button that mutes it.
fn loudness(ui: &mut Ui, endpoint: Option<&Endpoint>, direction: Direction, act: &mut Vec<Action>) {
    let p = palette();
    let (name, title) = match direction {
        Direction::Output => ("output", "Sound"),
        Direction::Input => ("input", "Microphone"),
    };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), if endpoint.is_some() { 84.0 } else { 46.0 }));
    let Some(endpoint) = endpoint else {
        let missing = if direction == Direction::Output { "Windows has no sound output" } else { "Windows has no microphone" };
        line(ui, pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, missing, font::regular(14.0), p.text_dim, rect.width() - 28.0);
        return;
    };
    let value = if endpoint.muted { "Muted".to_owned() } else { format!("{:.0} %", endpoint.level * 100.0) };
    let top = rect.top() + 18.0;
    let number = line(ui, pos2(rect.right() - 14.0, top), Align2::RIGHT_CENTER, &value, font::semibold(14.0), p.text_strong, 70.0);
    let named = line(ui, pos2(rect.left() + 14.0, top), Align2::LEFT_CENTER, title, font::semibold(BODY), p.text_strong, 100.0);
    let width = number.left() - named.right() - 18.0;
    if endpoint.name != title {
        line(ui, pos2(named.right() + 9.0, top + 0.5), Align2::LEFT_CENTER, &endpoint.name, font::regular(SMALL), p.text_dim, width);
    }
    let y = rect.top() + 54.0;
    let mute = Rect::from_center_size(pos2(rect.left() + 32.0, y), egui::Vec2::splat(38.0));
    let glyph = match (direction, endpoint.muted) {
        (Direction::Output, false) => icons::SPEAKER_HIGH,
        (Direction::Output, true) => icons::SPEAKER_X,
        (Direction::Input, false) => icons::MICROPHONE,
        (Direction::Input, true) => icons::MICROPHONE_SLASH,
    };
    if widgets::icon_button(ui, mute, &format!("{name}-mute"), glyph, endpoint.muted, true) {
        act.push(Action::Sound(SoundChange::Mute(direction, !endpoint.muted)));
    }
    let track = Rect::from_min_max(pos2(mute.right() + 10.0, y - 20.0), pos2(rect.right() - 12.0, y + 20.0));
    if let Some(level) = widgets::slider(ui, track, name, endpoint.level, LOUDNESS, true) {
        act.push(Action::Sound(SoundChange::Level(direction, level)));
    }
}

/// The batteries of everything that has one and is switched on.
fn batteries(ui: &mut Ui, state: &State) {
    let p = palette();
    let mut devices: Vec<_> = state.devices.iter().filter(|d| d.connected).filter_map(|d| Some((d, d.battery?))).collect();
    devices.sort_by_key(|(device, _)| device.role);
    // More than these make the menu too high; the devices' page has all.
    let fits = 4;
    let of_role = |role: Role| devices.iter().filter(|(d, _)| d.role == role).count();
    let rows: Vec<_> = devices.iter().take(fits).collect();
    if rows.is_empty() {
        return;
    }
    rows::narrow_group(ui, "", |ui, _| {
        ui.add_space(6.0);
        for (device, level) in rows {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 27.0));
            let y = rect.center().y;
            // Two of the same kind are told apart by their model.
            let name = if of_role(device.role) > 1 { &device.model } else { device.role.name() };
            line(ui, pos2(rect.left() + 14.0, y), Align2::LEFT_CENTER, name, font::regular(14.0), p.text, rect.width() - 120.0);
            let color = battery_color(device);
            let number = format!("{:.0} %", level * 100.0);
            line(ui, pos2(rect.right() - 14.0, y), Align2::RIGHT_CENTER, &number, font::semibold(14.0), p.text_strong, 60.0);
            widgets::icon(ui, pos2(rect.right() - 74.0, y), battery_icon(device), 22.0, color);
        }
        ui.add_space(6.0);
    });
    ui.add_space(-6.0);
}

fn quick(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    batteries(ui, state);
    rows::narrow_group(ui, "", |ui, _| {
        loudness(ui, state.sound.output.as_ref(), Direction::Output, act);
        let (_, gap) = ui.allocate_space(vec2(ui.available_width(), 1.0));
        ui.painter().hline(gap.left() + 14.0..=gap.right() - 14.0, gap.top(), egui::Stroke::new(1.0, palette().stroke));
        loudness(ui, state.sound.input.as_ref(), Direction::Input, act);
    });
    ui.add_space(-6.0);
    let config = &state.config;
    rows::narrow_group(ui, "", |ui, rows| {
        if let Some(on) = rows.toggle(ui, "quick-boundary", "Show the boundary", "", config.boundary.enabled) {
            act.push(configure("boundary.enabled", on, |c, v| c.boundary.show(v)));
        }
        let bright = config.environment.brightness;
        let text = super::playing::percent(bright);
        if let Some(value) = rows.slider(ui, "quick-bright", "Brightness of the surroundings", "", bright, super::settings::BRIGHTNESS, &text) {
            act.push(configure("brightness", value, |c, v| c.environment.brightness = v));
        }
    });
    ui.add_space(-18.0);
}

/// What the main panel can show besides the dashboard's own pages.
fn pages(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    // As high as they need, and scrolled when that is higher than the menu.
    egui::ScrollArea::vertical().max_height(POPOVER.y - 44.0).auto_shrink([false, true]).show(ui, |ui| list_pages(ui, state, act));
}

fn list_pages(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    // What runs has its place on the bar, unless the user doesn't want it
    // there.
    let running = state.running();
    let leaving = state.leaving();
    let game = running.as_ref().map(|r| (r.name(), "Running")).or(leaving.map(|l| (l.name, "Closing")));
    if let Some((name, words)) = game.filter(|_| !state.config.dashboard.layout.game) {
        let tone = if state.page == Page::Playing { Tone::Accent } else { Tone::Neutral };
        if item(ui, "running", icons::GAME_CONTROLLER, name, words, tone) {
            act.extend([Action::Show(Page::Playing), Action::CloseMenu]);
        }
    }
    let monitors = &state.desktop.monitors;
    for (index, monitor) in monitors.iter().enumerate() {
        let on = state.page == Page::Desktop && state.desktop.selected == index;
        let [width, height] = monitor.size();
        let title = if monitors.len() > 1 { format!("Desktop {}", index + 1) } else { "Desktop".to_owned() };
        let detail = format!("{width} × {height}{}", if monitor.primary && monitors.len() > 1 { " · main" } else { "" });
        let tone = if on { Tone::Accent } else { Tone::Neutral };
        if item(ui, &format!("monitor:{index}"), icons::MONITOR, &title, &detail, tone) {
            act.extend(super::bar::show_monitor(state, index));
            act.push(Action::CloseMenu);
        }
    }
    for page in state.others.iter().filter(|p| !p.options.unlisted) {
        let on = state.page == Page::Other(page.overlay);
        let tone = if on { Tone::Accent } else { Tone::Neutral };
        if item(ui, &format!("other:{}", page.overlay), icons::APP_WINDOW, &page.name, "", tone) {
            act.extend([Action::Show(Page::Other(page.overlay)), Action::CloseMenu]);
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Modifiers, PointerButton, ViewportId};

    use super::*;

    #[test]
    fn the_quick_switch_brings_back_a_boundary_that_nothing_made_appear() {
        let ctx = egui::Context::default();
        crate::ui::prepare(&ctx, &openvrx_brand::look::Appearance::default(), true);
        let mut time = 1.0;
        let mut frame = |state: &State, events: Vec<Event>| {
            time += 0.1;
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), POPOVER.to_pos2()));
            let mut act = Vec::new();
            let _ = ctx.run(egui::RawInput { screen_rect, time: Some(time), events, ..Default::default() }, |ctx| popover(ctx, state, &mut act));
            act
        };
        let mut state = State { popover: Some(Popover::Quick), ..State::default() };
        (state.config.boundary.headset, state.config.boundary.controllers) = (false, false);
        for on in [false, true] {
            (0..8).for_each(|_| drop(frame(&state, Vec::new())));
            let pos = crate::ui::marks(&ctx, ViewportId::ROOT).places["quick-boundary"].center();
            let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let mut asked = Vec::new();
            for event in [Event::PointerMoved(pos), press(true), press(false), Event::PointerGone] {
                asked.extend(frame(&state, vec![event]));
            }
            for action in asked {
                if let Action::Configure(edit) = action {
                    edit.apply(&mut state.config);
                }
            }
            assert_eq!((state.config.boundary.enabled, state.config.boundary.appears()), (on, on));
        }
    }
}
