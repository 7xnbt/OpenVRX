//! Setting up a play area step by step.  Which page it is and what it says
//! comes from [`Wizard`], as on the PC; this puts it on the panel.

use egui::epaint::StrokeKind;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Stroke, Ui};
use openvrx_brand::theme::{font, mix, palette};
use openvrx_brand::{icons, metrics, motion};
use openvrx_room_setup::picture::{paint_kind, Heights, Map};
use openvrx_room_setup::{needs_setup, HeadsetFloor, Method, SpaceKind, Stage, Warning, Wizard, SIDES_M, STATIONARY_RADII_M};

use super::{user, MARGIN};
use crate::placement::PANEL;
use crate::state::{Action, Floor, Page, SetupStep, State};
use crate::ui::widgets::{self, Span, Weight, BODY, BUTTON, SMALL};
use crate::ui::HEADER;

/// Text under the heading of a page.
const READ: f32 = 16.0;

/// A column that is filled from the top.
struct Column<'a> {
    ui: &'a Ui,
    rect: Rect,
    y: f32,
}

impl Column<'_> {
    /// The next place of this height, over the whole width.
    fn next(&mut self, height: f32) -> Rect {
        let place = Rect::from_min_size(pos2(self.rect.left(), self.y), vec2(self.rect.width(), height));
        self.y += height;
        place
    }

    /// Write something, in up to `rows` lines.
    fn write(&mut self, text: &str, font: FontId, color: Color32, rows: usize) {
        let galley = widgets::lay_out(self.ui, text, font, color, self.rect.width(), rows);
        let place = self.next(galley.size().y);
        self.ui.painter().galley(place.min, galley, color);
    }

    /// Something that has to be seen, with an icon before it.
    fn tell(&mut self, icon: &str, ink: Color32, text: &str) {
        let p = palette();
        let galley = widgets::lay_out(self.ui, text, font::regular(BODY), p.text_strong, self.rect.width() - 58.0, 5);
        let place = self.next(galley.size().y + 22.0);
        self.ui.painter().rect_filled(place, metrics::corner(5), mix(p.surface, ink, 0.12));
        widgets::icon(self.ui, pos2(place.left() + 24.0, place.center().y), icon, 22.0, ink);
        self.ui.painter().galley(pos2(place.left() + 46.0, place.top() + 11.0), galley, p.text_strong);
        self.y += 14.0;
    }

    /// A button as wide as its text, at the left.
    fn button(&mut self, name: &str, weight: Weight, glyph: &str, text: &str, enabled: bool) -> bool {
        let width = widgets::button_width(self.ui, !glyph.is_empty(), text).min(self.rect.width());
        let place = self.next(BUTTON);
        self.y += 10.0;
        widgets::button(self.ui, Rect::from_min_size(place.min, vec2(width, BUTTON)), name, weight, glyph, text, enabled)
    }

    /// Buttons next to each other.  Returns which was clicked.
    fn buttons(&mut self, buttons: &[(&str, &str, bool)]) -> Option<usize> {
        let place = self.next(BUTTON);
        self.y += 10.0;
        let mut x = place.left();
        let mut clicked = None;
        for (index, (name, text, enabled)) in buttons.iter().enumerate() {
            let width = widgets::button_width(self.ui, false, text);
            let rect = Rect::from_min_size(pos2(x, place.top()), vec2(width, BUTTON));
            x += width + 10.0;
            if widgets::button(self.ui, rect, name, Weight::Plain, "", text, *enabled) {
                clicked = Some(index);
            }
        }
        clicked
    }

    /// A length to pick, with its name above it.
    fn length(&mut self, name: &str, title: &str, value: f32, span: Span) -> Option<f32> {
        let p = palette();
        let line = self.next(24.0);
        widgets::line(self.ui, line.left_center(), Align2::LEFT_CENTER, title, font::regular(BODY), p.text, line.width() - 90.0);
        widgets::line(self.ui, line.right_center(), Align2::RIGHT_CENTER, &format!("{value:.1} m"), font::semibold(BODY), p.text_strong, 90.0);
        let track = self.next(44.0);
        self.y += 8.0;
        widgets::slider(self.ui, track, name, value, span, true)
    }
}

/// Show the page.
pub fn steps(ui: &mut Ui, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let stage = wizard.stage();
    let footer = Rect::from_min_max(pos2(MARGIN, PANEL.y - 20.0 - BUTTON), pos2(PANEL.x - MARGIN, PANEL.y - 20.0));
    let page = Rect::from_min_max(pos2(MARGIN, HEADER + 18.0), pos2(PANEL.x - MARGIN, footer.top() - 18.0));
    let picture = Rect::from_min_max(pos2(page.right() - 390.0, page.top()), page.max);
    let left = if stage == Stage::Space { page } else { Rect::from_min_max(page.min, pos2(picture.left() - 28.0, page.bottom())) };

    let mut column = Column { ui, rect: left, y: left.top() };
    progress(&mut column, stage);
    column.write(wizard.title(), font::semibold(26.0), p.text_strong, 1);
    column.y += 4.0;
    // On these pages the words below say it, and change with what is done.
    let says_itself = stage == Stage::Area && wizard.kind() == Some(SpaceKind::RoomScale);
    match wizard.lead(&state.room.seen, &state.here()).filter(|_| !says_itself) {
        Some(lead) => {
            column.write(&lead, font::regular(READ), p.text, 5);
            column.y += 16.0;
        }
        None => column.y += 8.0,
    }
    match stage {
        Stage::Welcome => needs(&mut column, state, wizard),
        Stage::Space => kinds(&mut column, wizard, act),
        Stage::Floor => floor(&mut column, state, wizard, act),
        Stage::Area if says_itself => edge(&mut column, state, wizard, act),
        Stage::Area => spot(&mut column, state, wizard, act),
        Stage::Check => check(&mut column, state, wizard, act),
        Stage::Done => {
            let size = state.room.setup.as_ref().map(|room| format!("{}, {}", room.kind_name(), room.shape_text()));
            column.write(&size.unwrap_or_default(), font::semibold(BODY), p.text_strong, 2);
            column.y += 14.0;
            let off = state.here().boundary == Warning::Off;
            if off && column.button("boundary-on", Weight::Plain, icons::BOUNDING_BOX, "Switch the boundary on", true) {
                act.push(super::configure("boundary.enabled", true, |config, _| config.boundary.switch_on()));
            }
        }
    }
    match stage {
        Stage::Space => {}
        Stage::Floor => {
            let part = if let Floor::Measuring(part) = state.room.floor { Some(part) } else { None };
            let head = state.room.seen.head.map(|(place, _)| place.y);
            Heights { floor: wizard.floor(), head, hands: state.room.heights.clone(), part }.paint(ui.painter(), picture, SMALL);
        }
        _ => {
            let hands = if stage <= Stage::Area { state.room.hands.clone() } else { Vec::new() };
            Map { user: user(state), hands, ..Map::of_wizard(wizard, state.room.pointed) }.paint(ui.painter(), picture, SMALL);
        }
    }
    buttons(ui, footer, state, wizard, act);
}

/// How far it is.
fn progress(column: &mut Column<'_>, stage: Stage) {
    let p = palette();
    let place = column.next(20.0);
    let done = stage.number().unwrap_or(Stage::COUNT + 1);
    for number in 1..=Stage::COUNT {
        let bar = Rect::from_min_size(pos2(place.left() + (number - 1) as f32 * 38.0, place.center().y - 3.0), vec2(32.0, 6.0));
        let color = if number <= done { p.accent } else { p.stroke_hi };
        column.ui.painter().rect_filled(bar, metrics::corner(2), color);
    }
    let text = stage.number().map_or_else(|| "Done".to_owned(), |number| format!("Step {number} of {}", Stage::COUNT));
    let at = pos2(place.left() + Stage::COUNT as f32 * 38.0 + 8.0, place.center().y);
    widgets::line(column.ui, at, Align2::LEFT_CENTER, &text, font::semibold(SMALL + 1.0), p.text_dim, 120.0);
    column.y += 10.0;
}

/// "Back" and "Next", always at the same places.
fn buttons(ui: &Ui, rect: Rect, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let stage = wizard.stage();
    let first = needs_setup(state.room.setup.as_ref());
    let next = Rect::from_min_max(pos2(rect.right() - 150.0, rect.top()), rect.max);
    let back = Rect::from_min_size(pos2(next.left() - 130.0, rect.top()), vec2(120.0, rect.height()));
    let end = Rect::from_min_size(rect.min, vec2(120.0, rect.height()));
    let obstacle = wizard.obstacle(&state.room.seen);
    let (label, step) = match stage {
        Stage::Done => ("Done", SetupStep::End),
        Stage::Check => ("Save", SetupStep::Next),
        _ => ("Next", SetupStep::Next),
    };
    if widgets::button(ui, next, "setup-next", Weight::Main, "", label, obstacle.is_none()) {
        act.push(Action::SetUpRoom(step));
    }
    if !matches!(stage, Stage::Welcome | Stage::Done) && widgets::button(ui, back, "setup-back", Weight::Plain, "", "Back", true) {
        act.push(Action::SetUpRoom(SetupStep::Back));
    }
    if stage == Stage::Done {
        return;
    }
    if stage == Stage::Welcome && first {
        if widgets::button(ui, end, "room-later", Weight::Plain, "", "Not now", true) {
            act.push(Action::SetUpRoom(SetupStep::End));
            act.push(Action::Show(Page::Library));
        }
    } else if widgets::button(ui, end, "setup-cancel", Weight::Plain, "", "Cancel", true) {
        act.push(Action::SetUpRoom(SetupStep::End));
    }
    if let Some(obstacle) = obstacle {
        let right = if stage == Stage::Welcome { next.left() } else { back.left() } - 16.0;
        let at = pos2(right, rect.center().y);
        widgets::line(ui, at, Align2::RIGHT_CENTER, obstacle, font::regular(SMALL + 1.0), p.text_dim, right - end.right() - 16.0);
    }
}

/// What is needed, and whether it is there.
fn needs(column: &mut Column<'_>, state: &State, wizard: &Wizard) {
    let p = palette();
    for need in wizard.needs(&state.room.seen, &state.here()) {
        let (icon, color) = match (need.ready, need.optional) {
            (true, _) => (icons::CHECK_CIRCLE, p.ok),
            (false, true) => (icons::CIRCLE_DASHED, p.text_dim),
            (false, false) => (icons::WARNING_CIRCLE, p.warn),
        };
        let galley = widgets::lay_out(column.ui, &need.text, font::regular(SMALL + 1.0), p.text_dim, column.rect.width() - 50.0, 2);
        let place = column.next(galley.size().y + 38.0);
        widgets::icon(column.ui, pos2(place.left() + 17.0, place.top() + 20.0), icon, 30.0, color);
        let x = place.left() + 46.0;
        widgets::line(column.ui, pos2(x, place.top()), Align2::LEFT_TOP, need.name, font::semibold(READ), p.text_strong, place.width() - 50.0);
        column.ui.painter().galley(pos2(x, place.top() + 22.0), galley, p.text_dim);
    }
    column.y += 8.0;
    column.write(super::IMPORT, font::regular(SMALL + 1.0), p.text_dim, 2);
}

/// The two kinds to pick from.
fn kinds(column: &mut Column<'_>, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let place = Rect::from_min_max(pos2(column.rect.left(), column.y), column.rect.max);
    let gap = 18.0;
    let size = vec2((place.width() - gap) / 2.0, place.height());
    let ui = column.ui;
    for (index, kind) in [SpaceKind::RoomScale, SpaceKind::Stationary].into_iter().enumerate() {
        let name = ["kind-room", "kind-spot"][index];
        let rect = Rect::from_min_size(place.min + vec2(index as f32 * (size.x + gap), 0.0), size);
        let touch = widgets::touch(ui, rect, name, true);
        let chosen = wizard.kind() == Some(kind);
        let on = motion::bool(ui.ctx(), egui::Id::new((ui.ctx().viewport_id(), name, "on")), chosen, motion::FAST);
        let edge = mix(mix(p.stroke, p.stroke_hi, touch.hover), p.accent, on);
        let fill = mix(p.surface, p.accent, 0.05 * touch.hover + 0.06 * on);
        ui.painter().rect(touch.rect, metrics::corner(6), fill, Stroke::new(1.5 + 1.5 * on, edge), StrokeKind::Inside);
        let words = 78.0;
        let picture = Rect::from_min_max(touch.rect.min + vec2(20.0, 8.0), touch.rect.max - vec2(20.0, words + 14.0));
        paint_kind(ui.painter(), picture, kind, on);
        let (x, y, width) = (touch.rect.left() + 20.0, touch.rect.bottom() - words - 6.0, rect.width() - 40.0);
        widgets::line(ui, pos2(x, y), Align2::LEFT_TOP, kind.name(), font::semibold(20.0), p.text_strong, width);
        widgets::line(ui, pos2(x, y + 29.0), Align2::LEFT_TOP, kind.text(), font::regular(SMALL + 1.0), p.text, width);
        widgets::line(ui, pos2(x, y + 51.0), Align2::LEFT_TOP, kind.room(), font::regular(SMALL + 1.0), p.text_dim, width);
        if chosen {
            widgets::icon(ui, touch.rect.right_top() + vec2(-28.0, 28.0), icons::CHECK_CIRCLE, 30.0, p.accent);
        }
        if touch.clicked {
            act.push(Action::SetUpRoom(SetupStep::Choose(kind)));
        }
    }
}

fn floor(column: &mut Column<'_>, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let seen = &state.room.seen;
    if wizard.floor().is_some() {
        column.tell(icons::CHECK_CIRCLE, p.ok, &format!("The floor is measured. {}", wizard.floor_text().unwrap_or_default()));
        if seen.controllers > 0 {
            column.write("Touch the floor with a controller. If it isn't at the line in the picture, correct it.", font::regular(BODY), p.text_dim, 3);
        }
        column.y += 12.0;
        let step = match column.buttons(&[("floor-lower", "1 cm lower", true), ("floor-higher", "1 cm higher", true)]) {
            Some(0) => Some(SetupStep::MoveFloor(-0.01)),
            Some(_) => Some(SetupStep::MoveFloor(0.01)),
            None => None,
        };
        act.extend(step.map(Action::SetUpRoom));
        if column.button("again-floor", Weight::Plain, icons::RULER, "Measure again", true) {
            act.push(Action::SetUpRoom(SetupStep::FloorAgain));
        }
        return;
    }
    // Not beside a question that wants an answer.
    let mut with_headset = true;
    let known = wizard.known_floor(seen).is_some();
    let saved = state.room.setup.as_ref().is_some_and(|room| room.floor_height.is_some());
    let keep = if saved { "Keep the floor as it is" } else { "Use the headset's own floor" };
    let mut offers_known = known;
    match &state.room.floor {
        Floor::Unsure(lying) => {
            with_headset = false;
            column.tell(icons::QUESTION, p.warn, &lying.question());
            match column.buttons(&[("use-floor", "Yes, on the floor", true), ("again-floor", "No, measure again", true)]) {
                Some(0) => act.push(Action::ConfirmFloor),
                Some(_) => act.push(Action::SetUpRoom(SetupStep::FloorAgain)),
                None => {}
            }
        }
        Floor::Failed(reason) => {
            column.tell(icons::WARNING_CIRCLE, p.warn, reason);
            if seen.controllers > 0 && known {
                // The reason may be long: these share a row.
                offers_known = false;
                match column.buttons(&[("again-floor", "Measure again", true), ("keep-floor", keep, true)]) {
                    Some(0) => act.push(Action::SetUpRoom(SetupStep::FloorAgain)),
                    Some(_) => act.push(Action::SetUpRoom(SetupStep::KeepFloor)),
                    None => {}
                }
            } else if seen.controllers > 0 && column.button("again-floor", Weight::Main, icons::RULER, "Measure again", true) {
                act.push(Action::SetUpRoom(SetupStep::FloorAgain));
            }
        }
        Floor::UnsureHeadset(_, question) => {
            with_headset = false;
            column.tell(icons::QUESTION, p.warn, question);
            match column.buttons(&[("use-floor", "Yes, on the floor", true), ("headset-floor", "No, try again", true)]) {
                Some(0) => act.push(Action::ConfirmFloor),
                Some(_) => act.push(Action::SetUpRoom(SetupStep::HeadsetOnFloor)),
                None => {}
            }
        }
        laying @ (Floor::LayDown(_) | Floor::Lies) => {
            column.tell(icons::VIRTUAL_REALITY, p.accent, HeadsetFloor::HOW);
            let left = match laying {
                Floor::LayDown(1) => "1 second left to lay it down".to_owned(),
                Floor::LayDown(left) => format!("{left} seconds left to lay it down"),
                _ => "Waiting until it lies still".to_owned(),
            };
            column.write(&left, font::semibold(READ), p.text_strong, 1);
            column.y += 12.0;
            if column.button("stop-floor", Weight::Plain, "", "Stop", true) {
                act.push(Action::MeasureFloor(false));
            }
            return;
        }
        // One that is being measured may be hidden for a moment.
        Floor::Measuring(part) if *part > 0.0 => {
            column.tell(icons::GAME_CONTROLLER, p.accent, "Waiting for a controller that lies still.");
        }
        Floor::Idle | Floor::Measuring(_) => match wizard.trouble(seen) {
            Some(trouble) => column.tell(icons::WARNING_CIRCLE, p.warn, trouble),
            None => column.tell(icons::GAME_CONTROLLER, p.accent, "Waiting for a controller that lies still."),
        },
    }
    if with_headset {
        if column.button("headset-floor", Weight::Plain, icons::VIRTUAL_REALITY, "The headset lies on the floor", seen.head.is_some()) {
            act.push(Action::SetUpRoom(SetupStep::HeadsetOnFloor));
        }
        // The reason why it failed takes the place, and they know the rest.
        if !matches!(state.room.floor, Floor::Failed(_)) {
            column.write(HeadsetFloor::OFFER, font::regular(BODY), p.text_dim, 2);
            column.y += 12.0;
        }
    }
    if offers_known && column.button("keep-floor", Weight::Plain, icons::CHECK, keep, true) {
        act.push(Action::SetUpRoom(SetupStep::KeepFloor));
    }
}

/// Where a stationary boundary goes.
fn spot(column: &mut Column<'_>, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    if let Some(trouble) = wizard.trouble(&state.room.seen) {
        column.tell(icons::WARNING_CIRCLE, p.warn, trouble);
    } else {
        around(column, state, wizard, act);
    }
    let across = Span::new(STATIONARY_RADII_M.start() * 2.0, STATIONARY_RADII_M.end() * 2.0, 0.1);
    if let Some(across) = column.length("setup-radius", "Size of the circle", wizard.radius() * 2.0, across) {
        act.push(Action::SetUpRoom(SetupStep::Radius(across / 2.0)));
    }
    column.y += 4.0;
    column.write("Stretch out your arms: nothing should be in reach, and the circle should be a little larger.", font::regular(BODY), p.text_dim, 3);
}

/// What to do where the area goes around the user, and whether it still
/// follows them.
fn around(column: &mut Column<'_>, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let said = wizard.says(&state.room.seen, &state.here());
    if !wizard.is_fixed() {
        column.write(&said.text, font::regular(READ), p.text_strong, 4);
        column.y += 14.0;
        return;
    }
    column.tell(icons::CHECK_CIRCLE, p.ok, &said.text);
    if column.button("setup-free", Weight::Plain, icons::PERSON_ARMS_SPREAD, "Follow me again", true) {
        act.push(Action::SetUpRoom(SetupStep::Free));
    }
}

/// The edge of a room-scale space.
fn edge(column: &mut Column<'_>, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let place = column.next(42.0);
    let selected = Method::ALL.iter().position(|method| *method == wizard.method());
    if let Some(index) = widgets::segments(column.ui, place, "setup-method", &Method::ALL.map(Method::name), selected) {
        act.push(Action::SetUpRoom(SetupStep::Use(Method::ALL[index])));
    }
    column.y += 10.0;
    let said = wizard.says(&state.room.seen, &state.here());
    if let Some(trouble) = wizard.trouble(&state.room.seen) {
        column.tell(icons::WARNING_CIRCLE, p.warn, trouble);
    } else if wizard.is_around_user() {
        around(column, state, wizard, act);
    } else if said.wrong {
        column.tell(icons::WARNING_CIRCLE, p.bad, &said.text);
    } else {
        column.write(&said.text, font::regular(READ), p.text_strong, 4);
        column.y += 14.0;
    }
    if wizard.method() == Method::Size {
        let (size, sides) = (wizard.size(), Span::new(*SIDES_M.start(), *SIDES_M.end(), 0.1));
        if let Some(width) = column.length("setup-width", "Width", size.x, sides) {
            act.push(Action::SetUpRoom(SetupStep::Size(glam::Vec2::new(width, size.y))));
        }
        if let Some(depth) = column.length("setup-depth", "Depth", size.y, sides) {
            act.push(Action::SetUpRoom(SetupStep::Size(glam::Vec2::new(size.x, depth))));
        }
        return;
    }
    let can_undo = wizard.can_undo();
    let mut offers = vec![("setup-undo", "Undo", can_undo), ("setup-clear", "Start again", can_undo)];
    if wizard.is_too_small() {
        offers.push(("use-spot", "Use stationary instead", true));
    }
    let steps = [SetupStep::Undo, SetupStep::Clear, SetupStep::Choose(SpaceKind::Stationary)];
    act.extend(column.buttons(&offers).map(|index| Action::SetUpRoom(steps[index])));
    if let Some(camera) = state.camera.as_ref().filter(|c| c.present && c.allowed) {
        let text = if camera.shown { "Hide the room" } else { "See the room through the camera" };
        if column.button("line-camera", Weight::Plain, icons::CAMERA, text, true) {
            act.push(Action::ShowCamera(!camera.shown));
        }
    }
    if let Some(care) = wizard.care(&state.here()) {
        column.write(care, font::regular(SMALL + 1.0), p.text_dim, 2);
    }
}

/// What came out.
fn check(column: &mut Column<'_>, state: &State, wizard: &Wizard, act: &mut Vec<Action>) {
    let p = palette();
    let mut rows: Vec<(&str, String)> = wizard.kind().map(|kind| ("Kind", kind.name().to_owned())).into_iter().collect();
    rows.extend(wizard.sizes());
    rows.extend(wizard.floor_text().map(|text| ("Floor", text)));
    // As wide as the longest name.
    let named = rows.iter().map(|(name, _)| widgets::lay_out(column.ui, name, font::regular(BODY), p.text_dim, f32::INFINITY, 1).size().x);
    let named = named.fold(48.0, f32::max) + 16.0;
    for (name, value) in rows {
        let galley = widgets::lay_out(column.ui, &value, font::semibold(BODY), p.text_strong, column.rect.width() - named, 2);
        let place = column.next(galley.size().y + 9.0);
        let at = pos2(place.left(), place.top() + 1.0);
        widgets::line(column.ui, at, Align2::LEFT_TOP, name, font::regular(BODY), p.text_dim, named);
        column.ui.painter().galley(pos2(place.left() + named, place.top()), galley, p.text_strong);
    }
    column.y += 8.0;
    if let Some(remark) = wizard.remark() {
        column.tell(icons::INFO, p.accent, &remark);
    }
    column.write(wizard.front_help(&state.room.seen, &state.here()), font::regular(BODY), p.text_dim, 2);
    column.y += 10.0;
    if column.button("setup-front", Weight::Plain, icons::NAVIGATION_ARROW, "Front is where I look", state.room.seen.head.is_some()) {
        act.push(Action::SetUpRoom(SetupStep::Front));
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::look::Appearance;
    use openvrx_room_setup::{CalibrationQuality, FloorFlaw, Lying, RoomSetup};

    use super::*;

    /// The buttons of this page that reach into the row with "Next".
    fn too_low(state: &State) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::ui::prepare(&ctx, &Appearance::default(), true);
        for pass in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(PANEL.x, PANEL.y))),
                time: Some(f64::from(pass)),
                ..Default::default()
            };
            _ = ctx.run(input, |ctx| crate::ui::panel(ctx, state, &mut Vec::new()));
        }
        let places = crate::ui::marks(&ctx, egui::ViewportId::ROOT).places;
        let row = places["setup-next"].top();
        let own = ["setup-next", "setup-back", "setup-cancel", "room-later"];
        places.into_iter().filter(|(name, place)| place.bottom() > row - 2.0 && !own.contains(&name.as_str())).map(|(name, _)| name).collect()
    }

    #[test]
    fn only_one_thing_is_to_be_laid_down_at_a_time() {
        let mut state = crate::sample::state(&egui::Context::default());
        let mut wizard = Wizard::edge_again(&RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() });
        assert!(wizard.back());
        wizard.forget_floor();
        let mut lead = |floor: Floor| {
            state.room.floor = floor;
            wizard.lead(&state.room.seen, &state.here()).unwrap().into_owned()
        };
        for floor in [Floor::LayDown(9), Floor::Lies, Floor::UnsureHeadset(0.7, "Was it on the floor?".into())] {
            assert_eq!(lead(floor), "The headset finds the floor by itself.");
        }
        for floor in [Floor::Idle, Floor::Measuring(0.5)] {
            assert!(lead(floor).starts_with("Lay a controller"));
        }
    }

    #[test]
    fn nothing_reaches_under_the_row_with_next() {
        let ctx = egui::Context::default();
        let mut state = crate::sample::state(&ctx);
        state.page = Page::Room;
        let room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        state.room.setup = Some(room.clone());
        let mut at_floor = Wizard::edge_again(&room);
        assert!(at_floor.back());
        at_floor.forget_floor();
        let lying = Lying { device: 1, place: glam::Vec3::new(0.3, 0.75, 0.0), below_head: Some(0.86), unsure: 0.0 };
        let failed = format!("The headset didn't lie still far enough below where you wore it. {}", HeadsetFloor::HOW);
        for controllers in [0, 2] {
            state.room.seen.controllers = controllers;
            state.room.wizard = Some(at_floor.clone());
            for floor in [
                Floor::Idle,
                Floor::Measuring(0.5),
                Floor::Unsure(lying),
                Floor::Unsure(Lying { unsure: 0.02, ..lying }),
                Floor::Unsure(Lying { below_head: Some(1.6), ..lying }),
                Floor::LayDown(9),
                Floor::UnsureHeadset(0.7, "The headset lay only 0.85 m (2.8 ft) below where you wore it. Was it on the floor, and not on a table?".into()),
                Floor::Failed(FloorFlaw::TooHigh(0.6).advice()),
                Floor::Failed(FloorFlaw::PoorlyTracked.advice()),
                Floor::Failed(failed.clone()),
            ] {
                state.room.floor = floor;
                assert_eq!(too_low(&state), Vec::<String>::new(), "{:?} with {controllers}", state.room.floor);
            }
            state.room.floor = Floor::Idle;
            for (kind, method) in [(SpaceKind::Stationary, Method::Draw), (SpaceKind::RoomScale, Method::Size), (SpaceKind::RoomScale, Method::Draw)] {
                for fixed in [false, true] {
                    let mut wizard = Wizard::edge_again(&room);
                    wizard.set_floor(0.0, CalibrationQuality::Good);
                    wizard.choose(kind);
                    wizard.use_method(method);
                    wizard.follow(&state.room.seen);
                    assert!(!fixed || wizard.fix() || method == Method::Draw);
                    state.room.wizard = Some(wizard);
                    assert_eq!(too_low(&state), Vec::<String>::new(), "{kind:?} {method:?} {fixed} with {controllers}");
                }
            }
        }
    }
}
