//! The rail beside the main panel: those of the dashboard's own pages that
//! the user wants there, and below them, apart, the power button.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Rect, Stroke, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, mix, palette, with_alpha};
use openvrx_brand::{icons, metrics, styled};
use openvrx_config::{RailButton, RailSide};

use super::widgets::{self, touch, SMALL};
use super::{begin, mark, whole, RAIL_PLACE};
use crate::placement::RAIL;
use crate::state::{Action, Page, Popover, Section, State};

/// Width of the rail itself.
const WIDTH: f32 = 54.0;
/// Height of a button.
const STEP: f32 = 48.0;
/// Space above the first and below the last one.
const PAD: f32 = 6.0;
/// Space between the pages and the power button.
const APART: f32 = 6.0;

/// The page a button shows, its name and its icon.
pub(super) fn about(button: RailButton) -> (Page, &'static str, &'static str) {
    match button {
        RailButton::Library => (Page::Library, "library", icons::HOUSE),
        RailButton::Room => (Page::Room, "room", icons::BOUNDING_BOX),
        RailButton::Devices => (Page::Settings(Section::Devices), "devices", icons::VIRTUAL_REALITY),
        RailButton::Surroundings => (Page::Settings(Section::Surroundings), "surroundings", icons::MOUNTAINS),
        RailButton::Status => (Page::Settings(Section::Status), "status", icons::PULSE),
        RailButton::Settings => (Page::Settings(Section::Video), "settings", icons::GEAR_SIX),
    }
}

/// The icon of a button, for drawings of the dashboard elsewhere.
pub fn rail_icon(button: RailButton) -> &'static str {
    about(button).2
}

/// Which of the buttons on the rail stands for what is shown.  The settings
/// have one for every section without one of its own there.
fn shown(page: Page, rail: &[RailButton]) -> Option<RailButton> {
    let own = rail.iter().copied().find(|button| about(*button).0 == page);
    own.or_else(|| matches!(page, Page::Settings(_)).then_some(RailButton::Settings))
}

/// One of the dark plates the rail consists of.
fn plate(ui: &Ui, rect: Rect) {
    let p = palette();
    let s = styled::of(Element::DashBar);
    ui.painter().rect(rect, s.corner(6), s.fill(p.bg0), Stroke::new(s.border_width(0.0), s.border(p.stroke)), egui::StrokeKind::Inside);
}

/// A button with its name on the side away from the panel while the pointer
/// is on it.  Returns whether it was clicked.
fn button(ui: &Ui, rect: Rect, side: RailSide, name: &str, label: &str, glyph: &str, on: bool) -> bool {
    let p = palette();
    let b = styled::of(Element::DashBarButton);
    let touch = touch(ui, rect, name, true);
    if touch.hover > 0.0 {
        ui.painter().rect_filled(rect.shrink2(vec2(5.0, 3.0)), metrics::corner(4), with_alpha(widgets::control(), touch.hover));
        hint(ui, rect, side, label, touch.hover);
    }
    let ink = if on { p.text_strong } else { mix(b.text(p.text_dim), p.text_strong, touch.hover) };
    widgets::icon(ui, touch.rect.center(), glyph, 23.0, ink);
    if on {
        // At the edge away from the panel, which cuts off half of its round
        // end.
        let (left, corner) = match side {
            RailSide::Left => (rect.left(), CornerRadius { ne: 4, se: 4, nw: 0, sw: 0 }),
            RailSide::Right => (rect.right() - 5.0, CornerRadius { ne: 0, se: 0, nw: 4, sw: 4 }),
        };
        let mark = Rect::from_min_size(pos2(left, rect.center().y - 12.0), vec2(5.0, 24.0));
        ui.painter().rect_filled(mark, corner, b.accent(p.accent));
    }
    touch.clicked
}

/// The name of the button at `beside`.
fn hint(ui: &Ui, beside: Rect, side: RailSide, text: &str, opacity: f32) {
    let p = palette();
    let galley = widgets::lay_out(ui, text, font::semibold(SMALL), with_alpha(p.text_strong, opacity), RAIL.x - WIDTH - 40.0, 1);
    let size = vec2(galley.size().x + 22.0, 28.0);
    let left = match side {
        RailSide::Left => beside.left() - 8.0 - size.x,
        RailSide::Right => beside.right() + 8.0,
    };
    let rect = Rect::from_min_size(pos2(left, beside.center().y - size.y / 2.0), size);
    ui.painter().rect_filled(rect, metrics::corner(4), with_alpha(widgets::control(), opacity));
    ui.painter().galley(Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).min, galley, Color32::WHITE);
}

/// Show it.
pub fn rail(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    whole(ctx, |ui| {
        let layout = &state.config.dashboard.layout;
        let (side, buttons) = (layout.rail_side, &layout.rail);
        // Next to the panel; the names have the rest.
        let left = match side {
            RailSide::Left => RAIL.x - WIDTH,
            RailSide::Right => 0.0,
        };
        let height = buttons.len() as f32 * STEP + 2.0 * PAD;
        // The pages are in the middle of the panel's height.
        let pages = Rect::from_min_size(pos2(left, (RAIL.y - height) / 2.0), vec2(WIDTH, height));
        plate(ui, pages);
        mark(ctx, RAIL_PLACE, pages, false);
        let on = shown(state.page, buttons);
        for (index, one) in buttons.iter().copied().enumerate() {
            let (page, name, glyph) = about(one);
            let rect = Rect::from_min_size(pages.min + vec2(0.0, PAD + index as f32 * STEP), vec2(WIDTH, STEP));
            if button(ui, rect, side, name, one.label(), glyph, on == Some(one)) {
                act.push(Action::Show(page));
            }
        }
        let power = Rect::from_min_size(pos2(left, pages.bottom() + APART), vec2(WIDTH, STEP));
        plate(ui, power);
        let open = state.popover.filter(|open| matches!(open, Popover::Menu | Popover::Sure));
        if button(ui, power, side, "menu", "Leave", icons::POWER, open.is_some()) {
            act.push(Action::Toggle(open.unwrap_or(Popover::Menu), power.center()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_own_page_has_a_mark() {
        let name = |page| shown(page, &RailButton::ALL).map(|button| about(button).1);
        assert_eq!(name(Page::Library), Some("library"));
        assert_eq!(name(Page::Settings(Section::Devices)), Some("devices"));
        for section in Section::ALL {
            assert!(name(Page::Settings(section)).is_some());
        }
        assert_eq!(name(Page::Settings(Section::Camera)), Some("settings"));
        // Those are in the bar.
        assert_eq!((name(Page::Desktop), name(Page::Playing), name(Page::Other(3))), (None, None, None));
        // Without a button of its own a section belongs to the settings.
        let few = [RailButton::Library, RailButton::Settings];
        assert_eq!(shown(Page::Settings(Section::Devices), &few), Some(RailButton::Settings));
        assert_eq!(shown(Page::Room, &few), None);
    }
}
