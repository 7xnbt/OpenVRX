//! What is right below the desktop away from the dashboard, as below the
//! dashboard itself: buttons for it, and under them the handle that moves it.
//! On a hand there is no handle.

use egui::{pos2, vec2, Rect, Sense, Ui};
use openvrx_brand::theme::{mix, palette};
use openvrx_brand::{icons, metrics};

use super::controls::{clicks, keys, plate, row, width, zoom, Button, BUTTON};
use super::widgets::touch_as;
use super::{begin, mark, whole};
use crate::screen::{STRIP, STRIP_BUTTONS, STRIP_TOP, STRIP_USED};
use crate::state::{Action, DesktopView, State};

/// Where a screen can be grabbed to move it.
pub const STRIP_HANDLE: Rect = Rect { min: pos2(STRIP.x / 2.0 - 150.0, STRIP_USED - 30.0), max: pos2(STRIP.x / 2.0 + 150.0, STRIP_USED) };
/// Name under which the part with buttons is marked.
pub const STRIP_PLACE: &str = "strip";
/// Between the two rows of buttons.
const APART: f32 = STRIP_BUTTONS - STRIP_TOP - 2.0 * BUTTON.y;

/// The button for the keyboard, which types into Windows whatever the
/// dashboard shows.
fn keyboard(state: &State) -> Vec<Button> {
    let open = state.keyboard.is_some();
    let action = Action::DesktopKeyboard(!open);
    vec![Button { name: "strip-keyboard", label: "Keyboard", icon: icons::KEYBOARD, on: open, enabled: true, action }]
}

/// The buttons for where the desktop is.
fn place(state: &State) -> Vec<Button> {
    let view = state.desktop.view;
    let detached = view == DesktopView::Detached;
    let follow = state.config.dashboard.desktop.detached.follow;
    let mut buttons = Vec::new();
    if detached {
        let label = if follow { "Stay in the room" } else { "Come along when I turn away" };
        let edit = super::room::configure("detached-follow", !follow, |c, v| c.dashboard.desktop.detached.follow = v);
        buttons.push(Button { name: "strip-follow", label, icon: icons::PERSON_SIMPLE_WALK, on: follow, enabled: true, action: edit });
    }
    if view.is_screen() {
        let label = match detached {
            true if state.desktop.alone => "Bring it in front of me",
            true => "Bring it back beside the dashboard",
            false => "Bring it back in front of me",
        };
        buttons.push(Button { name: "strip-bring", label, icon: icons::CROSSHAIR, on: false, enabled: true, action: Action::BringDesktop });
    }
    // While the dashboard is closed it goes out of sight.
    let label = if state.desktop.alone { "Put it away" } else { "Back to the dashboard" };
    let action = Action::DesktopView(DesktopView::Panel);
    buttons.push(Button { name: "strip-panel", label, icon: icons::MONITOR, on: false, enabled: true, action });
    buttons
}

/// Show them.
pub fn strip(ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
    begin(ctx);
    whole(ctx, |ui| {
        let held = state.desktop.view.is_screen();
        let end = if held { STRIP_USED } else { STRIP_BUTTONS };
        let rows = [vec![keyboard(state), place(state), zoom(state), clicks(state)], vec![keys()]];
        let widest = rows.iter().map(|groups| width(groups)).fold(0.0, f32::max);
        let mut place = Rect::from_x_y_ranges((STRIP.x - widest) / 2.0..=(STRIP.x + widest) / 2.0, STRIP_TOP..=STRIP_BUTTONS);
        if state.desktop.covers {
            // The dashboard behind them would show between the buttons.
            place = Rect::from_x_y_ranges(place.x_range().expand(4.0), 0.0..=end);
            plate(ui, place, 1.0);
        }
        mark(ctx, STRIP_PLACE, place, false);
        if held {
            handle(ui);
        }
        let hint = end + 15.0;
        for (index, groups) in rows.into_iter().enumerate() {
            let left = (STRIP.x - width(&groups)) / 2.0;
            row(ui, pos2(left, STRIP_TOP + index as f32 * (BUTTON.y + APART)), groups, hint, act);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_goes_back_to_an_open_dashboard_and_out_of_sight_without_it() {
        let mut state = State::default();
        state.desktop.view = DesktopView::Detached;
        let label = |state: &State, name: &str| place(state).iter().find(|button| button.name == name).map(|button| button.label);
        assert_eq!(label(&state, "strip-panel"), Some("Back to the dashboard"));
        assert_eq!(label(&state, "strip-bring"), Some("Bring it back beside the dashboard"));
        state.desktop.alone = true;
        assert_eq!(label(&state, "strip-panel"), Some("Put it away"));
        assert_eq!(label(&state, "strip-bring"), Some("Bring it in front of me"));
    }
}

/// The handle.  Whoever shows the screen moves it; see [`super::bar::HANDLE`].
fn handle(ui: &Ui) {
    let p = palette();
    let touch = touch_as(ui, STRIP_HANDLE, "strip-handle", true, Sense::drag());
    let rest = if p.is_light() { 0.45 } else { 0.25 };
    let color = if touch.down { p.accent } else { mix(p.stroke_hi, p.text_strong, rest + (1.0 - rest) * touch.hover) };
    let rect = Rect::from_center_size(pos2(STRIP_HANDLE.center().x, STRIP_HANDLE.top() + 14.0), vec2(220.0 + 25.0 * touch.hover, 7.0));
    ui.painter().rect_filled(rect, metrics::corners().pill(7.0), color);
}
