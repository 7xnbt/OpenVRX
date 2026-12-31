//! The options of the VR View, in a panel over its picture, so that every change
//! is seen at once.

use egui::{vec2, Align2, Area, Id, Order, Rect, RichText, Ui};
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, setting_row, slider, Btn};

use crate::prefs::{EyeMode, SteadyProfile, ViewRate, VrViewPrefs, CLOSER, DEAD_ZONE, LATENCY_MS, MARGIN, SPEED};

/// How wide the panel is, in points, and how far from the picture's edges.
const WIDTH: f32 = 420.0;
const APART: f32 = 12.0;

/// What there is to know about the window for them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Situation {
    /// Pictures the monitor shows per second.
    pub monitor_hz: Option<f32>,
    /// It fills the screen.
    pub fullscreen: bool,
    /// Beside the picture is empty space that a smaller window wouldn't have.
    pub empty_edges: bool,
}

/// What was pressed in them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pressed {
    /// Give the window the picture's shape.
    pub fit_window: bool,
}

/// Show them at the upper right of `full`.  `come`: how far they have appeared, 0
/// to 1.  Returns what was pressed, and where they are.
pub fn show(ui: &Ui, full: Rect, come: f32, view: &mut VrViewPrefs, situation: Situation) -> (Pressed, Rect) {
    let corner = full.right_top() + vec2(-APART, APART - (1.0 - come) * 6.0);
    let shown = Area::new(Id::new("vr-view-options")).order(Order::Foreground).pivot(Align2::RIGHT_TOP).fixed_pos(corner).show(ui.ctx(), |ui| {
        ui.multiply_opacity(come);
        let p = palette();
        let shadow = egui::epaint::Shadow { offset: [0, 6], blur: 20, spread: 0, color: p.shadow };
        widgets::card_frame().shadow(shadow).show(ui, |ui| {
            let margins = 34.0;
            ui.set_width((full.width() - APART * 2.0 - margins).clamp(200.0, WIDTH - margins));
            let height = (full.height() - APART * 2.0 - margins).max(80.0);
            // An area has a small height of its own, which isn't meant here.
            egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink([false, true]).show(ui, |ui| rows(ui, view, situation)).inner
        })
    });
    (shown.inner.inner, shown.response.rect)
}

/// The panel's content.
pub fn rows(ui: &mut Ui, view: &mut VrViewPrefs, situation: Situation) -> Pressed {
    let mut pressed = Pressed::default();
    let from_headset = view.eyes != EyeMode::Spectator;
    if from_headset {
        group(ui, "Picture", true);
        if view.eyes == EyeMode::Both {
            combine(ui, view);
            if !view.combine {
                setting_row(ui, "Swap the eyes", "", |ui| widgets::toggle(ui, &mut view.swapped));
            }
        }
        setting_row(ui, "Size", "", |ui| widgets::segmented(ui, "vr-view-size", &mut view.whole, &[(false, "Fill"), (true, "Show all")]));
        setting_row(ui, "Closer", "", |ui| ui.add(slider(&mut view.closer, CLOSER).decimals(1).step_by(0.1).suffix(" ×")));
        let help = "Crops the picture so that straight ahead is in the middle. Most headsets show more to one side.";
        setting_row(ui, "Symmetric view", help, |ui| widgets::toggle(ui, &mut view.symmetric));
        steady(ui, view);
        group(ui, "Boundary and dashboard", false);
        let help = "The headset still shows it.";
        setting_row(ui, "Hide the boundary", help, |ui| widgets::toggle(ui, &mut view.hide_boundary));
        setting_row(ui, "Hide the dashboard", help, |ui| widgets::toggle(ui, &mut view.hide_dashboard));
    }
    group(ui, "Window", !from_headset);
    if from_headset {
        let rates = [(ViewRate::Thirty, "30"), (ViewRate::Sixty, "60"), (ViewRate::Monitor, "Monitor"), (ViewRate::Headset, "Headset")];
        setting_row(ui, "Pictures per second", &rate_help(view.rate, situation.monitor_hz), |ui| {
            widgets::segmented(ui, "vr-view-rate", &mut view.rate, &rates)
        });
    }
    let help = "It appears when the mouse is at the upper edge. In fullscreen it always hides.";
    setting_row(ui, "Always hide the bar", help, |ui| widgets::toggle(ui, &mut view.hide_bar));
    setting_row(ui, "Keep on top", "", |ui| widgets::toggle(ui, &mut view.on_top));
    setting_row(ui, "Return to fullscreen", "Opens in fullscreen when it was closed like that.", |ui| {
        widgets::toggle(ui, &mut view.fullscreen_again)
    });
    if from_headset && view.whole {
        setting_row(ui, "Empty edges", "", |ui| {
            let fits = situation.empty_edges && !situation.fullscreen;
            pressed.fit_window = ui.add_enabled(fits, Btn::secondary("Fit the window to the picture").small()).clicked();
        });
    }
    pressed
}

/// Whether both eyes are one picture.  Also on a page of the Settings.
pub fn combine(ui: &mut Ui, view: &mut VrViewPrefs) {
    let help = "Both eyes make one picture that shows more to the sides. Off: they are next to each other.";
    setting_row(ui, "Combine eyes", help, |ui| widgets::toggle(ui, &mut view.combine));
}

/// How the picture is steadied.
fn steady(ui: &mut Ui, view: &mut VrViewPrefs) {
    let steady = &mut view.steady;
    group(ui, "Steady picture", false);
    setting_row(ui, "Image stabilization", "", |ui| widgets::toggle(ui, &mut steady.on));
    if !steady.on {
        return;
    }
    let profiles =
        [(SteadyProfile::Mild, "Mild"), (SteadyProfile::Narrow, "Narrow"), (SteadyProfile::Wide, "Wide"), (SteadyProfile::Custom, "Customize")];
    let before = steady.numbers();
    let help = match steady.profile {
        SteadyProfile::Mild => "Takes out the trembling of the head. Cuts off little.",
        SteadyProfile::Narrow => "Holds still for small turns of the head too. Cuts off more.",
        SteadyProfile::Wide => "Holds still as long as it can and then follows. Cuts off most.",
        SteadyProfile::Custom => "",
    };
    if setting_row(ui, "Profile", help, |ui| widgets::segmented(ui, "vr-view-steady", &mut steady.profile, &profiles)).changed()
        && steady.profile == SteadyProfile::Custom
    {
        // They begin with what was just seen.
        steady.custom = before;
    }
    setting_row(ui, "Keep upright", "The horizon stays level when the head is tilted.", |ui| widgets::toggle(ui, &mut steady.keep_upright));
    if steady.profile != SteadyProfile::Custom {
        return;
    }
    let numbers = &mut steady.custom;
    let help = "Cut off around the picture. It can only be held still as far as this reaches, or black edges would show.";
    setting_row(ui, "Crop margin", help, |ui| ui.add(slider(&mut numbers.margin, MARGIN).percent()));
    setting_row(ui, "Dead zone", "How far the head can turn before the picture follows quickly.", |ui| {
        ui.add(slider(&mut numbers.dead_zone, DEAD_ZONE).decimals(1).step_by(0.1).suffix("°"))
    });
    setting_row(ui, "Speed inside the dead zone", "", |ui| ui.add(slider(&mut numbers.speed_inside, SPEED).decimals(1).step_by(0.1)));
    setting_row(ui, "Speed outside the dead zone", "", |ui| ui.add(slider(&mut numbers.speed_outside, SPEED).decimals(1).step_by(0.1)));
    let help = "Shows everything this much later. By then it is known where the head goes, so the picture can start to move earlier.";
    setting_row(ui, "Mirror latency", help, |ui| ui.add(slider(&mut numbers.latency_ms, LATENCY_MS).suffix(" ms")));
}

/// What a choice of rate means here.
fn rate_help(rate: ViewRate, monitor_hz: Option<f32>) -> String {
    match (rate, monitor_hz) {
        (ViewRate::Thirty | ViewRate::Sixty, _) => "Never more than the headset shows.".into(),
        (ViewRate::Monitor, Some(hz)) => format!("This monitor shows {hz:.0}."),
        (ViewRate::Monitor, None) => "This monitor's rate isn't known, so 60.".into(),
        (ViewRate::Headset, _) => "All of them, also those the monitor is too slow for.".into(),
    }
}

/// The name of a group of options.
fn group(ui: &mut Ui, title: &str, first: bool) {
    if !first {
        ui.add_space(8.0);
        let line = ui.available_rect_before_wrap();
        ui.painter().hline(line.x_range(), line.top(), egui::Stroke::new(1.0, palette().stroke));
        ui.add_space(10.0);
    }
    ui.label(RichText::new(title).font(font::semibold(14.5)).color(palette().text_strong));
    ui.add_space(2.0);
}

