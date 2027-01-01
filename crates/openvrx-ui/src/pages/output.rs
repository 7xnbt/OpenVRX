//! Where the compositor's picture goes, and how it is doing.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_brand::widgets;
use openvrx_config::OutputChoice;

use crate::model::Model;
use crate::platform;

/// The kinds of places, without the monitor's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Automatic,
    Nothing,
    Window,
    Monitor,
}

impl Kind {
    fn of(choice: &OutputChoice) -> Kind {
        match choice {
            OutputChoice::Automatic => Kind::Automatic,
            OutputChoice::Nothing => Kind::Nothing,
            OutputChoice::Window => Kind::Window,
            OutputChoice::Monitor(_) => Kind::Monitor,
        }
    }

    /// What is different from the usual place.
    fn explained(self) -> &'static str {
        match self {
            Kind::Automatic => "",
            Kind::Nothing => "The headset shows no picture. The VR View window still has it.",
            Kind::Window => "The picture goes to a window on this PC and not to the headset.",
            Kind::Monitor => "The picture fills one of the PC's screens, for headsets that count as one.",
        }
    }
}

/// `\\.\DISPLAY2` without what is only for programs.
fn short(monitor: &str) -> &str {
    monitor.trim_start_matches(r"\\.\")
}

/// Where the picture goes.
pub fn choice(ui: &mut Ui, output: &mut OutputChoice) {
    widgets::setting_row(ui, "Send the picture to", "", |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let mut kind = Kind::of(output);
        let before = kind;
        let kinds = [(Kind::Automatic, "Headset"), (Kind::Monitor, "Monitor"), (Kind::Window, "Window"), (Kind::Nothing, "Nothing")];
        widgets::dropdown(ui, "output-kind", &mut kind, &kinds);
        let monitors = if kind == Kind::Monitor { platform::monitors() } else { Vec::new() };
        if kind != before {
            *output = match kind {
                Kind::Automatic => OutputChoice::Automatic,
                Kind::Nothing => OutputChoice::Nothing,
                Kind::Window => OutputChoice::Window,
                // Never the main one by itself: the picture would cover the
                // desktop, and these settings with it.
                Kind::Monitor => match monitors.iter().find(|m| !m.main) {
                    Some(monitor) => OutputChoice::Monitor(monitor.name.clone()),
                    None => output.clone(),
                },
            };
            let refused = Kind::of(output) != kind;
            ui.data_mut(|d| d.insert_temp(egui::Id::new("output-no-second"), refused));
        }
        if let OutputChoice::Monitor(chosen) = output {
            let mut choices: Vec<(String, String)> = monitors
                .iter()
                .map(|m| (m.name.clone(), format!("{} · {} × {}{}", short(&m.name), m.size[0], m.size[1], if m.main { " · main" } else { "" })))
                .collect();
            if !choices.iter().any(|(name, _)| name == chosen) {
                choices.push((chosen.clone(), format!("{} · not connected", short(chosen))));
            }
            let text = choices.iter().find(|(name, _)| name == chosen).map(|(_, text)| text.clone()).unwrap_or_default();
            egui::ComboBox::from_id_salt("output-monitor").selected_text(text).width(ui.available_width()).truncate().show_ui(ui, |ui| {
                for (name, text) in choices {
                    ui.selectable_value(chosen, name, text);
                }
            });
        } else if ui.data(|d| d.get_temp(egui::Id::new("output-no-second")).unwrap_or(false)) {
            widgets::note(ui, "There is only one monitor, and the picture would cover it.");
        }
    });
}

/// What keeps the picture from the headset.
pub fn problems(ui: &mut Ui, model: &Model, choice: &OutputChoice) {
    let kind = Kind::of(choice);
    if kind != Kind::Automatic {
        widgets::callout(ui, icons::INFO, Tone::Info, kind.explained());
    }
    let Some(status) = &model.live.compositor else { return };
    if let Some(problem) = &status.problem {
        widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
    } else if !status.presenting && kind != Kind::Nothing {
        widgets::callout(ui, icons::INFO, Tone::Info, "No picture is sent at the moment.");
    }
}

/// What the compositor says about itself, on one line.
pub fn facts(ui: &mut Ui, model: &Model, hz: f32) {
    let Some(status) = &model.live.compositor else { return };
    let mut parts = Vec::new();
    if status.presenting {
        parts.push(status.output.clone());
    }
    parts.push(status.adapter.clone());
    parts.push(format!("{:.1} ms for each picture", 1000.0 / hz));
    parts.retain(|part| !part.is_empty());
    widgets::note(ui, parts.join(" · "));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_are_named_without_the_device_prefix() {
        assert_eq!(short(r"\\.\DISPLAY2"), "DISPLAY2");
        assert_eq!(Kind::of(&OutputChoice::Monitor("x".into())), Kind::Monitor);
    }

    #[test]
    fn one_monitor_is_the_main_one() {
        let monitors = platform::monitors();
        // A PC without any screen has none.
        assert!(monitors.is_empty() || monitors.iter().filter(|m| m.main).count() == 1, "{monitors:?}");
    }
}
