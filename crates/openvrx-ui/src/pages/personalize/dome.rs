//! Whether the picture around the user has a size: the same rows for the
//! surroundings of the VR View and for those of the headset.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::dome::{DOME_CAMERA_RANGE, DOME_SIZE_RANGE};
use openvrx_config::DomeConfig;

use crate::model::Model;

/// Whether the headset leaves the picture endlessly far away because nobody
/// has told it where the floor is.
pub fn lacks_floor(model: &Model) -> bool {
    model.room.as_ref().is_some_and(|room| room.floor_height.is_none())
}

/// The switch, and once it is on the size and the way back to the usual one.
/// `lacks_floor`: the headset would show it, but can't.
pub fn show(ui: &mut Ui, dome: &mut DomeConfig, lacks_floor: bool) {
    let detail = "Its ground lies on your floor as you walk";
    widgets::setting_row(ui, "Scale the place around you", detail, |ui| widgets::toggle(ui, &mut dome.enabled));
    if !dome.enabled {
        return;
    }
    if lacks_floor {
        widgets::note(ui, "The headset can't show this yet. Set up your play area first, on the Play area page.");
    }
    widgets::setting_row(ui, "Size", "", |ui| {
        ui.add(widgets::slider(&mut dome.size, DOME_SIZE_RANGE).logarithmic().suffix(" m").decimals(0));
    });
    widgets::setting_row(ui, "Camera height", "From which the picture was taken", |ui| {
        ui.add(widgets::slider(&mut dome.camera_height, DOME_CAMERA_RANGE).suffix(" m").decimals(2).step_by(0.05));
    });
    let reset = Btn::ghost("Reset size and height").icon(icons::ARROW_COUNTER_CLOCKWISE).small();
    if ui.add_enabled(dome.is_changed(), reset).clicked() {
        dome.reset();
    }
}
