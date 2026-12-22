//! What the dashboard consists of: its buttons, its bar, the library and the
//! page it opens on.  Everything changes at once, so the dashboard itself is
//! the preview.

use egui::Ui;
use openvrx_config::{Covers, OpensOn, RailSide, TileSize};

use super::{configure, group};
use crate::state::{Action, State};
use crate::ui::rail;
use crate::ui::rows::Arranged;
use crate::ui::widgets::Weight;

/// One of a few, for a value of the layout.
macro_rules! one_of {
    ($ui:expr, $rows:expr, $state:expr, $act:expr, $name:literal, $title:expr, $detail:expr, $field:ident, $choices:expr) => {{
        let choices = $choices;
        let selected = choices.iter().position(|(choice, _)| *choice == $state.config.dashboard.layout.$field);
        if let Some(index) = $rows.choice($ui, $name, $title, $detail, &choices.map(|(_, name)| name), selected) {
            $act.push(configure($name, choices[index].0, |c, v| c.dashboard.layout.$field = v));
        }
    }};
}

pub(super) fn customize(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let layout = &state.config.dashboard.layout;
    group(ui, "Buttons beside the panel", |ui, rows| {
        one_of!(ui, rows, state, act, "rail-side", "Side", "", rail_side, [(RailSide::Left, "Left"), (RailSide::Right, "Right")]);
        for button in layout.listed() {
            let name = format!("rail:{}", rail::about(button).1);
            let shown = button.can_hide().then(|| layout.has(button));
            let detail = if shown.is_none() { "Always there" } else { "" };
            let can = [false, true].map(|down| layout.can_shift(button, down));
            if let Some(wanted) = rows.arrange(ui, &name, button.label(), detail, shown, can) {
                let mut changed = layout.clone();
                match wanted {
                    Arranged::Up => changed.shift(button, false),
                    Arranged::Down => changed.shift(button, true),
                    Arranged::Show(shown) => changed.show(button, shown),
                }
                act.push(configure("rail", changed.rail, |c, v| c.dashboard.layout.rail = v));
            }
        }
    });
    group(ui, "On the bar", |ui, rows| {
        switch!(ui, rows, state, act, "bar-monitors", "Monitors", "", dashboard.layout.monitors);
        switch!(ui, rows, state, act, "bar-game", "Running game", "With its frame rate", dashboard.layout.game);
        switch!(ui, rows, state, act, "bar-programs", "Other programs", "Their pages for the dashboard", dashboard.layout.programs);
        switch!(ui, rows, state, act, "bar-recenter", "Recenter", "", dashboard.layout.recenter);
        switch!(ui, rows, state, act, "bar-camera", "Camera", "Where the headset has one", dashboard.layout.camera);
        switch!(ui, rows, state, act, "clock", "Time", "", dashboard.clock);
        switch!(ui, rows, state, act, "batteries", "Batteries", "", dashboard.batteries);
        switch!(ui, rows, state, act, "bar-sound", "Sound", "The quick settings stay without it", dashboard.layout.sound);
    });
    group(ui, "Library", |ui, rows| {
        let sizes = [(TileSize::Small, "Small"), (TileSize::Normal, "Normal"), (TileSize::Large, "Large")];
        one_of!(ui, rows, state, act, "tiles", "Tiles", "", tiles, sizes);
        one_of!(ui, rows, state, act, "covers", "Pictures", "", covers, [(Covers::Wide, "Wide"), (Covers::Upright, "Upright")]);
        switch!(ui, rows, state, act, "shelf", "Recent ones on top", "Large, above all the others", dashboard.layout.shelf);
    });
    group(ui, "Opening", |ui, rows| {
        let pages = [(OpensOn::Last, "Last page"), (OpensOn::Library, "Library"), (OpensOn::Desktop, "Desktop")];
        one_of!(ui, rows, state, act, "opens-on", "Opens on", "", opens_on, pages);
    });
    group(ui, "", |ui, rows| {
        let detail = "Buttons, bar, library and opening page as in a new installation";
        if rows.button(ui, "layout-reset", "Reset layout", detail, Weight::Plain, "Reset", state.config.dashboard.is_customized()) {
            act.push(configure("layout-reset", (), |c, ()| c.dashboard.reset_layout()));
        }
    });
}
