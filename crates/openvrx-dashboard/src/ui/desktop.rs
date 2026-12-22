//! What is behind the pictures that lie over the main panel: the desktop's
//! and other programs'.

use egui::{pos2, Rect, Ui};
use openvrx_brand::icons;
use openvrx_brand::metrics;
use openvrx_brand::theme::palette;

use super::widgets::{self, Weight};
use super::PAGE_AREA;
use crate::state::{Action, DesktopView, Role, State};

/// The places for the desktop's picture: what it is, its button's name and
/// icon, and its words.
pub const VIEWS: [(DesktopView, &str, &str, &str); 5] = [
    (DesktopView::Panel, "view-panel", icons::MONITOR, "On the dashboard"),
    (DesktopView::Theater, "view-theater", icons::PROJECTOR_SCREEN, "Theater"),
    (DesktopView::Detached, "view-detach", icons::ARROW_SQUARE_OUT, "Detach"),
    (DesktopView::LeftHand, "view-left", icons::HAND_SWIPE_LEFT, "Left hand"),
    (DesktopView::RightHand, "view-right", icons::HAND_SWIPE_RIGHT, "Right hand"),
];

/// The desktop page, where there is no picture of the desktop yet.
pub fn desktop(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let desktop = &state.desktop;
    if desktop.view.is_out() && !desktop.monitors.is_empty() {
        out(ui, state, act);
    } else if let Some(problem) = &desktop.problem {
        widgets::empty(ui, PAGE_AREA, icons::MONITOR, "The desktop can't be shown", problem);
    } else if desktop.monitors.is_empty() {
        widgets::empty(ui, PAGE_AREA, icons::MONITOR, "There is no monitor", "Windows shows its desktop on no monitor at the moment.");
    } else if !desktop.shown {
        widgets::spinner(ui, PAGE_AREA.center(), 20.0);
    } else {
        well(ui);
    }
}

/// The desktop is elsewhere: where, and the buttons to put it somewhere else.
fn out(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let view = state.desktop.view;
    let (title, detail) = match view {
        DesktopView::Theater => ("The desktop is on the big screen", "It stays there while the dashboard is closed. Point at it to use it while the dashboard is open."),
        DesktopView::Detached => ("The desktop is detached", "It is right behind this panel. Move or close the dashboard to see it."),
        DesktopView::LeftHand | DesktopView::RightHand => {
            let role = if view == DesktopView::LeftHand { Role::Left } else { Role::Right };
            match state.device(role) {
                Some(_) => ("The desktop is on your controller", "It goes where the controller goes, also while the dashboard is closed. Point at it with the other hand."),
                None => ("The desktop is on a controller that isn't there", "It comes back when that controller is switched on, or choose another place."),
            }
        }
        DesktopView::Panel => return,
    };
    let area = Rect::from_min_max(PAGE_AREA.min, pos2(PAGE_AREA.max.x, PAGE_AREA.max.y - 90.0));
    widgets::empty(ui, area, icons::MONITOR, title, detail);
    let gap = 12.0;
    let widths: Vec<f32> = VIEWS.iter().map(|(_, _, _, words)| widgets::button_width(ui, true, words)).collect();
    let mut x = PAGE_AREA.center().x - (widths.iter().sum::<f32>() + gap * (VIEWS.len() - 1) as f32) / 2.0;
    let y = PAGE_AREA.max.y - 80.0;
    for ((choice, name, glyph, words), width) in VIEWS.into_iter().zip(widths) {
        let rect = Rect::from_min_size(pos2(x, y), egui::vec2(width, 48.0));
        // The one where it is now moves it here again.
        let weight = if choice == DesktopView::Panel { Weight::Main } else { Weight::Plain };
        let fits = match choice {
            DesktopView::LeftHand => state.device(Role::Left).is_some(),
            DesktopView::RightHand => state.device(Role::Right).is_some(),
            _ => true,
        };
        if widgets::button(ui, rect, name, weight, glyph, words, fits) {
            act.push(Action::DesktopView(choice));
        }
        x += width + gap;
    }
}

/// The page of another program.
pub fn other(ui: &mut Ui, state: &State) {
    match state.other() {
        None => widgets::empty(ui, PAGE_AREA, icons::APP_WINDOW, "This page is gone", "The program it belonged to has closed it."),
        Some(page) if page.aspect.is_none() => {
            widgets::empty(ui, PAGE_AREA, icons::APP_WINDOW, "This page is empty", &format!("{} hasn't drawn anything yet.", page.name));
        }
        Some(_) => well(ui),
    }
}

/// Something darker than the panel for what is next to the picture.
fn well(ui: &Ui) {
    ui.painter().rect_filled(PAGE_AREA, metrics::corner(5), palette().well);
}
