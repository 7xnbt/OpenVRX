//! The buttons right below the main panel, for the picture on it: the
//! keyboard, a hand to hang the desktop on, somewhere else to put it, and its
//! size.  They are there only while they can do something.

use egui::{pos2, vec2, Align2, Color32, Rect, Stroke, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, mix, palette, with_alpha};
use openvrx_brand::{icons, metrics, styled};

use super::widgets::{self, touch, SMALL};
use super::{begin, mark, whole, CONTROLS_PLACE};
use crate::placement::CONTROLS;
use crate::state::{Action, DesktopView, Page, Role, State};

/// Size of a button.
const BUTTON: egui::Vec2 = vec2(52.0, 40.0);
/// Space between groups.
const APART: f32 = 10.0;

/// A button, and what it asks for.
struct Button {
    name: &'static str,
    label: &'static str,
    icon: &'static str,
    on: bool,
    enabled: bool,
    action: Action,
}

/// The buttons there are now, in groups.
fn groups(state: &State) -> Vec<Vec<Button>> {
    let open = state.keyboard.is_some();
    let keyboard = || Button { name: "keyboard", label: "Keyboard", icon: icons::KEYBOARD, on: open, enabled: true, action: Action::Keyboard(!open) };
    match state.page {
        Page::Desktop if !state.desktop.monitors.is_empty() => {
            // Pressed again, the desktop comes back to the panel.
            let view = |view: DesktopView, name, label, icon| {
                let on = state.desktop.view == view;
                let there = match view {
                    DesktopView::LeftHand => state.device(Role::Left).is_some(),
                    DesktopView::RightHand => state.device(Role::Right).is_some(),
                    _ => true,
                };
                Button { name, label, icon, on, enabled: there || on, action: Action::DesktopView(if on { DesktopView::Panel } else { view }) }
            };
            let zoom = state.desktop.zoom;
            let size = |name, label, icon, to: f32| Button { name, label, icon, on: false, enabled: to != zoom, action: Action::Zoom(to) };
            vec![
                vec![keyboard()],
                vec![
                    view(DesktopView::LeftHand, "dock-left", "Attach to left hand", icons::HAND_SWIPE_LEFT),
                    view(DesktopView::RightHand, "dock-right", "Attach to right hand", icons::HAND_SWIPE_RIGHT),
                ],
                vec![
                    view(DesktopView::Detached, "dock-detach", "Detach", icons::ARROW_SQUARE_OUT),
                    view(DesktopView::Theater, "dock-theater", "Theater screen", icons::PROJECTOR_SCREEN),
                ],
                vec![
                    size("zoom-", "Smaller", icons::MAGNIFYING_GLASS_MINUS, (zoom - 0.5).max(1.0)),
                    size("zoom+", "Larger", icons::MAGNIFYING_GLASS_PLUS, (zoom + 0.5).min(3.0)),
                ],
            ]
        }
        Page::Other(overlay) => {
            let Some(page) = state.other() else { return Vec::new() };
            let mut groups = Vec::new();
            if page.options.keyboard_button {
                groups.push(vec![keyboard()]);
            }
            if page.options.close_button {
                let action = Action::ClosePage(overlay);
                groups.push(vec![Button { name: "close-page", label: "Close", icon: icons::X, on: false, enabled: true, action }]);
            }
            groups
        }
        _ => Vec::new(),
    }
}

/// Whether there are any for what is shown.
pub fn has_controls(state: &State) -> bool {
    !groups(state).is_empty()
}

/// Show them.
pub fn controls(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    let groups = groups(state);
    let width = groups.iter().map(|g| g.len() as f32 * BUTTON.x + APART).sum::<f32>() - APART;
    if width <= 0.0 {
        return;
    }
    whole(ctx, |ui| {
        let p = palette();
        let s = styled::of(Element::DashBar);
        let mut x = (CONTROLS.x - width) / 2.0;
        mark(ctx, CONTROLS_PLACE, Rect::from_min_size(pos2(x, 0.0), vec2(width, BUTTON.y)), false);
        for group in groups {
            let plate = Rect::from_min_size(pos2(x, 0.0), vec2(group.len() as f32 * BUTTON.x, BUTTON.y));
            ui.painter().rect(plate, s.corner(6), s.fill(p.bg0), Stroke::new(s.border_width(0.0), s.border(p.stroke)), egui::StrokeKind::Inside);
            for button in group {
                show(ui, Rect::from_min_size(pos2(x, 0.0), BUTTON), button, act);
                x += BUTTON.x;
            }
            x += APART;
        }
    });
}

fn show(ui: &Ui, rect: Rect, button: Button, act: &mut Vec<Action>) {
    let p = palette();
    let b = styled::of(Element::DashBarButton);
    let touch = touch(ui, rect, button.name, button.enabled);
    if touch.hover > 0.0 {
        ui.painter().rect_filled(rect.shrink(4.0), metrics::corner(4), with_alpha(widgets::control(), touch.hover));
        hint(ui, rect.center().x, button.label, touch.hover);
    }
    let ink = match button.enabled {
        false => with_alpha(p.text_faint, 0.6),
        true if button.on => b.accent(p.accent),
        true => mix(b.text(p.text_dim), p.text_strong, touch.hover),
    };
    widgets::icon(ui, touch.rect.center(), button.icon, 22.0, ink);
    if touch.clicked {
        act.push(button.action);
    }
}

/// The name of the button the pointer is on, below it.
fn hint(ui: &Ui, x: f32, text: &str, opacity: f32) {
    let p = palette();
    let galley = widgets::lay_out(ui, text, font::semibold(SMALL), with_alpha(p.text_strong, opacity), 220.0, 1);
    let rect = Rect::from_center_size(pos2(x, BUTTON.y + 17.0), vec2(galley.size().x + 20.0, 25.0));
    ui.painter().rect_filled(rect, metrics::corner(4), with_alpha(widgets::control(), opacity));
    ui.painter().galley(Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).min, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Monitor;

    #[test]
    fn they_are_there_only_when_they_can_do_something() {
        let mut state = State { others: crate::sample::pages(), ..State::default() };
        assert!(!has_controls(&state), "the library has none");
        state.page = Page::Desktop;
        assert!(!has_controls(&state), "there is no monitor");
        state.desktop.monitors = vec![Monitor { device: "1".into(), area: [0, 0, 1920, 1080], primary: true }];
        let all = groups(&state);
        let find = |name: &str| all.iter().flatten().find(|b| b.name == name).unwrap();
        assert!(!find("dock-left").enabled, "there is no controller");
        assert!(!find("zoom-").enabled && find("zoom+").enabled);
        assert!(matches!(find("dock-theater").action, Action::DesktopView(DesktopView::Theater)));
        state.desktop.view = DesktopView::Theater;
        let all = groups(&state);
        let theater = all.iter().flatten().find(|b| b.name == "dock-theater").unwrap();
        assert!(theater.on && matches!(theater.action, Action::DesktopView(DesktopView::Panel)));
        // Other programs' pages have what they ask for.
        state.page = Page::Other(101);
        assert_eq!(groups(&state).len(), 1);
        state.page = Page::Other(102);
        assert_eq!(groups(&state).len(), 2);
        state.page = Page::Other(999);
        assert!(!has_controls(&state));
    }
}
