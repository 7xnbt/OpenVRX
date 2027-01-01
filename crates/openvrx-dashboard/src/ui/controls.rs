//! The buttons right below the main panel, for the picture on it: the
//! keyboard, a hand to hang the desktop on, somewhere else to put it, its
//! size, what a click does, and keys.  They are there only while they can do
//! something.  Those for the desktop go along with it: away from the dashboard
//! they are below the desktop itself, and nowhere else ([`super::strip`]).

use egui::{pos2, vec2, Align2, Color32, Pos2, Rect, Stroke, Ui};
use openvrx_brand::elements::Element;
use openvrx_brand::theme::{font, mix, palette, with_alpha};
use openvrx_brand::{icons, metrics, styled};

use super::widgets::{self, touch, SMALL};
use super::{begin, mark, whole, CONTROLS_PLACE};
use crate::desktop::hotkey::Hotkey;
use crate::placement::CONTROLS;
use crate::state::{Action, Click, DesktopView, Page, Role, State};

/// Size of a button.
pub(super) const BUTTON: egui::Vec2 = vec2(47.0, 40.0);
/// Space between groups.
const APART: f32 = 10.0;

/// A button, and what it asks for.
pub(super) struct Button {
    pub(super) name: &'static str,
    pub(super) label: &'static str,
    pub(super) icon: &'static str,
    pub(super) on: bool,
    pub(super) enabled: bool,
    pub(super) action: Action,
}

/// Keys that are pressed together on the desktop.
pub(super) fn keys() -> Vec<Button> {
    let all = Hotkey::ALL.into_iter().map(|key| {
        let (name, label, icon) = match key {
            Hotkey::Escape => ("hotkey-escape", "Esc", ""),
            Hotkey::Start if cfg!(windows) => ("hotkey-start", "Start menu", icons::WINDOWS_LOGO),
            Hotkey::Start => ("hotkey-start", "Applications menu", icons::SQUARES_FOUR),
            Hotkey::LastWindow => ("hotkey-last", "Last window (Alt+Tab)", icons::SWAP),
            Hotkey::AllWindows => ("hotkey-all", "All windows", icons::CARDS),
            Hotkey::Copy => ("hotkey-copy", "Copy", icons::COPY),
            Hotkey::Paste => ("hotkey-paste", "Paste", icons::CLIPBOARD_TEXT),
            Hotkey::Undo => ("hotkey-undo", "Undo", icons::ARROW_U_UP_LEFT),
        };
        Button { name, label, icon, on: false, enabled: true, action: Action::Hotkey(key) }
    });
    all.collect()
}

/// What the next pull of the trigger does.  Pressed again, it clicks as
/// usual.
pub(super) fn clicks(state: &State) -> Vec<Button> {
    let button = |click: Click, name, label, icon| {
        let on = state.desktop.click == click;
        Button { name, label, icon, on, enabled: true, action: Action::NextClick(if on { Click::Left } else { click }) }
    };
    vec![
        button(Click::Right, "click-right", "Right-click next. The B or menu button always does", icons::MOUSE_RIGHT_CLICK),
        button(Click::Middle, "click-middle", "Middle-click next", icons::MOUSE_MIDDLE_CLICK),
        button(Click::Hold, "click-hold", "Hold the next click until you click again", icons::HAND_GRABBING),
    ]
}

/// Magnify the desktop where the pointer was on it last.
pub(super) fn zoom(state: &State) -> Vec<Button> {
    let zoom = state.desktop.zoom;
    let size = |name, label, icon, to: f32| Button { name, label, icon, on: false, enabled: to != zoom, action: Action::Zoom(to) };
    vec![
        size("zoom-", "Smaller", icons::MAGNIFYING_GLASS_MINUS, (zoom - 0.5).max(1.0)),
        size("zoom+", "Larger, where you pointed", icons::MAGNIFYING_GLASS_PLUS, (zoom + 0.5).min(4.0)),
    ]
}

/// The buttons there are now, in groups.
fn groups(state: &State) -> Vec<Vec<Button>> {
    let open = state.keyboard.is_some();
    let keyboard = || Button { name: "keyboard", label: "Keyboard", icon: icons::KEYBOARD, on: open, enabled: true, action: Action::Keyboard(!open) };
    match state.page {
        Page::Desktop if !state.desktop.monitors.is_empty() && !state.desktop.view.is_out() => {
            let view = |view: DesktopView, name, label, icon| {
                let enabled = match view {
                    DesktopView::LeftHand => state.device(Role::Left).is_some(),
                    DesktopView::RightHand => state.device(Role::Right).is_some(),
                    _ => true,
                };
                Button { name, label, icon, on: false, enabled, action: Action::DesktopView(view) }
            };
            let places = vec![
                view(DesktopView::LeftHand, "dock-left", "Attach to left hand", icons::HAND_SWIPE_LEFT),
                view(DesktopView::RightHand, "dock-right", "Attach to right hand", icons::HAND_SWIPE_RIGHT),
                view(DesktopView::Detached, "dock-detach", "Detach", icons::ARROW_SQUARE_OUT),
                view(DesktopView::Theater, "dock-theater", "Theater screen", icons::PROJECTOR_SCREEN),
            ];
            vec![vec![keyboard()], places, zoom(state), clicks(state), keys()]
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

/// How wide a row of groups is.
pub(super) fn width(groups: &[Vec<Button>]) -> f32 {
    groups.iter().map(|g| g.len() as f32 * BUTTON.x + APART).sum::<f32>() - APART
}

/// Show them.
pub fn controls(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    let groups = groups(state);
    let width = width(&groups);
    if width <= 0.0 {
        return;
    }
    whole(ctx, |ui| {
        let left = (CONTROLS.x - width) / 2.0;
        mark(ctx, CONTROLS_PLACE, Rect::from_min_size(pos2(left, 0.0), vec2(width, BUTTON.y)), false);
        row(ui, pos2(left, 0.0), groups, BUTTON.y + 17.0, act);
    });
}

/// Groups of buttons next to each other from `min` on.  The name of the one
/// the pointer is on is written at the height `hint`.
pub(super) fn row(ui: &Ui, min: Pos2, groups: Vec<Vec<Button>>, hint: f32, act: &mut Vec<Action>) {
    let mut x = min.x;
    for group in groups {
        plate(ui, Rect::from_min_size(pos2(x, min.y), vec2(group.len() as f32 * BUTTON.x, BUTTON.y)), 0.0);
        for button in group {
            show(ui, Rect::from_min_size(pos2(x, min.y), BUTTON), button, hint, act);
            x += BUTTON.x;
        }
        x += APART;
    }
}

/// What buttons lie on, with a line of this width around it unless the user
/// has chosen one.
pub(super) fn plate(ui: &Ui, rect: Rect, line: f32) {
    let (p, s) = (palette(), styled::of(Element::DashBar));
    ui.painter().rect(rect, s.corner(6), s.fill(p.bg0), Stroke::new(s.border_width(line), s.border(p.stroke)), egui::StrokeKind::Inside);
}

fn show(ui: &Ui, rect: Rect, button: Button, below: f32, act: &mut Vec<Action>) {
    let p = palette();
    let b = styled::of(Element::DashBarButton);
    let touch = touch(ui, rect, button.name, button.enabled);
    if touch.hover > 0.0 {
        widgets::face(ui, rect.shrink(3.0), 4, with_alpha(widgets::control(), touch.hover), touch.hover);
        hint(ui, pos2(rect.center().x, below), button.label, touch.hover);
    }
    let ink = match button.enabled {
        false => with_alpha(p.text_faint, 0.6),
        true if button.on => b.accent(p.accent),
        true => mix(b.text(p.text_dim), p.text_strong, touch.hover),
    };
    if button.icon.is_empty() {
        // Nothing says it better than what is on the key.
        widgets::line(ui, touch.rect.center(), Align2::CENTER_CENTER, button.label, font::semibold(14.0), ink, rect.width());
    } else {
        widgets::icon(ui, touch.rect.center(), button.icon, 22.0, ink);
    }
    if touch.clicked {
        act.push(button.action);
    }
}

/// The name of the button the pointer is on.
fn hint(ui: &Ui, at: Pos2, text: &str, opacity: f32) {
    let p = palette();
    let galley = widgets::lay_out(ui, text, font::semibold(SMALL), with_alpha(p.text_strong, opacity), 420.0, 1);
    let size = vec2(galley.size().x + 20.0, 25.0);
    // A long name of a button at the side stays on the panel.
    let room = ui.ctx().screen_rect().width();
    let x = at.x.clamp(size.x / 2.0, (room - size.x / 2.0).max(size.x / 2.0));
    let rect = Rect::from_center_size(pos2(x, at.y), size);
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
        assert!(width(&all) <= CONTROLS.x, "{} is too wide", width(&all));
        assert!(matches!(find("click-right").action, Action::NextClick(Click::Right)));
        state.desktop.click = Click::Right;
        let again = clicks(&state);
        assert!(again[0].on && matches!(again[0].action, Action::NextClick(Click::Left)), "pressed again it clicks as usual");
        for view in [DesktopView::Theater, DesktopView::Detached, DesktopView::LeftHand, DesktopView::RightHand] {
            state.desktop.view = view;
            assert!(!has_controls(&state), "{view:?}: they are below the desktop, wherever that is");
        }
        // Other programs' pages have what they ask for.
        state.page = Page::Other(101);
        assert_eq!(groups(&state).len(), 1);
        state.page = Page::Other(102);
        assert_eq!(groups(&state).len(), 2);
        state.page = Page::Other(999);
        assert!(!has_controls(&state));
    }
}
