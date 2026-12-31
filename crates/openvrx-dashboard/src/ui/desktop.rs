//! What is behind the pictures that lie over the main panel: the desktop's
//! and other programs'.

use egui::{pos2, Align2, Rect, Ui};
use openvrx_brand::icons;
use openvrx_brand::metrics;
use openvrx_brand::theme::{font, palette};

use super::settings::screen_rows;
use super::widgets::{self, Weight, BODY};
use super::{rows, MARGIN, PAGE_AREA};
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

const NOT_SHOWN: &str = "The desktop can't be shown";
const MISSING: (&str, &str) =
    ("The desktop is on a controller that isn't there", "It comes back when that controller is switched on, or choose another place.");

/// The desktop page, where there is no picture of the desktop yet.
pub fn desktop(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let desktop = &state.desktop;
    if desktop.view.is_out() && !desktop.monitors.is_empty() {
        out(ui, state, act);
    } else if let Some(problem) = &desktop.problem {
        widgets::empty(ui, PAGE_AREA, icons::MONITOR, NOT_SHOWN, problem);
    } else if desktop.monitors.is_empty() {
        widgets::empty(ui, PAGE_AREA, icons::MONITOR, "There is no monitor", "Windows shows its desktop on no monitor at the moment.");
    } else if !desktop.shown {
        widgets::spinner(ui, PAGE_AREA.center(), 20.0);
    } else {
        well(ui);
    }
}

/// The desktop is elsewhere: where, or why it can't be seen there, the buttons
/// to put it somewhere else, and how it is there.
fn out(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let is_there = |role: Role| state.device(role).is_some();
    let (title, detail) = match (state.desktop.view, &state.desktop.problem) {
        (DesktopView::Panel, _) => return,
        (DesktopView::LeftHand, _) if !is_there(Role::Left) => MISSING,
        (DesktopView::RightHand, _) if !is_there(Role::Right) => MISSING,
        (_, Some(problem)) => (NOT_SHOWN, problem.as_str()),
        (DesktopView::Theater, None) => ("The desktop is on the big screen", "Hold the bar below it to move it, and pull its corner to resize it."),
        (DesktopView::Detached, None) => {
            ("The desktop is detached", "Hold its bar to move it. While you hold it, the stick or trackpad changes its distance and size.")
        }
        (DesktopView::LeftHand | DesktopView::RightHand, None) => {
            ("The desktop is on your controller", "It goes where the controller goes. Point at it with the other hand.")
        }
    };
    let p = palette();
    let middle = PAGE_AREA.center().x;
    let width = PAGE_AREA.width() - 2.0 * MARGIN;
    widgets::line(ui, pos2(middle, 34.0), Align2::CENTER_CENTER, title, font::semibold(19.0), p.text_strong, width);
    widgets::line(ui, pos2(middle, 62.0), Align2::CENTER_CENTER, detail, font::regular(BODY), p.text_dim, width);
    let gap = 12.0;
    // While it is elsewhere, that name would read as where it is.
    let views = VIEWS.map(|(view, name, glyph, words)| (view, name, glyph, if view == DesktopView::Panel { "Back to the dashboard" } else { words }));
    let widths: Vec<f32> = views.iter().map(|(_, _, _, words)| widgets::button_width(ui, true, words)).collect();
    let mut x = middle - (widths.iter().sum::<f32>() + gap * (VIEWS.len() - 1) as f32) / 2.0;
    for ((choice, name, glyph, words), width) in views.into_iter().zip(widths) {
        let rect = Rect::from_min_size(pos2(x, 90.0), egui::vec2(width, 48.0));
        // The one where it is now moves it here again.
        let weight = if choice == DesktopView::Panel { Weight::Main } else { Weight::Plain };
        let fits = match choice {
            DesktopView::LeftHand => is_there(Role::Left),
            DesktopView::RightHand => is_there(Role::Right),
            _ => true,
        };
        if widgets::button(ui, rect, name, weight, glyph, words, fits) {
            act.push(Action::DesktopView(choice));
        }
        x += width + gap;
    }
    let body = Rect::from_min_max(pos2(110.0, 150.0), pos2(PAGE_AREA.max.x - 110.0, PAGE_AREA.max.y - 2.0));
    rows::scrolled(ui, body, "screen", |ui| screen_rows(ui, state, act));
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
